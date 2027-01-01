#![recursion_limit = "256"]

//! Reference FDM runner: executes a planned simulation via `fullmag-engine`.
//!
//! Module layout:
//! - `types`         — public and internal types
//! - `schedules`     — output scheduling logic
//! - `artifacts`     — metadata, CSV, field file writing
//! - `fdm/cpu`       — CPU reference execution path (calibration baseline)
//! - `fdm/gpu/cuda`  — native CUDA execution path
//! - `fem/`          — FEM engine selection, relaxation orchestration, integrators
//! - `dispatch`      — engine selection (CPU now, CUDA in Phase 2)

/// Vacuum permeability μ₀ in T·m/A.
pub const MU0: f64 = 4.0 * std::f64::consts::PI * 1e-7;

pub mod adaptive_resources;
mod run_performance;
mod run_performance_gpu;
mod run_performance_integration;
pub mod artifact_generation;
mod antenna_external_lead_solution;
pub use antenna_external_lead_solution::{
    decode_antenna_inspection_package, encode_antenna_inspection_package,
    load_antenna_inspection_package_for_execution_plan,
    ANTENNA_INSPECTION_PACKAGE_MAX_BYTES,
    execute_antenna_external_lead_inspection,
    load_antenna_external_lead_solution, load_antenna_external_lead_solution_manifest,
    load_published_antenna_external_lead_solution,
    load_published_antenna_external_lead_solution_manifest,
    publish_antenna_external_lead_solution_atomically, publish_antenna_inspection_package_atomically,
    AntennaExternalLeadCurrentDisplayReceipt,
    AntennaExternalLeadExecutionReceipt,
    AntennaExternalLeadPayloadRef, AntennaExternalLeadSamplingCarrier,
    AntennaExternalLeadSolutionArtifact, AntennaExternalLeadSolutionManifest,
    AntennaExternalLeadSolutionRef, LoadedAntennaExternalLeadSolution,
    AntennaInspectionCurrentDisplayCell, AntennaInspectionDeviceCurrentDisplay,
    PublishedAntennaExternalLeadSolution, ANTENNA_EXTERNAL_LEAD_SOLUTION_SCHEMA,
    ANTENNA_EXTERNAL_LEAD_CURRENT_DISPLAY_SOLUTION_SCHEMA,
};
mod antenna_field_solution;
mod antenna_operation_progress;
pub use antenna_operation_progress::{AntennaOperationPhase, AntennaOperationProgress, AntennaOperationProgressObserver};
mod antenna_spectrum;
mod antenna_stage;
pub use antenna_field_solution::{
    VerifiedRetainedCurrentSourceContent, VerifiedRetainedCurrentParentContent, ProducedRetainedCurrentField,
    ProducedRetainedDirectField, verify_retained_direct_field_for_publication, execute_retained_direct_field_inspection_observed_typed,
    execute_retained_preparation_field_inspection, execute_retained_preparation_field_inspection_observed_typed,
    verify_retained_preparation_field_for_publication,
    verify_retained_current_source_content, verify_retained_current_parent_content,
    execute_retained_current_field_inspection, execute_retained_current_field_inspection_observed_typed, verify_retained_current_field_for_publication,
    execute_antenna_closed_loop_inspection, execute_antenna_closed_loop_inspection_typed, execute_antenna_closed_loop_inspection_profiled_typed, execute_antenna_closed_loop_inspection_observed_typed, ClosedLoopExecutionError, KnownNativeCallFailure, verify_antenna_closed_loop_inspection_bytes,
    load_antenna_closed_loop_inspection_bytes,
    load_published_antenna_closed_loop_inspection, LoadedAntennaClosedLoopInspection,
    load_antenna_field_solution_samples, load_antenna_field_solution_samples_for_spectrum,
    load_solved_antenna_drive_basis_projected,
    materialize_fdm_multilayer_solved_antenna_drives,
    materialize_fdm_multilayer_solved_antenna_drives_v03,
    materialize_fdm_solved_antenna_drives, materialize_fdm_solved_antenna_drives_v03,
    materialize_fem_solved_antenna_drives, materialize_fem_solved_antenna_drives_v03,
    verify_antenna_field_solution_asset, verify_antenna_field_solution_signatures,
    verify_antenna_field_solution_referenced_data, AntennaQuadratureEvidenceRef,
    AntennaDependencySignatures, AntennaFieldSolutionAsset, AntennaFieldSolutionSamples,
    AntennaFieldSolutionSignatures, AntennaSampleCarrier,
};
pub use antenna_spectrum::{
    antenna_source_spectrum_auxiliary_artifact, antenna_source_spectrum_auxiliary_artifacts,
    parse_antenna_source_spectrum_manifest_json,
    verify_antenna_source_spectrum_auxiliary_artifacts,
    validate_antenna_source_spectrum_manifest_semantics,
    reusable_antenna_source_spectrum_output,
    compute_antenna_source_spectrum_artifact,
    compute_antenna_source_spectrum_artifact_interruptible,
    compute_antenna_source_spectrum_with_equilibrium,
    verify_antenna_source_spectrum_equilibrium_binding,
    compute_nonuniform_k_antenna_source_spectrum,
    compute_structured_antenna_source_spectrum, sample_antenna_field_on_plane,
    AntennaSourceSpectrum2D, AntennaSourceSpectrumArtifact, AntennaSourceSpectrumManifest,
    AntennaSourceSpectrumSummary, AntennaSpectrumPayloadRef, AntennaSpectrumPayloads,
    AntennaSpectrumSampleGrid, AntennaSpectrumSamplingMetadata,
};
pub use antenna_stage::{
    load_published_antenna_field_solution_for_port,
    antenna_field_solution_signatures, inspect_cached_antenna_field_solution,
    load_cached_antenna_field_solution, load_expected_antenna_field_solution,
    load_published_antenna_field_solution,
    publish_antenna_field_solution_atomically, publish_antenna_field_solution_atomically_interruptible,
    AntennaFieldSolutionCacheState, AntennaFieldStageState, AntennaFieldStageStatus,
    AntennaFieldStageTransition, PublishedAntennaFieldSolution,
    ExpectedAntennaSolution,
};
mod antenna_fields;
pub mod artifact_pipeline;
mod stage_activity;
pub use stage_activity::StageActivity;
mod artifact_json;
mod artifacts;
mod iec_samples;
pub use artifacts::{fem_p1_magnetization_field_semantics, p2_magnetization_layout, packed_fdm_mask};
#[cfg(feature = "stage-autosave-hdf5")]
pub mod autosave_hdf5;
pub mod autosave_storage;
pub mod autosave_txt;
pub mod autosave_zarr;
pub mod capabilities;
pub mod constraints;
pub mod gpu_inventory;
pub mod gpu_reservations;
pub mod gpu_selector;
mod derived_fields;
mod dispatch;
mod fem_static_pbc_attestation;
pub use dispatch::{scripted_stage_step_time_frame, stage_step_time_frame, StageStepTimeFrame};
pub use fem_static_pbc_attestation::{
    accepted_fem_static_pbc_lane,
    decode_and_validate_fem_static_pbc_lane_attestation_v1,
    FemStaticPbcLaneAttestationV1,
    FemStaticPbcNativeLane,
    FEM_STATIC_PBC_LANE_ATTESTATION_RELATIVE_PATH,
    FEM_STATIC_PBC_LANE_ATTESTATION_V1,
};
pub mod eigen;
mod fdm;
pub use fdm::bdmm_run::solve_bdmm_spectrum_json;
pub use fdm::live_layout::{live_fdm_grid_layout, live_fdm_multilayer_grid_layout};
pub use fdm::spectral::run_fdm_spectral_probe;
mod accepted_materialization;
pub use accepted_materialization::{
    accepted_observation_quantity_ids, capture_live_solver_observables, capture_solver_observables,
    materialize_captured_observables, CapturedSolverObservables,
    materialize_accepted_observables, AcceptedMagnetizationInput,
    AcceptedMaterializationBatch, AcceptedMaterializationLane,
    AcceptedMaterializationRequest, AcceptedMaterializedField,
    validate_accepted_state_execution_provenance,
};
mod prepared_materialization;
pub use prepared_materialization::{
    materialize_prepared_observables, prepared_observation_clock, PreparedMaterializationBatch,
    PreparedMaterializationRequest, PreparedStateIdentity, PREPARED_QUANTITY_BUNDLE_SCHEMA,
};

/// Validate which current FDM multilayer execution realization an accepted
/// plan selects without probing hardware or creating a native backend/context.
/// Native-stacked eligibility may construct host-side plan data.
pub fn validate_accepted_fdm_multilayer_execution_lane(
    plan: &FdmMultilayerPlanIR,
    device: &str,
) -> Result<(), RunError> {
    match device {
        "cpu" => {
            crate::fdm::reject_adaptive_multilayer_plan(plan)?;
            crate::fdm::validate_multilayer_grid_budget(
                plan,
                fullmag_fdm_demag::KernelAdmissionModel::CpuFp64Catalog,
            )?;
            if plan.precision != fullmag_ir::ExecutionPrecision::Double {
                return Err(RunError {
                    message: "accepted FDM multilayer CPU execution requires double precision".into(),
                });
            }
            Ok(())
        }
        "gpu" => {
            #[cfg(feature = "cuda")]
            {
                crate::fdm::gpu::cuda::multilayer::validate_accepted_fdm_multilayer_cuda_lane(plan)
            }
            #[cfg(not(feature = "cuda"))]
            {
                Err(RunError {
                    message: "accepted FDM multilayer GPU execution requires the CUDA feature".into(),
                })
            }
        }
        other => Err(RunError {
            message: format!("unsupported accepted FDM multilayer device '{other}'; expected 'cpu' or 'gpu'"),
        }),
    }
}

#[allow(dead_code)]
pub(crate) mod fem;
pub use fem::{
    evaluate_exact_fourier_k_query, evaluate_exact_fourier_k_query_with_projection,
    fourier_projection_nodes_path, FourierKClusterSummary, FourierKQueryModeInput, FourierKQueryProjection,
    FourierKQueryResult, FourierKRankedCandidate, FOURIER_PROJECTION_NODE_RECORD_BYTES,
    FOURIER_PROJECTION_NODES_ENCODING, FOURIER_PROJECTION_NODES_PATH,
    FOURIER_PROJECTION_NODES_SCHEMA,
};
pub use fem::reconstruct_element_demag_field_from_full_potential;
pub use fullmag_engine::fem::MeshTopology;
#[path = "fem_reference.rs"]
mod fem_baseline;
mod fem_eigen;
mod frequency_response;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod autonomous_orbit;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod driven_frc;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod orbit_branch;
mod floquet_stability;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod floquet_orbit_source;
pub use floquet_stability::run_planned_floquet_stability;
mod nonlinear_orbit;
mod dispersive_nep;
pub use dispersive_nep::run_dispersive_nep as run_planned_dispersive_nep;
#[cfg(feature = "fem-gpu")]
pub use frequency_response::verify_mapped_dg0_equilibrium_handoff;
pub use frequency_response::{frequency_response_input_descriptor, FrequencyResponseInputDescriptor};
pub use frequency_response::{
    assemble_llg_tangent_rf_rhs,
    collect_publish_accepted_frequency_response_artifacts,
    evaluate_localized_rf_source_field,
    evaluate_modal_expansion_driven_response,
    frequency_response_equilibrium_verified,
    isotropic_macrospin_circular_response,
    validate_accepted_frequency_response_physics,
    preflight_frequency_response_artifact_resources, AcceptedFrequencyResponseArtifactLimits,
    AcceptedFrequencyResponseArtifacts, AcceptedFrequencyResponsePoint,
    AcceptedFrequencyResponseResourceEstimate, AcceptedFrequencyResponseArtifactRole, ArtifactFileBytes,
};
pub use fem::eigen_operator::{
    solve_fem_frequency_response_reference_operator, ReferenceFemFrequencyResponsePoint,
    ReferenceFemFrequencyResponseSweep,
};
pub mod frames_index;
pub mod hysteresis;
pub(crate) mod hysteresis_stability;
pub mod hysteresis_supervisor;
pub mod mtj_sweeps;
pub mod interactive;
mod interactive_runtime;
mod live_demand;
mod mask_time;
pub use live_demand::{live_quantity_demand, set_live_quantity_demand};
mod live_field_cadence;
mod native_fem;
pub use native_fem::{p2_magnetization_space, P2MagnetizationSpace};
mod native_fem_cuda_trace;
pub use native_fem_cuda_trace::{fem_cuda_trace_available, FemCudaTrace, FemCudaTraceEnd, FemCudaTraceStats};
#[cfg(feature = "fem-native")]
pub use native_fem::prepare_fem_mesh_space;
#[cfg(feature = "fem-gpu")]
pub use native_fem::finalize_native_fem_gpu_modal_runtime;
#[cfg(all(windows, feature = "fem-gpu"))]
pub use native_fem::finalize_native_fem_process_runtime;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub use native_fem::{
    attempt_fem_tier2_pgbb_relax_step, run_fem_tier2_spin_transport_session,
    solve_fem_mtj_tunnel_transport_cpu, FemTier2FieldsSnapshot, FemTier2InterfaceObsSummary,
    FemTier2SessionResult, FemTier2SpinStateSummary, FemTunnelOracleResult,
};
pub mod mechanical_equilibrium;
mod observation;
mod observation_runtime;
mod physics_graph_execution;
mod preview;
pub mod quantities;
pub mod project_storage;
mod solvers;
pub use observation::{
    accepted_state_digests, observation_provider_policy, AcceptedPrimaryCarrier,
    AcceptedStateDigests, AcceptedStateGeneration, AcceptedStateId, AcceptedStateIdentityError,
    AcceptedStateRef, FdmCpuAcceptedStateSnapshotV1, FdmGpuAcceptedStateSnapshotV1,
    FdmMultilayerObservationLane, FdmMultilayerObservationSnapshotV1,
    FdmCpuAcceptedStateSnapshotV2, SemanticCarrierV2, TerminalPrimaryPreimage,
    FDM_CPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA_V2, FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE_V2, TERMINAL_PRIMARY_ROLES,
    ObservationClock, ObservationLane, ObservationProviderPolicy, ObservationProviderResolver,
    FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE, FDM_CPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA,
    FDM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE, FDM_GPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA,
    FDM_MULTILAYER_OBSERVATION_SNAPSHOT_FILE, FDM_MULTILAYER_OBSERVATION_SNAPSHOT_SCHEMA,
};
pub use observation_runtime::{
    ObservationFrame, ObservationPrimaryCarrier, ObservationQuantityBatch, ObservationRuntime,
    ObservationRuntimeError,
};
pub use fdm::cpu::reference::validate_terminal_primary_package;
mod regional_field_drive_artifacts;
mod relaxation;
pub mod runtime_registry;
mod scalar_metrics;
mod static_field_probe;
mod schedules;
#[cfg(feature = "fem-native")]
mod script_recovery;
mod solver_diagnostics;
mod solver_profile;
pub mod solver_recovery;
mod solver_runtime;
pub mod solver_trace;
pub mod spin_wave_response;
pub mod spin_wave_sampling;
pub mod table_autosave;
pub mod texture_monitor;
pub use texture_monitor::support as texture_support;
mod time_dependence;
mod time_envelope;
mod time_events;
mod timestep_qualification;
mod types;

use types::TimestepExecutionLane;

// ── Shared runner defaults (FEM-040) ─────────────────────────────────────
#[cfg_attr(not(feature = "fem-gpu"), allow(dead_code))]
pub(crate) const NON_LLG_RELAXATION_ABI_DT_PLACEHOLDER: f64 = 1e-13;

pub(crate) fn resolve_timestep_policy(
    integrator: Option<fullmag_ir::IntegratorChoice>,
    fixed_timestep: Option<f64>,
    adaptive_timestep: Option<&fullmag_ir::AdaptiveTimeStepIR>,
    execution_lane: TimestepExecutionLane,
) -> Result<TimestepPolicyProvenance, RunError> {
    use fullmag_ir::IntegratorChoice;

    let integrator = integrator.ok_or_else(|| RunError {
        message: "timestep policy requires an explicit integrator".to_string(),
    })?;
    match (fixed_timestep, adaptive_timestep) {
        (Some(_), Some(_)) | (None, None) => Err(RunError {
            message: "timestep policy requires exactly one of fixed_timestep or adaptive_timestep"
                .to_string(),
        }),
        (Some(timestep_s), None) => {
            if !timestep_s.is_finite() || timestep_s <= 0.0 {
                return Err(RunError {
                    message: "fixed_timestep must be finite and positive".to_string(),
                });
            }
            Ok(TimestepPolicyProvenance {
                requested: RequestedTimestepPolicy::Fixed {
                    integrator,
                    timestep_s,
                },
                resolved: ResolvedTimestepPolicy::Fixed {
                    integrator,
                    timestep_s,
                },
                execution_identity: resolve_timestep_execution_identity(
                    execution_lane,
                    integrator,
                    false,
                    None,
                    None,
                )?,
                relaxation_controller: None,
            })
        }
        (None, Some(adaptive)) => {
            let estimator_order = match integrator {
                IntegratorChoice::Rk23 => 2,
                IntegratorChoice::Rk45 => 4,
                _ => {
                    return Err(RunError {
                        message: format!(
                            "adaptive timestep requires rk23 or rk45, got {integrator:?}"
                        ),
                    });
                }
            };
            let dt_max_s = adaptive.dt_max.ok_or_else(|| RunError {
                message: "adaptive timestep requires explicit dt_max".to_string(),
            })?;
            if !adaptive.dt_min.is_finite()
                || adaptive.dt_min <= 0.0
                || !dt_max_s.is_finite()
                || dt_max_s < adaptive.dt_min
            {
                return Err(RunError {
                    message: "adaptive timestep requires 0 < dt_min <= dt_max".to_string(),
                });
            }
            if !adaptive.atol.is_finite()
                || adaptive.atol < 0.0
                || !adaptive.rtol.is_finite()
                || adaptive.rtol < 0.0
                || (adaptive.atol == 0.0 && adaptive.rtol == 0.0)
            {
                return Err(RunError {
                    message: "adaptive tolerances must be finite, non-negative, and not both zero"
                        .to_string(),
                });
            }
            if matches!(
                adaptive.tolerance_mode,
                fullmag_ir::AdaptiveToleranceModeIR::MaxError
            ) && (adaptive.atol <= 0.0 || adaptive.rtol != 0.0)
            {
                return Err(RunError {
                    message: "max_error tolerance mode requires atol > 0 and rtol == 0".to_string(),
                });
            }
            if !adaptive.safety.is_finite()
                || adaptive.safety <= 0.0
                || adaptive.safety > 1.0
                || !adaptive.growth_limit.is_finite()
                || adaptive.growth_limit <= 1.0
                || !adaptive.shrink_limit.is_finite()
                || adaptive.shrink_limit <= 0.0
                || adaptive.shrink_limit >= 1.0
            {
                return Err(RunError {
                    message: "adaptive controller requires 0 < safety <= 1, growth_limit > 1, and 0 < shrink_limit < 1"
                        .to_string(),
                });
            }
            if adaptive
                .max_spin_rotation
                .is_some_and(|value| !value.is_finite() || value <= 0.0)
                || adaptive
                    .norm_tolerance
                    .is_some_and(|value| !value.is_finite() || value <= 0.0)
            {
                return Err(RunError {
                    message: "adaptive guards must be finite and positive".to_string(),
                });
            }
            let (dt_initial_s, dt_initial_reason) = match adaptive.dt_initial {
                Some(value) => (value, InitialTimestepReason::Explicit),
                None => (adaptive.dt_min, InitialTimestepReason::DtMinDefault),
            };
            if !dt_initial_s.is_finite()
                || dt_initial_s < adaptive.dt_min
                || dt_initial_s > dt_max_s
            {
                return Err(RunError {
                    message: "adaptive dt_initial must satisfy dt_min <= dt_initial <= dt_max"
                        .to_string(),
                });
            }
            Ok(TimestepPolicyProvenance {
                requested: RequestedTimestepPolicy::Adaptive {
                    integrator,
                    tolerance_mode: adaptive.tolerance_mode,
                    atol: adaptive.atol,
                    rtol: adaptive.rtol,
                    dt_initial_s: adaptive.dt_initial,
                    dt_min_s: adaptive.dt_min,
                    dt_max_s,
                    safety: adaptive.safety,
                    growth_limit: adaptive.growth_limit,
                    shrink_limit: adaptive.shrink_limit,
                    max_spin_rotation: adaptive.max_spin_rotation,
                    norm_tolerance: adaptive.norm_tolerance,
                },
                resolved: ResolvedTimestepPolicy::Adaptive {
                    integrator,
                    estimator_order,
                    tolerance_mode: adaptive.tolerance_mode,
                    atol: adaptive.atol,
                    rtol: adaptive.rtol,
                    dt_initial_s,
                    dt_initial_reason,
                    dt_min_s: adaptive.dt_min,
                    dt_max_s,
                    safety: adaptive.safety,
                    growth_limit: adaptive.growth_limit,
                    shrink_limit: adaptive.shrink_limit,
                    max_spin_rotation: adaptive.max_spin_rotation,
                    norm_tolerance: adaptive.norm_tolerance,
                },
                execution_identity: resolve_timestep_execution_identity(
                    execution_lane,
                    integrator,
                    true,
                    None,
                    None,
                )?,
                relaxation_controller: None,
            })
        }
    }
}

fn resolve_timestep_execution_identity(
    lane: TimestepExecutionLane,
    integrator: fullmag_ir::IntegratorChoice,
    adaptive: bool,
    qualification_artifact_sha256: Option<&str>,
    runtime_source_inputs_sha256: Option<&str>,
) -> Result<TimestepExecutionIdentity, RunError> {
    use fullmag_ir::ExecutionPrecision::{Double, Single};
    use LlgTimestepQualificationId::*;
    use TimestepBackend::{Fdm, Fem};
    use TimestepDevice::{Cpu, Cuda, Gpu};

    let qualification_id = match (adaptive, lane.backend, lane.device, lane.precision) {
        (false, Fdm, Cpu, Double) => ExplicitFixedFdmCpuDouble,
        (false, Fdm, Cuda, Double) => ExplicitFixedFdmCudaDouble,
        (false, Fdm, Cuda, Single) => ExplicitFixedFdmCudaSingle,
        (false, Fem, Cpu, Double) => ExplicitFixedFemCpuDouble,
        (false, Fem, Gpu, Double) => ExplicitFixedFemGpuDouble,
        (true, Fdm, Cpu, Double) => ExplicitAdaptiveFdmCpuDouble,
        (true, Fdm, Cuda, Double) => ExplicitAdaptiveFdmCudaDouble,
        (true, Fdm, Cuda, Single) => ExplicitAdaptiveFdmCudaSingle,
        (true, Fem, Cpu, Double) => ExplicitAdaptiveFemCpuDouble,
        (true, Fem, Gpu, Double) => ExplicitAdaptiveFemGpuDouble,
        _ => {
            return Err(RunError {
                message: format!(
                    "no executable LLG timestep capability row for adaptive={adaptive}, backend={:?}, device={:?}, precision={:?}",
                    lane.backend, lane.device, lane.precision
                ),
            });
        }
    };

    // A caller can constrain the compiled binding, but cannot create one.
    // Unspecified values select the verified build binding for RK45 only.
    let (artifact_binding, inputs_binding) = match (
        qualification_artifact_sha256,
        runtime_source_inputs_sha256,
    ) {
        (None, None) => timestep_qualification::compiled_binding()
            .map(|(inputs, artifact)| (Some(artifact), Some(inputs)))
            .unwrap_or((None, None)),
        (artifact, inputs) => (artifact, inputs),
    };
    let lookup = TimestepExecutionIdentityKey {
        capability_id: LlgTimestepCapabilityId::LlgTdPolicyV1,
        qualification_id,
        backend: lane.backend,
        device: lane.device,
        precision: lane.precision,
        integrator,
        timestep_policy: if adaptive {
            TimestepPolicyKind::Adaptive
        } else {
            TimestepPolicyKind::Fixed
        },
        qualification_artifact_sha256: artifact_binding.map(str::to_string),
    };
    let resolution = timestep_qualification::qualification_resolution_for(
        &lookup,
        inputs_binding.unwrap_or_default(),
    );
    Ok(TimestepExecutionIdentity {
        capability_id: lookup.capability_id,
        qualification_id: lookup.qualification_id,
        backend: lookup.backend,
        device: lookup.device,
        precision: lookup.precision,
        integrator: lookup.integrator,
        timestep_policy: lookup.timestep_policy,
        validation_state: resolution.state,
        qualification_registry_version: timestep_qualification::QUALIFICATION_REGISTRY_VERSION
            .to_string(),
        qualification_artifact_sha256: resolution.artifact_sha256,
        runtime_source_inputs_sha256: resolution.runtime_source_inputs_sha256,
        validated_scope: resolution.validated_scope,
        qualification_validated_at: resolution.validated_at,
        qualification_validator_schema: resolution.validator_schema,
    })
}

/// Build the fail-closed LLG qualification identity exposed to runtime/API
/// diagnostics. This never promotes from the engine name: without an exact
/// artifact and managed-runtime source binding the registry resolver returns
/// `Unvalidated`.
pub fn timestep_qualification_for_plan(
    plan: &fullmag_ir::ExecutionPlanIR,
    resolved_device: &str,
) -> Option<TimestepExecutionIdentity> {
    timestep_qualification_for_plan_with_binding(plan, resolved_device, None, None)
}

/// Resolve the LLG qualification identity against the verified build binding.
/// Optional caller-supplied hashes can constrain that binding. Missing or
/// inconsistent build evidence always leaves the lane unvalidated.
pub fn timestep_qualification_for_plan_with_binding(
    plan: &fullmag_ir::ExecutionPlanIR,
    resolved_device: &str,
    qualification_artifact_sha256: Option<&str>,
    runtime_source_inputs_sha256: Option<&str>,
) -> Option<TimestepExecutionIdentity> {
    let (lane, integrator, fixed, adaptive) = match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            let device = match resolved_device {
                "cpu" => TimestepDevice::Cpu,
                "cuda" | "gpu" => TimestepDevice::Cuda,
                _ => return None,
            };
            (
                TimestepExecutionLane {
                    backend: TimestepBackend::Fdm,
                    device,
                    precision: fdm.precision,
                },
                fdm.integrator?,
                fdm.fixed_timestep.is_some(),
                fdm.adaptive_timestep.is_some(),
            )
        }
        BackendPlanIR::Fem(fem) => {
            let device = match resolved_device {
                "cpu" => TimestepDevice::Cpu,
                "cuda" | "gpu" => TimestepDevice::Gpu,
                _ => return None,
            };
            (
                TimestepExecutionLane {
                    backend: TimestepBackend::Fem,
                    device,
                    precision: fem.precision,
                },
                fem.integrator?,
                fem.fixed_timestep.is_some(),
                fem.adaptive_timestep.is_some(),
            )
        }
        _ => return None,
    };
    if fixed == adaptive {
        return None;
    }
    resolve_timestep_execution_identity(
        lane,
        integrator,
        adaptive,
        qualification_artifact_sha256,
        runtime_source_inputs_sha256,
    )
    .ok()
}

/// Temporary refusal shared by runner and public checkpoint admission.
pub const FDM_CPU_TRANSPORT_EXACT_RESUME_UNSUPPORTED: &str = "transport ExactResume is temporarily unsupported: legacy checkpoints do not jointly preserve original grid/output clocks, accepted spin history, and frozen reference/epochs; a complete versioned composite checkpoint is required";

/// Reject checkpoint continuation for a resolved CPU spin-transport workflow.
/// Success only means this temporary refusal does not apply; schema, original
/// stage identity, and state validation remain mandatory in the restoring owner.
pub fn validate_fdm_transport_checkpoint_resume_support(plan: &FdmPlanIR) -> Result<(), RunError> {
    let cpu_workflow = plan.spin_transport_plans.iter().any(|transport| {
        transport.resolved_device == fullmag_ir::ExecutionDevice::Cpu
            || transport.fdm_cpu_double.is_some()
            || transport.fdm_cpu_double_reciprocal.is_some()
            || transport.fdm_cpu_double_transient.is_some()
    });
    if cpu_workflow {
        return Err(RunError {
            message: FDM_CPU_TRANSPORT_EXACT_RESUME_UNSUPPORTED.into(),
        });
    }
    Ok(())
}

/// Validate the complete public coupled-M3 checkpoint envelope before any
/// runner or session state is restored.
pub fn validate_coupled_m3_checkpoint_value(
    value: &serde_json::Value,
    vector_count: usize,
) -> Result<(), RunError> {
    fdm::cpu::spin_transport::validate_coupled_m3_checkpoint_value(value, vector_count)
}

/// Compute the canonical payload digest used by coupled-M3 checkpoint envelopes.
pub fn coupled_m3_checkpoint_payload_sha256(value: &serde_json::Value) -> Result<String, RunError> {
    fdm::cpu::spin_transport::coupled_checkpoint_payload_sha256_value(value)
}

/// Require exact bidirectional equality of coupled-M3 accepted module IDs and
/// their runtime identity contracts.
pub fn compare_coupled_m3_checkpoint_module_identity_values(
    actual: &serde_json::Value,
    expected: &serde_json::Value,
) -> Result<(), RunError> {
    fdm::cpu::spin_transport::compare_coupled_m3_checkpoint_module_identity_values(actual, expected)
}

/// Validate the self-contained Frozen Spins checkpoint shape before a session
/// persistence layer accepts it. Full plan/topology identity is validated by
/// the FDM execution lane once the resolved plan is available.
pub fn validate_frozen_spins_checkpoint_value(
    value: &serde_json::Value,
    vector_count: usize,
) -> Result<(), RunError> {
    let checkpoint: constraints::FrozenSpinsCheckpointV1 = serde_json::from_value(value.clone())
        .map_err(|error| RunError {
            message: format!("invalid Frozen Spins checkpoint payload: {error}"),
        })?;
    checkpoint
        .validate_structure(vector_count)
        .map_err(|error| RunError {
            message: error.to_string(),
        })
}

/// Build the solver-owned Frozen Spins activation certificate at the execution
/// boundary. This mirrors the state capture performed by persistent interactive
/// runtimes, but is also available to one-shot/scripted execution paths.
pub fn frozen_spins_runtime_status_for_backend_plan(
    backend_plan: &BackendPlanIR,
) -> Result<Option<constraints::FrozenSpinsRuntimeStatus>, RunError> {
    let (frozen_plan, active_mask, initial_magnetization) = match backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => return Ok(None),
        BackendPlanIR::Fdm(plan) => (
            plan.frozen_spins.as_ref(),
            plan.active_mask.clone(),
            plan.initial_magnetization.as_slice(),
        ),
        BackendPlanIR::Fem(plan) => (
            plan.frozen_spins.as_ref(),
            preview::mesh_quantity_active_mask("m", &plan.mesh),
            plan.initial_magnetization.as_slice(),
        ),
        BackendPlanIR::FdmMultilayer(_)
        | BackendPlanIR::FdmEigen(_)
        | BackendPlanIR::FdmFrequencyResponse(_)
        | BackendPlanIR::FemEigen(_)
        | BackendPlanIR::AntennaExternalLeadInspection(_)
        | BackendPlanIR::FemFrequencyResponse(_)
        | BackendPlanIR::FemWaveguideOrbit(_) => return Ok(None),
    };
    let Some(frozen_plan) = frozen_plan else {
        return Ok(None);
    };
    let state = fullmag_engine::FrozenSpinsState::capture_at_activation(
        frozen_plan,
        active_mask.as_deref(),
        initial_magnetization,
    )
    .map_err(|error| RunError {
        message: format!("Frozen Spins runtime activation certificate failed: {error}"),
    })?;
    Ok(Some(
        constraints::FrozenSpinsRuntimeStatus::from_resolved_state(frozen_plan, &state),
    ))
}

// Public re-exports (unchanged API surface).
pub use capabilities::{
    resolve_quantity_capability, resolve_quantity_projection_capabilities, scratch_authoring_capabilities, BackendCapabilities,
    FeatureCapability, FeatureCapabilityStatus, FieldCarrierDescriptor, FieldPayloadState,
    QuantityMaterializationCapability, QuantityProviderCapability, QuantityProviderRegistrySource,
    QuantityProjectionCapability, QuantityPublicationCapability, QuantityRenderCapability, QuantityRequestCapability,
    ResolvedQuantityCapability, ResolvedQuantityCapabilityContext,
    ResolvedQuantityProviderRegistry, RuntimeEngineId, MIXED_P1_FEATURE_CAPABILITY_IDS,
    MIXED_P1_MESH_FEATURE_CAPABILITY_IDS,
};
pub use fem_eigen::{
    fem_relax_equilibrium_identity_signatures, validate_fem_relaxation_producer_source_scope,
    validate_recomputed_fem_linearization_certificate,
    AcceptedFemRelaxExactArtifacts, AcceptedFemRelaxStageHandoff,
    FemRelaxationProducerBuildIdentity, FemRelaxationProducerPayloadRef,
    FemRelaxationProducerPayloads, FemRelaxationProducerPlanSnapshot,
    FemRelaxationProducerProvenance, FEM_RELAXATION_PRODUCER_PLAN_NAMESPACE_V1,
    FEM_RELAXATION_PRODUCER_PROVENANCE_RELATIVE_PATH, FEM_RELAXATION_PRODUCER_PROVENANCE_V1,
    accepted_antenna_equilibrium_artifacts, publish_accepted_antenna_equilibrium, load_verified_antenna_equilibrium, AntennaEquilibriumBinding, VerifiedAntennaEquilibriumContext,
};
pub use fem::eigen_equilibrium_contract::materialize_accepted_fem_eigen_relax_handoff;
pub use fem::eigen_equilibrium_contract::materialize_accepted_fem_frequency_response_relax_handoff;
pub use fem::eigen_equilibrium_contract::validate_fem_relax_seed_compatibility;
pub use interactive::backend::BackendGeometry;
pub use interactive::checkpoints::RunOutcome;
pub use interactive::commands::{
    parse_session_command, LiveControlCommand, RuntimeControlOutcome, SequenceStage,
};
pub use interactive::display::{
    DisplayFieldComponent, DisplayKind, DisplayPayload, DisplaySelection, DisplaySelectionState,
    DisplayViewMode,
};
pub use interactive::events::{
    CommandAckEvent, CommandCompletedEvent, CommandRejectedEvent, MeshCommandTargetEvent,
    RuntimeEventEnvelope, RuntimeStatus, RuntimeStatusChangedEvent, StepDeltaEvent,
};
pub use interactive::runtime::InteractiveRuntime;
pub use interactive_runtime::{InteractiveFdmPreviewRuntime, InteractiveFemPreviewRuntime};
pub use runtime_registry::{
    EngineAvailabilityStatus, HostCapabilityMatrix, HostEngineEntry, RuntimeManifest,
    RuntimeRegistry,
};
pub use solver_diagnostics::SOLVER_STAGING_PREFIX;
pub use solver_profile::{
    current_thread_cpu_time_ns, elapsed_current_thread_cpu_ns, LivePublisherDiagnostics,
    RateMetric, SolverProfileAggregates, SolverProfileConfig, SolverProfileOverheadDiagnostics,
    SolverProfileOperationSample, SolverProfileOperationOutcome,
    SolverProfilePhaseSample, SolverProfileSnapshot, SolverProfileState, SolverProfileStepSample,
    SolverProfileThreading, SolverProfileTimingSemantic, SolverProfileTimingSemanticKind,
    SolverRateDiagnostics,
};
pub use solver_trace::{
    SolverTrace, SolverTraceClockDomain, SolverTraceCompleteness, SolverTraceId,
    SolverTraceSegment, SolverTraceSegmentKind, SolverTraceValidationError,
    SOLVER_TRACE_FORMAT_VERSION,
};
pub use live_field_cadence::{set_live_texture_deadline, LiveFieldCadence};
pub use timestep_qualification::{
    validation_state_for, TimestepExecutionIdentityKey, TimestepPolicyKind,
    QUALIFICATION_REGISTRY_VERSION,
};
pub use types::TerminalOutputScheduleBinding;
pub use types::{
    fem_eigen_mesh_generation_id, fem_frequency_response_mesh_generation_id,
    fem_mesh_topology_fingerprint, fem_plan_mesh_generation_id, geometry_only_mesh_topology_fingerprint,
    live_preview_values_sha256,
    recomputed_fem_equilibrium_content_sha256, recomputed_fem_linearization_certificate_sha256,
    AuxiliaryArtifact, CertifiedFemEquilibriumFields, DirectSpinTorqueSample, ExecutionProvenance,
    FdmGpuExecutionReceipt,
    FdmGpuOperatorResidency, FdmGpuPrecisionComponents, FdmGpuPrecisionPolicyReceipt,
    FdmGpuTransferCounts, FemCrossoverDecision, FemEigenRunResult, FemMeshObjectSegment,
    FemGpuExecutionClass, FemGpuExecutionReceipt, FemGpuMinimizerExecutionReceipt,
    FemMeshPartPayload, FemMeshPayload,
    InitialTimestepReason, LegacyDtPolicy,
    LiveFieldMaterializationState, LiveFieldMaterializationStatus, LivePreviewField,
    LiveParallelExecutionTelemetry, LivePreviewRequest, LiveVectorFieldSnapshot,
    LiveFemLocalNodeMapIdentity, LiveMagnetizationCarrier,
    LlgTimestepCapabilityId,
    LlgTimestepQualificationId, RecomputedFemLinearizationCertificateV1, RequestedTimestepPolicy,
    ResolvedFallback, ResolvedTimestepPolicy, RunError, RunResult, RunStatus, RuntimeEngineInfo,
    SolverAttemptRecord, StageFemMeshAsset, StageFemMeshIdentity, StepAction, StepStats,
    StepUpdate, TimestepBackend, TimestepDevice, TimestepExecutionIdentity,
    TimestepPolicyProvenance, TimestepValidationState,
    TransportExecutionProvenance,
};

use crate::capabilities::{
    capabilities_for_fdm_engine_with_precision, capabilities_for_fem_eigen_engine,
    capabilities_for_fem_engine, capabilities_for_fem_frequency_response_validation_engine,
    mark_study_quantity_registry_as_resolved_plan,
};
use crate::fdm::cpu::multilayer_reference;
use crate::fdm::cpu::reference as cpu_reference;
use crate::fdm::gpu::cuda::native as native_fdm;
use crate::native_fem::{
    native_frequency_domain_availability, FrequencyDomainAvailabilityRequest,
    FrequencyDomainPhaseConvention, FrequencyDomainStudyKind,
};
use crate::quantities::{
    active_fdm_multilayer_preview_quantities, active_fdm_preview_quantities,
    active_fem_preview_quantities,
};
use fullmag_ir::{
    BackendPlanIR, ExecutionPlanIR, FdmMultilayerPlanIR, FdmPlanIR, FemPlanIR, OutputIR, ProblemIR,
};
use interactive::InteractiveBackend;
use serde_json::Value;

use std::path::Path;

#[derive(Debug, Clone)]
pub struct ResolvedSessionRuntime {
    /// Effective device request after managed-launcher/environment overrides.
    pub requested_device: String,
    pub requested_cpu_threads: Option<usize>,
    pub resolved_cpu_threads: usize,
    pub resolved_backend: String,
    pub resolved_device: String,
    pub resolved_precision: String,
    pub resolved_mode: String,
    pub resolved_runtime_family: Option<String>,
    pub resolved_engine_id: Option<String>,
    pub resolved_worker: Option<String>,
    pub resolved_fallback: Option<ResolvedFallback>,
    pub fem_crossover_decision: Option<FemCrossoverDecision>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainAvailabilitySummary {
    pub status: String,
    pub study_kind: String,
    pub driven_response_available: bool,
    pub modal_solver_available: bool,
    pub static_periodic_response_available: bool,
    pub floquet_modal_available: bool,
    pub floquet_response_available: bool,
    pub dynamic_demag_k_available: bool,
    pub gpu_available: bool,
    pub reason: String,
    pub diagnostics_json: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainCapabilityEntry {
    pub status: String,
    pub reason: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainModalCapabilities {
    pub reference_cpu: FrequencyDomainCapabilityEntry,
    pub production_cpu: FrequencyDomainCapabilityEntry,
    pub production_gpu: FrequencyDomainCapabilityEntry,
    pub k_path: FrequencyDomainCapabilityEntry,
    pub mode_tracking: FrequencyDomainCapabilityEntry,
    pub mode_field_payload: FrequencyDomainCapabilityEntry,
    pub linewidths: FrequencyDomainCapabilityEntry,
    pub absorption_from_modes: FrequencyDomainCapabilityEntry,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainBoundaryCapabilities {
    pub static_periodic: FrequencyDomainCapabilityEntry,
    pub floquet_modal: FrequencyDomainCapabilityEntry,
    pub floquet_response: FrequencyDomainCapabilityEntry,
    pub periodic_pair_diagnostics: FrequencyDomainCapabilityEntry,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainDemagCapabilities {
    pub static_periodic_pbc: FrequencyDomainCapabilityEntry,
    pub floquet_dynamic_k: FrequencyDomainCapabilityEntry,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainDispersionCapabilities {
    pub reference_cpu: FrequencyDomainCapabilityEntry,
    pub production_cpu: FrequencyDomainCapabilityEntry,
    pub production_cpu_gamma_k_path: FrequencyDomainCapabilityEntry,
    pub production_gpu: FrequencyDomainCapabilityEntry,
    pub k_path: FrequencyDomainCapabilityEntry,
    pub branch_tracking: FrequencyDomainCapabilityEntry,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainValidationCapabilities {
    pub fmr_k0: FrequencyDomainCapabilityEntry,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainResponseCapabilities {
    pub magnetic_cpu: FrequencyDomainCapabilityEntry,
    pub magnetic_gpu: FrequencyDomainCapabilityEntry,
    pub frequency_sweep: FrequencyDomainCapabilityEntry,
    pub mode_projected: FrequencyDomainCapabilityEntry,
    pub magnetoelastic_quasistatic: FrequencyDomainCapabilityEntry,
    pub magnetoelastic_elastodynamic: FrequencyDomainCapabilityEntry,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainVisualizationCapabilities {
    pub modal_spectrum_chart: FrequencyDomainCapabilityEntry,
    pub modal_dispersion_chart: FrequencyDomainCapabilityEntry,
    pub mode_table: FrequencyDomainCapabilityEntry,
    pub mode_3d_overlay: FrequencyDomainCapabilityEntry,
    pub response_sweep_chart: FrequencyDomainCapabilityEntry,
    pub response_field_3d_overlay: FrequencyDomainCapabilityEntry,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainCapabilitySnapshot {
    pub schema_version: String,
    pub modal: FrequencyDomainModalCapabilities,
    pub boundary: FrequencyDomainBoundaryCapabilities,
    pub demag: FrequencyDomainDemagCapabilities,
    pub dispersion: FrequencyDomainDispersionCapabilities,
    pub validation: FrequencyDomainValidationCapabilities,
    pub response: FrequencyDomainResponseCapabilities,
    pub visualization: FrequencyDomainVisualizationCapabilities,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FrequencyDomainManifest {
    pub schema_version: String,
    pub existing_frequency_response_namespace_preserved: bool,
    pub family_namespace: String,
    pub eigen_namespace: String,
    pub response: FrequencyDomainAvailabilitySummary,
    pub eigenmodes: FrequencyDomainAvailabilitySummary,
    pub floquet_nonzero_k_response_supported: bool,
    pub floquet_nonzero_k_demag_supported: bool,
    pub capabilities: FrequencyDomainCapabilitySnapshot,
}

pub fn frequency_domain_manifest_v1() -> FrequencyDomainManifest {
    let response = native_frequency_domain_availability(FrequencyDomainAvailabilityRequest {
        study_kind: FrequencyDomainStudyKind::FrequencyResponse,
        requires_driven_solver: true,
        requires_modal_solver: false,
        requires_static_periodic_boundary: false,
        requires_floquet_boundary: false,
        requires_nonzero_k_dynamic_demag: false,
        requires_gpu: false,
        strict_device: false,
        floquet_k_vector_rad_per_m: None,
        phase_convention: FrequencyDomainPhaseConvention::ExpIOmegaT,
    });
    let eigenmodes = native_frequency_domain_availability(FrequencyDomainAvailabilityRequest {
        study_kind: FrequencyDomainStudyKind::Eigenmodes,
        requires_driven_solver: false,
        requires_modal_solver: true,
        requires_static_periodic_boundary: false,
        requires_floquet_boundary: true,
        requires_nonzero_k_dynamic_demag: true,
        requires_gpu: false,
        strict_device: false,
        floquet_k_vector_rad_per_m: Some([1.0, 0.0, 0.0]),
        phase_convention: FrequencyDomainPhaseConvention::ExpIOmegaT,
    });

    let eigenmodes_gpu = frequency_domain_gpu_modal_availability_v1();
    let capabilities =
        frequency_domain_capability_snapshot_from_availability(&eigenmodes, &eigenmodes_gpu);

    FrequencyDomainManifest {
        schema_version: "frequency_domain_manifest.v1".to_string(),
        existing_frequency_response_namespace_preserved: true,
        family_namespace: "frequencyDomain".to_string(),
        eigen_namespace: "eigen".to_string(),
        floquet_nonzero_k_response_supported: response.floquet_response_available,
        floquet_nonzero_k_demag_supported: response.dynamic_demag_k_available
            || eigenmodes.dynamic_demag_k_available
            || eigenmodes_gpu.dynamic_demag_k_available,
        response: response.into(),
        eigenmodes: eigenmodes.into(),
        capabilities,
    }
}

fn capability(status: &str, reason: &str) -> FrequencyDomainCapabilityEntry {
    FrequencyDomainCapabilityEntry {
        status: status.to_string(),
        reason: reason.to_string(),
    }
}

fn frequency_domain_gpu_response_availability_v1() -> crate::native_fem::FrequencyDomainAvailability
{
    native_frequency_domain_availability(FrequencyDomainAvailabilityRequest {
        study_kind: FrequencyDomainStudyKind::FrequencyResponse,
        requires_driven_solver: true,
        requires_modal_solver: false,
        requires_static_periodic_boundary: false,
        requires_floquet_boundary: false,
        requires_nonzero_k_dynamic_demag: false,
        requires_gpu: true,
        strict_device: true,
        floquet_k_vector_rad_per_m: None,
        phase_convention: FrequencyDomainPhaseConvention::ExpIOmegaT,
    })
}

fn frequency_domain_gpu_modal_availability_v1() -> crate::native_fem::FrequencyDomainAvailability {
    native_frequency_domain_availability(FrequencyDomainAvailabilityRequest {
        study_kind: FrequencyDomainStudyKind::Eigenmodes,
        requires_driven_solver: false,
        requires_modal_solver: true,
        requires_static_periodic_boundary: false,
        requires_floquet_boundary: true,
        requires_nonzero_k_dynamic_demag: true,
        requires_gpu: true,
        strict_device: true,
        floquet_k_vector_rad_per_m: Some([1.0, 0.0, 0.0]),
        phase_convention: FrequencyDomainPhaseConvention::ExpIOmegaT,
    })
}

fn modal_cpu_capability_from_availability(
    availability: &crate::native_fem::FrequencyDomainAvailability,
) -> FrequencyDomainCapabilityEntry {
    if availability.status == "ok" && availability.modal_solver_available {
        return capability(
            "production_executable",
            "native_fem_modal_cpu executes shared-domain k=0 open/periodic airbox and nonzero-k Floquet dynamic-demag eigensolves via PETSc/SLEPc and MUMPS augmented LDL^T shifts",
        );
    }
    capability(
        "unsupported",
        if availability.reason.is_empty() {
            "not implemented in the current production frequency-domain backend"
        } else {
            availability.reason.as_str()
        },
    )
}

fn modal_gpu_capability_from_availability(
    availability: &crate::native_fem::FrequencyDomainAvailability,
) -> FrequencyDomainCapabilityEntry {
    if availability.status == "ok"
        && availability.modal_solver_available
        && availability.gpu_available
    {
        return capability(
            "production_executable",
            "native_fem_modal_gpu_cudss executes shared-domain k=0 open/periodic airbox and nonzero-k Floquet dynamic-demag eigensolves via cuDSS Hermitian augmented LDL^T with Sylvester inertia windowing",
        );
    }
    capability(
        "unsupported",
        if availability.reason.is_empty() {
            "not implemented in the current production frequency-domain backend"
        } else {
            availability.reason.as_str()
        },
    )
}

fn floquet_modal_boundary_capability_from_availability(
    cpu_modal: &crate::native_fem::FrequencyDomainAvailability,
    gpu_modal: &crate::native_fem::FrequencyDomainAvailability,
) -> FrequencyDomainCapabilityEntry {
    if (cpu_modal.status == "ok" && cpu_modal.floquet_modal_available)
        || (gpu_modal.status == "ok" && gpu_modal.floquet_modal_available)
    {
        return capability(
            "production_executable",
            "shared-domain nonzero-k Floquet modal boundary enforcement is production-executable on native CPU (PETSc/SLEPc + MUMPS) and GPU (cuDSS) modal lanes",
        );
    }
    capability(
        "semantic_only",
        "Floquet modal semantics exist, but production operator enforcement is not available",
    )
}

fn floquet_dynamic_demag_k_capability_from_availability(
    cpu_modal: &crate::native_fem::FrequencyDomainAvailability,
    gpu_modal: &crate::native_fem::FrequencyDomainAvailability,
) -> FrequencyDomainCapabilityEntry {
    if (cpu_modal.status == "ok" && cpu_modal.dynamic_demag_k_available)
        || (gpu_modal.status == "ok" && gpu_modal.dynamic_demag_k_available)
    {
        return capability(
            "partial_production_executable",
            "phase-aware nonzero-k Floquet dynamic demag-k is production-executable for FEM modal eigensolves on CPU (MUMPS augmented Schur) and GPU (cuDSS Hermitian augmented); driven frequency-response dynamic demag-k remains gated",
        );
    }
    capability(
        "unsupported",
        "nonzero-k Floquet demag requires a phase-aware dynamic demag-k operator",
    )
}

fn dispersion_production_cpu_capability_from_availability(
    cpu_modal: &crate::native_fem::FrequencyDomainAvailability,
) -> FrequencyDomainCapabilityEntry {
    if cpu_modal.status == "ok"
        && cpu_modal.floquet_modal_available
        && cpu_modal.dynamic_demag_k_available
    {
        return capability(
            "production_executable",
            "managed native CPU Floquet k-path dispersion executes shared-domain dynamic demag-k (MUMPS augmented Schur + Sylvester inertia) and Bloch/Floquet tangent payload slices",
        );
    }
    capability(
        "partial_production_executable",
        "managed native CPU selected-spectrum no-demag Full2x2 Floquet k-path dispersion is executable for the labelled Bloch/Floquet tangent payload slice; dynamic demag-k, broader sparse/matrix-free validation, and production GPU remain gated",
    )
}

fn dispersion_production_gpu_capability_from_availability(
    gpu_modal: &crate::native_fem::FrequencyDomainAvailability,
) -> FrequencyDomainCapabilityEntry {
    if gpu_modal.status == "ok"
        && gpu_modal.floquet_modal_available
        && gpu_modal.dynamic_demag_k_available
        && gpu_modal.gpu_available
    {
        return capability(
            "production_executable",
            "native modal GPU Floquet k-path dispersion executes shared-domain P1 double-precision dynamic demag-k via cuDSS Hermitian augmented LDL^T with Sylvester inertia windowing",
        );
    }
    capability(
        "unsupported",
        if gpu_modal.reason.is_empty() {
            "native modal GPU dispersion requires CUDA runtime and cuDSS modal eigensolver support"
        } else {
            gpu_modal.reason.as_str()
        },
    )
}

fn magnetic_gpu_capability_from_availability(
    availability: &crate::native_fem::FrequencyDomainAvailability,
) -> FrequencyDomainCapabilityEntry {
    if availability.status == "ok"
        && availability.driven_response_available
        && availability.gpu_available
    {
        return capability(
            "partial_production_executable",
            "native_fem_mfem_frequency_domain_gpu executes gamma/free and k=0 static-periodic driven-response slices with provider-backed dynamic demag and supported P1 DMI; nonzero-k Floquet dynamic demag remains gated",
        );
    }
    capability(
        "unsupported",
        if availability.reason.is_empty() {
            "not implemented in the current production frequency-domain backend"
        } else {
            availability.reason.as_str()
        },
    )
}

fn frequency_domain_capability_snapshot_from_availability(
    cpu_modal: &crate::native_fem::FrequencyDomainAvailability,
    gpu_modal: &crate::native_fem::FrequencyDomainAvailability,
) -> FrequencyDomainCapabilitySnapshot {
    let unsupported = "not implemented in the current production frequency-domain backend";
    let gpu_response = frequency_domain_gpu_response_availability_v1();
    FrequencyDomainCapabilitySnapshot {
        schema_version: "frequency_domain_capabilities.v1".to_string(),
        modal: FrequencyDomainModalCapabilities {
            reference_cpu: capability(
                "reference_executable",
                "runner FEM eigen reference path emits modal artifacts",
            ),
            production_cpu: modal_cpu_capability_from_availability(cpu_modal),
            production_gpu: modal_gpu_capability_from_availability(gpu_modal),
            k_path: capability(
                "reference_executable",
                "runner FEM eigen reference path emits k-path dispersion artifacts",
            ),
            mode_tracking: capability(
                "reference_executable",
                "runner FEM eigen reference path emits branch tracking artifacts",
            ),
            mode_field_payload: capability(
                "reference_executable",
                "mode metadata and binary mode-field payloads are artifact-backed",
            ),
            linewidths: capability(
                "reference_executable",
                "modal artifacts preserve imaginary-frequency linewidth metadata",
            ),
            absorption_from_modes: capability("unsupported", unsupported),
        },
        boundary: FrequencyDomainBoundaryCapabilities {
            static_periodic: capability(
                "partial_production_executable",
                "k=0 static-periodic driven response is production-enforced on the native FEM response lanes when mesh.periodic_node_pairs metadata is present; nonzero-k no-demag Floquet response is a separate phase-projected slice and driven Floquet dynamic demag-k remains gated",
            ),
            floquet_modal: floquet_modal_boundary_capability_from_availability(
                cpu_modal, gpu_modal,
            ),
            floquet_response: capability(
                "partial_production_executable",
                "driven nonzero-k Floquet response is executable for the no-demag phase-projected tangent slice; driven dynamic demag-k remains gated",
            ),
            periodic_pair_diagnostics: capability(
                "reference_executable",
                "mesh periodic-pair diagnostics are exposed as session resources",
            ),
        },
        demag: FrequencyDomainDemagCapabilities {
            static_periodic_pbc: capability(
                "semantic_only",
                "static FEM demag PBC semantics are documented but not promoted for frequency-domain production solves",
            ),
            floquet_dynamic_k: floquet_dynamic_demag_k_capability_from_availability(
                cpu_modal, gpu_modal,
            ),
        },
        dispersion: FrequencyDomainDispersionCapabilities {
            reference_cpu: capability(
                "reference_executable",
                "reference/MVP FEM modal k-path dispersion emits spectrum, branches, dispersion.csv, and mode-field artifacts on the CPU reference lane",
            ),
            production_cpu: dispersion_production_cpu_capability_from_availability(cpu_modal),
            production_cpu_gamma_k_path: capability(
                "partial_production_executable",
                "managed production CPU selected-spectrum adapter is validated for gamma-equivalent k-path samples; this is a provenance bridge and not nonzero-k Bloch/Floquet dispersion",
            ),
            production_gpu: dispersion_production_gpu_capability_from_availability(gpu_modal),
            k_path: capability(
                "reference_executable",
                "runner FEM eigen reference path emits dispersion.csv",
            ),
            branch_tracking: capability(
                "reference_executable",
                "runner FEM eigen reference path emits branches.v2 artifacts",
            ),
        },
        validation: FrequencyDomainValidationCapabilities {
            fmr_k0: capability(
                "source_visible",
                "validation artifacts and tests are being assembled; no production FMR gate is complete",
            ),
        },
        response: FrequencyDomainResponseCapabilities {
            magnetic_cpu: capability(
                "partial_production_executable",
                "native FEM production CPU response executes gamma/free-boundary, provider-backed dynamic demag, k=0 static-periodic, and no-demag nonzero-k Floquet tangent slices for supported exchange/Zeeman/uniaxial-anisotropy/interfacial-DMI/bulk-DMI/damping payloads; dynamic demag-k and missing periodic mesh-pair metadata are rejected before dense validation fallback",
            ),
            magnetic_gpu: magnetic_gpu_capability_from_availability(&gpu_response),
            frequency_sweep: capability(
                "partial_production_executable",
                "production CPU, production GPU, and dense validation lanes emit per-frequency artifacts and progress for supported response slices",
            ),
            mode_projected: capability("unsupported", unsupported),
            magnetoelastic_quasistatic: capability("unsupported", unsupported),
            magnetoelastic_elastodynamic: capability("unsupported", unsupported),
        },
        visualization: FrequencyDomainVisualizationCapabilities {
            modal_spectrum_chart: capability(
                "reference_executable",
                "artifact-backed spectrum chart resources are exposed",
            ),
            modal_dispersion_chart: capability(
                "reference_executable",
                "artifact-backed dispersion chart resources are exposed",
            ),
            mode_table: capability(
                "reference_executable",
                "artifact-backed modal table resources are exposed",
            ),
            mode_3d_overlay: capability(
                "reference_executable",
                "artifact-backed mode-field payloads can be projected in 3D",
            ),
            response_sweep_chart: capability(
                "reference_executable",
                "artifact-backed response sweep chart resources are exposed",
            ),
            response_field_3d_overlay: capability(
                "reference_executable",
                "artifact-backed response field payloads can be projected in 3D",
            ),
        },
    }
}

impl From<crate::native_fem::FrequencyDomainAvailability> for FrequencyDomainAvailabilitySummary {
    fn from(value: crate::native_fem::FrequencyDomainAvailability) -> Self {
        Self {
            status: value.status,
            study_kind: value.study_kind,
            driven_response_available: value.driven_response_available,
            modal_solver_available: value.modal_solver_available,
            static_periodic_response_available: value.static_periodic_response_available,
            floquet_modal_available: value.floquet_modal_available,
            floquet_response_available: value.floquet_response_available,
            dynamic_demag_k_available: value.dynamic_demag_k_available,
            gpu_available: value.gpu_available,
            reason: value.reason,
            diagnostics_json: value.diagnostics_json,
        }
    }
}

#[cfg(test)]
mod frequency_domain_manifest_tests {
    use super::{
        frequency_domain_manifest_v1, magnetic_gpu_capability_from_availability,
        modal_cpu_capability_from_availability, modal_gpu_capability_from_availability,
        floquet_modal_boundary_capability_from_availability,
        floquet_dynamic_demag_k_capability_from_availability,
        dispersion_production_cpu_capability_from_availability,
        dispersion_production_gpu_capability_from_availability,
        native_fem::FrequencyDomainSweepProgress,
    };
    use crate::native_fem::FrequencyDomainAvailability;
    use serde_json::Value;

    fn assert_progress_json_checkpoint(
        progress: &FrequencyDomainSweepProgress,
        state: &str,
        status: Option<&str>,
        complete: Option<bool>,
    ) {
        let progress_json: Value = serde_json::from_str(&progress.progress_json)
            .expect("progress_json should be valid JSON");
        assert_eq!(
            progress_json["schema_version"],
            "frequency_domain_sweep_progress.v1"
        );
        assert_eq!(progress_json["state"], state);
        assert_eq!(
            progress_json["total_frequency_points"],
            progress.total_frequency_points
        );
        assert_eq!(
            progress_json["completed_frequency_points"],
            progress.completed_frequency_points
        );
        assert_eq!(
            progress_json["written_frequency_point_artifacts"],
            progress.written_frequency_point_artifacts
        );
        assert_eq!(
            progress_json["current_frequency_hz"],
            progress.current_frequency_hz
        );
        assert_eq!(
            progress_json["partial_artifacts_available"],
            progress.partial_artifacts_available
        );
        assert_eq!(
            progress_json["latest_artifact_manifest_path"],
            progress.latest_artifact_manifest_path
        );
        if let Some(expected_status) = status {
            assert_eq!(progress_json["status"], expected_status);
        }
        if let Some(expected_complete) = complete {
            assert_eq!(progress_json["complete"], expected_complete);
        }
    }

    #[test]
    fn frequency_domain_manifest_preserves_response_and_eigen_namespaces() {
        let manifest = frequency_domain_manifest_v1();

        assert_eq!(manifest.schema_version, "frequency_domain_manifest.v1");
        assert!(manifest.existing_frequency_response_namespace_preserved);
        assert_eq!(manifest.family_namespace, "frequencyDomain");
        assert_eq!(manifest.eigen_namespace, "eigen");
        assert_eq!(manifest.response.study_kind, "frequency_response");
        assert_eq!(manifest.eigenmodes.study_kind, "eigenmodes");
        assert_eq!(
            manifest.response.driven_response_available,
            manifest.response.status == "ok"
        );
        assert!(!manifest.floquet_nonzero_k_response_supported);
        let modal_cpu_ok = manifest.eigenmodes.status == "ok";
        assert_eq!(manifest.eigenmodes.modal_solver_available, modal_cpu_ok);
        assert_eq!(manifest.eigenmodes.floquet_modal_available, modal_cpu_ok);
        assert_eq!(manifest.eigenmodes.dynamic_demag_k_available, modal_cpu_ok);
        assert_eq!(
            manifest.floquet_nonzero_k_demag_supported,
            manifest.eigenmodes.dynamic_demag_k_available
                || manifest.capabilities.modal.production_gpu.status == "production_executable"
        );
        assert_eq!(
            manifest.capabilities.modal.production_cpu.status,
            if modal_cpu_ok {
                "production_executable"
            } else {
                "unsupported"
            }
        );
        assert!(matches!(
            manifest.capabilities.modal.production_gpu.status.as_str(),
            "unsupported" | "production_executable"
        ));
        assert_eq!(
            manifest.capabilities.response.magnetic_cpu.status,
            "partial_production_executable"
        );
        assert!(manifest
            .capabilities
            .response
            .magnetic_cpu
            .reason
            .contains("bulk-DMI"));
        assert!(
            matches!(
                manifest.capabilities.response.magnetic_gpu.status.as_str(),
                "unsupported" | "partial_production_executable"
            ),
            "magnetic GPU capability must be derived from native frequency-domain availability"
        );
        assert_eq!(
            manifest.capabilities.demag.floquet_dynamic_k.status,
            if manifest.floquet_nonzero_k_demag_supported {
                "partial_production_executable"
            } else {
                "unsupported"
            }
        );
        assert_eq!(
            manifest.capabilities.dispersion.reference_cpu.status,
            "reference_executable"
        );
        assert_eq!(
            manifest.capabilities.dispersion.production_cpu.status,
            if modal_cpu_ok {
                "production_executable"
            } else {
                "partial_production_executable"
            }
        );
        assert_eq!(
            manifest
                .capabilities
                .dispersion
                .production_cpu_gamma_k_path
                .status,
            "partial_production_executable"
        );
        assert!(manifest
            .capabilities
            .dispersion
            .production_cpu_gamma_k_path
            .reason
            .contains("gamma-equivalent"));
        assert!(manifest
            .capabilities
            .dispersion
            .production_cpu
            .reason
            .contains("Bloch/Floquet tangent payload"));
        assert!(matches!(
            manifest.capabilities.dispersion.production_gpu.status.as_str(),
            "unsupported" | "production_executable"
        ));
        assert_eq!(
            manifest.capabilities.visualization.mode_3d_overlay.status,
            "reference_executable"
        );
    }

    #[test]
    fn modal_and_floquet_capabilities_reflect_native_availability() {
        let cpu_ok = FrequencyDomainAvailability {
            status: "ok".to_string(),
            study_kind: "eigenmodes".to_string(),
            driven_response_available: false,
            modal_solver_available: true,
            static_periodic_response_available: false,
            floquet_modal_available: true,
            floquet_response_available: false,
            dynamic_demag_k_available: true,
            gpu_available: false,
            reason: String::new(),
            diagnostics_json: "{\"execution_lane\":\"native_fem_modal_cpu\"}".to_string(),
        };
        let gpu_ok = FrequencyDomainAvailability {
            gpu_available: true,
            diagnostics_json: "{\"execution_lane\":\"native_fem_modal_gpu_cudss\"}".to_string(),
            ..cpu_ok.clone()
        };
        let unavailable = FrequencyDomainAvailability {
            status: "unavailable".to_string(),
            study_kind: "eigenmodes".to_string(),
            driven_response_available: false,
            modal_solver_available: false,
            static_periodic_response_available: false,
            floquet_modal_available: false,
            floquet_response_available: false,
            dynamic_demag_k_available: false,
            gpu_available: false,
            reason: "built without native modal".to_string(),
            diagnostics_json: "{}".to_string(),
        };

        assert_eq!(
            modal_cpu_capability_from_availability(&cpu_ok).status,
            "production_executable"
        );
        assert_eq!(
            modal_gpu_capability_from_availability(&gpu_ok).status,
            "production_executable"
        );
        assert_eq!(
            floquet_modal_boundary_capability_from_availability(&cpu_ok, &unavailable).status,
            "production_executable"
        );
        assert_eq!(
            floquet_dynamic_demag_k_capability_from_availability(&cpu_ok, &gpu_ok).status,
            "partial_production_executable"
        );
        assert_eq!(
            dispersion_production_cpu_capability_from_availability(&cpu_ok).status,
            "production_executable"
        );
        assert_eq!(
            dispersion_production_gpu_capability_from_availability(&gpu_ok).status,
            "production_executable"
        );
        assert_eq!(
            modal_cpu_capability_from_availability(&unavailable).status,
            "unsupported"
        );
        assert_eq!(
            modal_gpu_capability_from_availability(&unavailable).status,
            "unsupported"
        );
        assert_eq!(
            floquet_modal_boundary_capability_from_availability(&unavailable, &unavailable).status,
            "semantic_only"
        );
        assert_eq!(
            floquet_dynamic_demag_k_capability_from_availability(&unavailable, &unavailable).status,
            "unsupported"
        );
        assert_eq!(
            dispersion_production_gpu_capability_from_availability(&unavailable).status,
            "unsupported"
        );
    }

    #[test]
    fn magnetic_gpu_capability_reflects_strict_gpu_no_demag_availability() {
        let capability = magnetic_gpu_capability_from_availability(&FrequencyDomainAvailability {
            status: "ok".to_string(),
            study_kind: "frequency_response".to_string(),
            driven_response_available: true,
            modal_solver_available: false,
            static_periodic_response_available: false,
            floquet_modal_available: false,
            floquet_response_available: false,
            dynamic_demag_k_available: false,
            gpu_available: true,
            reason: String::new(),
            diagnostics_json: "{\"execution_lane\":\"native_fem_mfem_frequency_domain_gpu\"}"
                .to_string(),
        });

        assert_eq!(capability.status, "partial_production_executable");
        assert!(capability
            .reason
            .contains("native_fem_mfem_frequency_domain_gpu"));

        let unavailable = magnetic_gpu_capability_from_availability(&FrequencyDomainAvailability {
            status: "unavailable".to_string(),
            study_kind: "frequency_response".to_string(),
            driven_response_available: false,
            modal_solver_available: false,
            static_periodic_response_available: false,
            floquet_modal_available: false,
            floquet_response_available: false,
            dynamic_demag_k_available: false,
            gpu_available: false,
            reason: "built without fem-gpu".to_string(),
            diagnostics_json: "{}".to_string(),
        });

        assert_eq!(unavailable.status, "unsupported");
        assert!(unavailable.reason.contains("built without fem-gpu"));
    }

    #[test]
    fn frequency_domain_sweep_progress_tracks_partial_artifact_contract() {
        let progress = FrequencyDomainSweepProgress::not_started(11);

        assert_eq!(progress.total_frequency_points, 11);
        assert_eq!(progress.completed_frequency_points, 0);
        assert_eq!(progress.written_frequency_point_artifacts, 0);
        assert_eq!(progress.current_frequency_hz, 0.0);
        assert!(!progress.partial_artifacts_available);
        assert!(progress.latest_artifact_manifest_path.is_empty());
        assert_progress_json_checkpoint(&progress, "not_started", None, None);
    }

    #[test]
    fn frequency_domain_sweep_progress_tracks_interrupted_partial_contract() {
        let progress = FrequencyDomainSweepProgress::interrupted(
            11,
            3,
            3,
            4.2e9,
            "frequency_domain/manifest.v1.json",
        );

        assert_eq!(progress.total_frequency_points, 11);
        assert_eq!(progress.completed_frequency_points, 3);
        assert_eq!(progress.written_frequency_point_artifacts, 3);
        assert_eq!(progress.current_frequency_hz, 4.2e9);
        assert!(progress.partial_artifacts_available);
        assert_eq!(
            progress.latest_artifact_manifest_path,
            "frequency_domain/manifest.v1.json"
        );
        assert_progress_json_checkpoint(&progress, "interrupted", Some("interrupted"), Some(false));
    }

    #[test]
    fn frequency_domain_sweep_progress_tracks_cancel_requested_contract() {
        let progress = FrequencyDomainSweepProgress::cancelling(
            11,
            3,
            3,
            4.2e9,
            "frequency_domain/manifest.v1.json",
        );

        assert_eq!(progress.total_frequency_points, 11);
        assert_eq!(progress.completed_frequency_points, 3);
        assert_eq!(progress.written_frequency_point_artifacts, 3);
        assert_eq!(progress.current_frequency_hz, 4.2e9);
        assert!(progress.partial_artifacts_available);
        assert_eq!(
            progress.latest_artifact_manifest_path,
            "frequency_domain/manifest.v1.json"
        );
        assert_progress_json_checkpoint(
            &progress,
            "cancel_requested",
            Some("cancel_requested"),
            Some(false),
        );
    }

    #[test]
    fn frequency_domain_sweep_progress_tracks_completed_artifact_contract() {
        let progress = FrequencyDomainSweepProgress::completed(
            11,
            11,
            11,
            5.5e9,
            "response/artifact_manifest.json",
        );

        assert_eq!(progress.total_frequency_points, 11);
        assert_eq!(progress.completed_frequency_points, 11);
        assert_eq!(progress.written_frequency_point_artifacts, 11);
        assert_eq!(progress.current_frequency_hz, 5.5e9);
        assert!(progress.partial_artifacts_available);
        assert_eq!(
            progress.latest_artifact_manifest_path,
            "response/artifact_manifest.json"
        );
        assert_progress_json_checkpoint(&progress, "completed", Some("ready"), Some(true));
    }
}

fn explicit_selection_from_problem(problem: &ProblemIR) -> bool {
    problem
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(Value::as_object)
        .and_then(|selection| selection.get("explicit_selection"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

#[cfg(test)]
mod initial_timestep_tests {
    use super::{
        is_native_fem_cpu_available, is_native_fem_time_domain_available, resolve_timestep_policy,
        InitialTimestepReason, LlgTimestepQualificationId, RequestedTimestepPolicy,
        ResolvedTimestepPolicy, TimestepExecutionLane, TimestepValidationState,
    };

    fn adaptive(dt_initial: Option<f64>) -> fullmag_ir::AdaptiveTimeStepIR {
        fullmag_ir::AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
            atol: 1e-6,
            rtol: 1e-3,
            dt_initial,
            dt_min: 1e-15,
            dt_max: Some(1e-12),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        }
    }

    #[test]
    fn fixed_and_adaptive_together_fail_closed() {
        let error = resolve_timestep_policy(
            Some(fullmag_ir::IntegratorChoice::Rk45),
            Some(2e-13),
            Some(&adaptive(Some(5e-14))),
            TimestepExecutionLane::fdm_cpu(),
        )
        .expect_err("exactly-one policy must reject both");
        assert!(error.message.contains("exactly one"));
    }

    #[test]
    fn explicit_initial_equal_to_min_remains_explicit() {
        let policy = resolve_timestep_policy(
            Some(fullmag_ir::IntegratorChoice::Rk45),
            None,
            Some(&adaptive(Some(1e-15))),
            TimestepExecutionLane::fdm_cpu(),
        )
        .unwrap();
        assert!(matches!(
            policy.requested,
            RequestedTimestepPolicy::Adaptive {
                dt_initial_s: Some(1e-15),
                ..
            }
        ));
        assert!(matches!(
            policy.resolved,
            ResolvedTimestepPolicy::Adaptive {
                dt_initial_s: 1e-15,
                dt_initial_reason: InitialTimestepReason::Explicit,
                estimator_order: 4,
                ..
            }
        ));
    }

    #[test]
    fn missing_initial_resolves_exactly_to_dt_min() {
        let policy = resolve_timestep_policy(
            Some(fullmag_ir::IntegratorChoice::Rk23),
            None,
            Some(&adaptive(None)),
            TimestepExecutionLane::fdm_cpu(),
        )
        .unwrap();
        assert!(matches!(
            policy.requested,
            RequestedTimestepPolicy::Adaptive {
                dt_initial_s: None,
                ..
            }
        ));
        assert!(matches!(
            policy.resolved,
            ResolvedTimestepPolicy::Adaptive {
                dt_initial_s: 1e-15,
                dt_initial_reason: InitialTimestepReason::DtMinDefault,
                estimator_order: 2,
                ..
            }
        ));
    }

    #[test]
    fn adaptive_missing_dt_max_fails_closed() {
        let mut config = adaptive(None);
        config.dt_max = None;
        let error = resolve_timestep_policy(
            Some(fullmag_ir::IntegratorChoice::Rk45),
            None,
            Some(&config),
            TimestepExecutionLane::fdm_cpu(),
        )
        .unwrap_err();
        assert!(error.message.contains("dt_max"));
    }

    #[test]
    fn adaptive_policy_rejects_invalid_controller_values() {
        let invalid_configs: Vec<(&str, Box<dyn Fn(&mut fullmag_ir::AdaptiveTimeStepIR)>)> = vec![
            ("negative atol", Box::new(|config| config.atol = -1.0)),
            ("non-finite rtol", Box::new(|config| config.rtol = f64::NAN)),
            (
                "both tolerances zero",
                Box::new(|config| {
                    config.atol = 0.0;
                    config.rtol = 0.0;
                }),
            ),
            ("safety above one", Box::new(|config| config.safety = 1.1)),
            (
                "growth not above one",
                Box::new(|config| config.growth_limit = 1.0),
            ),
            (
                "shrink not below one",
                Box::new(|config| config.shrink_limit = 1.0),
            ),
            (
                "invalid rotation guard",
                Box::new(|config| config.max_spin_rotation = Some(0.0)),
            ),
            (
                "invalid norm guard",
                Box::new(|config| config.norm_tolerance = Some(f64::INFINITY)),
            ),
        ];

        for (case, mutate) in invalid_configs {
            let mut config = adaptive(None);
            mutate(&mut config);
            assert!(
                resolve_timestep_policy(
                    Some(fullmag_ir::IntegratorChoice::Rk45),
                    None,
                    Some(&config),
                    TimestepExecutionLane::fdm_cpu(),
                )
                .is_err(),
                "{case} must fail closed"
            );
        }
    }

    #[test]
    fn max_error_policy_accepts_zero_rtol() {
        let mut config = adaptive(None);
        config.tolerance_mode = fullmag_ir::AdaptiveToleranceModeIR::MaxError;
        config.atol = 1e-6;
        config.rtol = 0.0;
        resolve_timestep_policy(
            Some(fullmag_ir::IntegratorChoice::Rk45),
            None,
            Some(&config),
            TimestepExecutionLane::fdm_cpu(),
        )
        .expect("max_error uses atol and permits rtol=0");
    }

    #[test]
    fn max_error_policy_rejects_nonzero_rtol() {
        let mut config = adaptive(None);
        config.tolerance_mode = fullmag_ir::AdaptiveToleranceModeIR::MaxError;
        config.atol = 1e-6;
        config.rtol = 1e-3;
        let error = resolve_timestep_policy(
            Some(fullmag_ir::IntegratorChoice::Rk45),
            None,
            Some(&config),
            TimestepExecutionLane::fdm_cpu(),
        )
        .unwrap_err();
        assert!(error.message.contains("rtol == 0"));
    }

    #[test]
    fn timestep_execution_identity_roundtrips_for_all_explicit_runtime_lanes() {
        let cases = [
            (
                TimestepExecutionLane::fdm_cpu(),
                LlgTimestepQualificationId::ExplicitFixedFdmCpuDouble,
            ),
            (
                TimestepExecutionLane::fdm_cuda(fullmag_ir::ExecutionPrecision::Double),
                LlgTimestepQualificationId::ExplicitFixedFdmCudaDouble,
            ),
            (
                TimestepExecutionLane::fem_cpu(fullmag_ir::ExecutionPrecision::Double),
                LlgTimestepQualificationId::ExplicitFixedFemCpuDouble,
            ),
            (
                TimestepExecutionLane::fem_gpu(fullmag_ir::ExecutionPrecision::Double),
                LlgTimestepQualificationId::ExplicitFixedFemGpuDouble,
            ),
        ];

        for (lane, expected_qualification) in cases {
            let policy = resolve_timestep_policy(
                Some(fullmag_ir::IntegratorChoice::Rk45),
                Some(1e-15),
                None,
                lane,
            )
            .expect("fixed timestep lane must resolve");
            let roundtrip: super::TimestepPolicyProvenance =
                serde_json::from_value(serde_json::to_value(&policy).unwrap()).unwrap();
            assert_eq!(roundtrip, policy);
            assert_eq!(
                roundtrip.execution_identity.qualification_id,
                expected_qualification
            );
            assert_eq!(roundtrip.execution_identity.backend, lane.backend);
            assert_eq!(roundtrip.execution_identity.device, lane.device);
            assert_eq!(roundtrip.execution_identity.precision, lane.precision);
            assert_eq!(
                roundtrip.execution_identity.integrator,
                fullmag_ir::IntegratorChoice::Rk45
            );
            assert_eq!(
                roundtrip.execution_identity.timestep_policy,
                super::TimestepPolicyKind::Fixed
            );
            assert_eq!(
                roundtrip.execution_identity.qualification_registry_version,
                "fullmag.llg_timestep_qualification_registry.v1"
            );
            let binding = super::timestep_qualification::compiled_binding();
            let expected = super::resolve_timestep_execution_identity(
                lane, fullmag_ir::IntegratorChoice::Rk45, false,
                binding.map(|(_, artifact)| artifact), binding.map(|(inputs, _)| inputs),
            ).expect("explicit binding must resolve");
            assert_eq!(roundtrip.execution_identity, expected);
            if binding.is_none() {
                assert_eq!(expected.validation_state, TimestepValidationState::Unvalidated);
                assert!(expected.qualification_artifact_sha256.is_none());
            }
        }
    }

    #[test]
    fn adaptive_fdm_cuda_identity_requires_a_verified_build_binding() {
        for (precision, qualification) in [
            (fullmag_ir::ExecutionPrecision::Double,
             LlgTimestepQualificationId::ExplicitAdaptiveFdmCudaDouble),
            (fullmag_ir::ExecutionPrecision::Single,
             LlgTimestepQualificationId::ExplicitAdaptiveFdmCudaSingle),
        ] {
            let policy = resolve_timestep_policy(
                Some(fullmag_ir::IntegratorChoice::Rk45),
                None,
                Some(&adaptive(None)),
                TimestepExecutionLane::fdm_cuda(precision),
            ).expect("adaptive CUDA identity row is explicit");
            let identity = &policy.execution_identity;
            assert_eq!(identity.qualification_id, qualification);
            assert_eq!(identity.precision, precision);
            let roundtrip: super::TimestepPolicyProvenance =
                serde_json::from_value(serde_json::to_value(&policy).unwrap()).unwrap();
            assert_eq!(roundtrip, policy);
            let binding = super::timestep_qualification::compiled_binding();
            let expected = super::resolve_timestep_execution_identity(
                TimestepExecutionLane::fdm_cuda(precision), fullmag_ir::IntegratorChoice::Rk45, true,
                binding.map(|(_, artifact)| artifact), binding.map(|(inputs, _)| inputs),
            ).expect("explicit binding must resolve");
            assert_eq!(*identity, expected);
            if binding.is_none() {
                assert_eq!(identity.validation_state, TimestepValidationState::Unvalidated);
                assert!(identity.qualification_artifact_sha256.is_none());
                assert!(identity.runtime_source_inputs_sha256.is_none());
                assert!(identity.validated_scope.is_none());
                assert!(identity.qualification_validated_at.is_none());
                assert!(identity.qualification_validator_schema.is_none());
            }
        }
    }

    #[test]
    fn cpu_availability_drives_native_fem_time_domain_probe() {
        assert_eq!(
            is_native_fem_time_domain_available(),
            is_native_fem_cpu_available()
        );
    }
}

pub fn is_native_fdm_cuda_available() -> bool {
    native_fdm::is_cuda_available()
}

pub fn is_native_fem_gpu_available() -> bool {
    native_fem::is_gpu_available()
}

#[derive(Debug, Clone)]
pub struct NativeFemGpuStatus {
    pub built_with_mfem_stack: bool,
    pub built_with_cuda_runtime: bool,
    pub built_with_ceed: bool,
    pub reason_cpu: String,
    pub cpu_available: bool,
    pub available: bool,
    pub visible_cuda_device_count: i32,
    pub requested_gpu_index: i32,
    pub resolved_gpu_index: i32,
    pub memory_free_bytes: u64,
    pub memory_total_bytes: u64,
    pub reason_gpu: String,
}

pub fn native_fem_gpu_status() -> NativeFemGpuStatus {
    let availability = native_fem::native_availability();
    NativeFemGpuStatus {
        built_with_mfem_stack: availability.built_with_mfem_stack,
        built_with_cuda_runtime: availability.built_with_cuda_runtime,
        built_with_ceed: availability.built_with_ceed,
        reason_cpu: availability.reason_cpu,
        cpu_available: availability.native_fem_cpu_available,
        available: availability.native_fem_gpu_available,
        visible_cuda_device_count: availability.visible_cuda_device_count,
        requested_gpu_index: availability.requested_gpu_index,
        resolved_gpu_index: availability.resolved_gpu_index,
        memory_free_bytes: availability.memory_free_bytes,
        memory_total_bytes: availability.memory_total_bytes,
        reason_gpu: availability.reason_gpu,
    }
}

pub fn is_native_fem_cpu_available() -> bool {
    native_fem::is_cpu_available()
}

pub fn is_native_fem_time_domain_available() -> bool {
    native_fem::is_cpu_available()
}

fn fem_engine_kind(engine: dispatch::FemEngine) -> fem::engine::FemEngineKind {
    match engine {
        dispatch::FemEngine::CpuNative => fem::engine::FemEngineKind::CpuNative,
        dispatch::FemEngine::NativeGpu => fem::engine::FemEngineKind::NativeGpu,
    }
}

fn resolve_fem_frequency_response_use_gpu(
    problem: &ProblemIR,
    response: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Result<bool, RunError> {
    match response.requested_device {
        fullmag_ir::ExecutionDevice::Gpu => Ok(true),
        fullmag_ir::ExecutionDevice::Cpu => Ok(false),
        fullmag_ir::ExecutionDevice::Auto => {
            dispatch::resolve_auto_frequency_response_use_gpu(problem, response)
        }
    }
}

fn should_bind_fem_frequency_response_gpu(
    response: &fullmag_ir::FemFrequencyResponsePlanIR,
    resolved_use_gpu: Option<bool>,
) -> bool {
    resolved_use_gpu == Some(true)
        && response
            .solver_policy
            .as_ref()
            .and_then(|policy| policy.method)
            != Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference)
}

fn resolve_fem_coupled_frequency_response_engine(
    problem: &ProblemIR,
    response: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Result<Option<dispatch::EngineResolution<dispatch::FemEngine>>, RunError> {
    if !(response.include_mechanics || response.mechanical_plan.is_some()) {
        return Ok(None);
    }
    validate_fem_frequency_response_mechanics_execution_support(response)?;
    let resolution = dispatch::resolve_fem_engine_with_trail(problem)?;
    let use_gpu = matches!(resolution.engine, dispatch::FemEngine::NativeGpu);
    if matches!(response.requested_device, fullmag_ir::ExecutionDevice::Gpu) && !use_gpu {
        return Err(RunError {
            message: "Coupled FEM frequency_response requested GPU execution, but FEM engine resolved to CPU; refusing silent fallback".to_string(),
        });
    }
    Ok(Some(resolution))
}

pub(crate) fn attach_resolved_fallback_to_executed_run(
    executed: &mut types::ExecutedRun,
    fallback: Option<ResolvedFallback>,
) {
    if executed.provenance.resolved_fallback.is_none() {
        executed.provenance.resolved_fallback = fallback;
    }
}

pub(crate) fn attach_fem_crossover_decision_to_executed_run(
    executed: &mut crate::types::ExecutedRun,
    decision: Option<FemCrossoverDecision>,
) {
    if executed.provenance.fem_crossover_decision.is_none() {
        executed.provenance.fem_crossover_decision = decision;
    }
}

pub(crate) fn attach_gpu_selection_provenance_to_executed_run(
    executed: &mut crate::types::ExecutedRun,
    provenance: Option<fullmag_ir::GpuSelectionProvenanceIR>,
) {
    if executed.provenance.gpu_selection.is_none() {
        executed.provenance.gpu_selection = provenance;
    }
}

/// Copy the canonical planner resolution into the execution artifact contract.
/// The runner's concrete engine remains authoritative for device and fallback
/// facts; the plan remains authoritative for what the author requested before
/// `auto` was resolved.
pub(crate) fn attach_plan_integrator_resolution(
    executed: &mut types::ExecutedRun,
    plan: &fullmag_ir::ExecutionPlanIR,
) {
    attach_plan_integrator_resolution_to_provenance(&mut executed.provenance, plan);
}

pub(crate) fn attach_plan_integrator_resolution_to_provenance(
    provenance: &mut ExecutionProvenance,
    plan: &fullmag_ir::ExecutionPlanIR,
) {
    let Some(resolution) = plan.provenance.integrator_resolution.as_ref() else {
        return;
    };
    provenance.requested_integrator = resolution
        .requested_integrator
        .map(|integrator| integrator.as_str().to_string());
    provenance.resolved_integrator = resolution
        .resolved_integrator
        .map(integrator_choice_name)
        .map(str::to_string);
}

/// Fail closed when a graph-bearing execution plan reaches the runner without
/// the typed graph provenance produced by the planner.  The graph revision is
/// compared with the authored ProblemIR revision so artifacts cannot silently
/// mix a scene snapshot with a stale mesh/lane resolution.
pub(crate) fn require_physics_graph_runtime_provenance(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<(), RunError> {
    let expected_scene_revision = problem
        .physics_graph
        .as_ref()
        .and_then(|graph| graph.get("scene_revision"))
        .and_then(serde_json::Value::as_u64);
    let Some(expected_scene_revision) = expected_scene_revision else {
        if plan.provenance.physics_graph.is_some() {
            return Err(RunError {
                message:
                    "physics_graph runtime provenance exists without an authored scene revision"
                        .to_string(),
            });
        }
        return Ok(());
    };
    let Some(provenance) = plan.provenance.physics_graph.as_ref() else {
        return Err(RunError {
            message: "physics_graph runtime provenance is missing from the execution plan"
                .to_string(),
        });
    };
    if provenance.schema_version != fullmag_ir::PHYSICS_GRAPH_RUNTIME_PROVENANCE_SCHEMA {
        return Err(RunError {
            message: format!(
                "unsupported physics_graph runtime provenance schema '{}'",
                provenance.schema_version
            ),
        });
    }
    let expected_graph_sha256 = fullmag_plan::physics_graph_sha256(problem)
        .map_err(|reasons| RunError {
            message: reasons.join("; "),
        })?
        .ok_or_else(|| RunError {
            message: "physics_graph runtime provenance has no authored graph digest".to_string(),
        })?;
    if provenance.graph_sha256 != expected_graph_sha256 {
        return Err(RunError {
            message: "physics_graph runtime provenance graph_sha256 does not match authored graph"
                .to_string(),
        });
    }
    if provenance.scene_revision != expected_scene_revision {
        return Err(RunError {
            message: format!(
                "physics_graph runtime provenance scene revision {} does not match authored revision {}",
                provenance.scene_revision, expected_scene_revision
            ),
        });
    }
    if provenance.mesh_revision == 0 {
        return Err(RunError {
            message: "physics_graph runtime provenance has no mesh revision".to_string(),
        });
    }
    if provenance.resolved_lane != plan.common.resolved_backend {
        return Err(RunError {
            message: format!(
                "physics_graph runtime provenance resolved lane '{}' does not match execution plan lane '{}'",
                provenance.resolved_lane.as_str(),
                plan.common.resolved_backend.as_str()
            ),
        });
    }
    let mut module_ids = std::collections::BTreeSet::new();
    for module in &provenance.modules {
        if module.module_id.trim().is_empty() || !module_ids.insert(module.module_id.as_str()) {
            return Err(RunError {
                message:
                    "physics_graph runtime provenance contains an empty or duplicate module_id"
                        .to_string(),
            });
        }
        if module.scope.trim().is_empty() {
            return Err(RunError {
                message: format!(
                    "physics_graph runtime provenance module '{}' has an empty scope",
                    module.module_id
                ),
            });
        }
    }
    let expected_modules = fullmag_plan::resolve_physics_modules(problem, provenance.resolved_lane)
        .map_err(|reasons| RunError {
            message: reasons.join("; "),
        })?;
    if expected_modules.len() != provenance.modules.len() {
        return Err(RunError {
            message: "physics_graph runtime provenance module set does not match authored graph"
                .to_string(),
        });
    }
    for expected in expected_modules {
        let Some(actual) = provenance
            .modules
            .iter()
            .find(|module| module.module_id == expected.module_id)
        else {
            return Err(RunError {
                message: format!(
                    "physics_graph runtime provenance is missing module '{}'",
                    expected.module_id
                ),
            });
        };
        if actual.kind != expected.kind
            || actual.scope != expected.scope_key
            || actual.status != expected.status
            || actual.depends_on != expected.depends_on
            || actual.requested_lane.as_str() != expected.requested_lane
            || actual.resolved_lane.as_str() != expected.resolved_lane
            || actual.fem_marker_ids != expected.fem_marker_ids
            || actual.fdm_cell_mask_id != expected.fdm_cell_mask_id
        {
            return Err(RunError {
                message: format!(
                    "physics_graph runtime provenance module '{}' differs from authored resolution",
                    expected.module_id
                ),
            });
        }
    }
    let expected_realization =
        fullmag_plan::physics_graph_realization_provenance(problem, &plan.backend_plan, &[])
            .map_err(|reasons| RunError {
                message: reasons.join("; "),
            })?;
    if provenance.realization != expected_realization {
        return Err(RunError {
            message: "physics_graph runtime provenance concrete realization does not match the resolved mesh/grid".to_string(),
        });
    }
    Ok(())
}

pub(crate) fn integrator_choice_name(integrator: fullmag_ir::IntegratorChoice) -> &'static str {
    match integrator {
        fullmag_ir::IntegratorChoice::Heun => "heun",
        fullmag_ir::IntegratorChoice::Rk4 => "rk4",
        fullmag_ir::IntegratorChoice::Rk23 => "rk23",
        fullmag_ir::IntegratorChoice::Rk45 => "rk45",
        fullmag_ir::IntegratorChoice::Abm3 => "abm3",
    }
}

fn mixed_p1_runtime_supports_time_evolution(
    problem: &ProblemIR,
    fem_plan: Option<&fullmag_ir::FemPlanIR>,
) -> bool {
    matches!(problem.study, fullmag_ir::StudyIR::TimeEvolution { .. })
        && fem_plan.is_some_and(|fem| {
            matches!(
                fem.integrator,
                Some(
                    fullmag_ir::IntegratorChoice::Heun
                        | fullmag_ir::IntegratorChoice::Rk4
                        | fullmag_ir::IntegratorChoice::Rk23
                        | fullmag_ir::IntegratorChoice::Rk45
                )
            )
        })
}

fn mixed_v2_relaxation_matches_plan(
    study: &fullmag_ir::StudyIR,
    planned_algorithm: Option<fullmag_ir::RelaxationAlgorithmIR>,
) -> bool {
    let Some(planned_algorithm) = planned_algorithm else {
        return false;
    };
    let fullmag_ir::StudyIR::Relaxation { algorithm, .. } = study else {
        return false;
    };
    matches!(
        algorithm,
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
            | fullmag_ir::RelaxationAlgorithmIR::NonlinearCg
            | fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped
    ) && *algorithm == planned_algorithm
}

fn require_supported_mixed_v2_runtime_scope(
    problem: &ProblemIR,
    study_kind: &str,
    precision: fullmag_ir::ExecutionPrecision,
    fem_plan: Option<&fullmag_ir::FemPlanIR>,
    certificate: &fullmag_ir::MixedLayerTopologyCertificateV2IR,
    requested_device: &str,
) -> Result<(), RunError> {
    let mut failed_predicates = Vec::new();
    if problem.backend_policy.requested_backend != fullmag_ir::BackendTarget::Fem {
        failed_predicates.push("backend_not_fem");
    }
    if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
        failed_predicates.push("execution_mode_not_strict");
    }
    if problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double
        || precision != fullmag_ir::ExecutionPrecision::Double
    {
        failed_predicates.push("execution_precision_not_double");
    }
    if !matches!(requested_device, "cpu" | "gpu") {
        failed_predicates.push("explicit_device_cpu_or_gpu_required");
    }

    let body_count = certificate.magnetic_regions.len();
    if body_count < 2 {
        failed_predicates.push("v2_requires_multiple_magnetic_regions");
    }
    if problem.geometry.entries.len() != body_count {
        failed_predicates.push("geometry_region_count_differs_from_v2_certificate");
    }
    if problem.regions.len() != body_count {
        failed_predicates.push("region_count_differs_from_v2_certificate");
    }
    if problem.magnets.len() != body_count {
        failed_predicates.push("magnet_count_differs_from_v2_certificate");
    }
    if problem.materials.len() != body_count {
        failed_predicates.push("material_count_differs_from_v2_certificate");
    }
    if certificate
        .magnetic_regions
        .iter()
        .filter(|region| region.exact_sweep.is_some())
        .count()
        != 1
    {
        failed_predicates.push("v2_requires_one_exact_swept_region");
    }
    if !certificate.fallbacks_triggered.is_empty() {
        failed_predicates.push("mesh_fallback_triggered");
    }

    let Some(fem) = fem_plan else {
        failed_predicates.push("fem_relaxation_plan_missing");
        return Err(RunError {
            message: format!(
                "fem_mixed_p1_v2_runtime_scope_rejected: study={study_kind}; requested_device={requested_device}; precision={precision:?}; failed_predicates=[{}]; fallback=none",
                failed_predicates.join(",")
            ),
        });
    };
    if fem.fe_order != 1 {
        failed_predicates.push("fem_fe_order_not_p1");
    }
    if fem.precision != fullmag_ir::ExecutionPrecision::Double {
        failed_predicates.push("fem_precision_not_double");
    }
    if !fem.enable_exchange {
        failed_predicates.push("fem_exchange_disabled");
    }
    if !fem.enable_demag {
        failed_predicates.push("fem_demag_disabled");
    }
    if !matches!(
        fem.demag_realization,
        Some(
            fullmag_ir::ResolvedFemDemagIR::PoissonRobin
                | fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
        )
    ) {
        failed_predicates.push("fem_demag_realization_not_poisson_robin_or_dirichlet");
    }
    // Preserve the canonical planner's bounded relaxation policy.  The
    // runtime must not introduce a narrower algorithm whitelist after planning.
    let planned_relaxation = fem.relaxation.as_ref().map(|control| control.algorithm);
    if !mixed_v2_relaxation_matches_plan(&problem.study, planned_relaxation) {
        failed_predicates.push("v2_requires_matching_bounded_relaxation");
    }
    if !problem.object_regions.is_empty()
        || !problem.material_parameter_fields.is_empty()
        || !problem.couplings.is_empty()
        || !problem.current_modules.is_empty()
        || !problem.spin_torque_modules.is_empty()
        || problem.current_density.is_some()
        || problem.stt_degree.is_some()
        || problem.stt_beta.is_some()
        || problem.stt_spin_polarization.is_some()
        || problem.stt_lambda.is_some()
        || problem.stt_epsilon_prime.is_some()
        || problem.stt_thickness.is_some()
        || problem.stt_fixed_layer_position.is_some()
        || problem.temperature.is_some()
        || !problem.elastic_materials.is_empty()
        || !problem.elastic_bodies.is_empty()
        || !problem.magnetostriction_laws.is_empty()
        || !problem.mechanical_bcs.is_empty()
        || !problem.mechanical_interfaces.is_empty()
        || !problem.mechanical_loads.is_empty()
        || problem.pbc.is_some()
    {
        failed_predicates.push("unsupported_extended_module");
    }
    if problem.materials.iter().any(|material| {
        material.ms_field.is_some()
            || material.a_field.is_some()
            || material.alpha_field.is_some()
            || material.ku_field.is_some()
            || material.ku2_field.is_some()
            || material.kc1_field.is_some()
            || material.kc2_field.is_some()
            || material.kc3_field.is_some()
            || material.uniaxial_anisotropy_k2.is_some()
            || material.cubic_anisotropy_kc1.is_some()
            || material.cubic_anisotropy_kc2.is_some()
            || material.cubic_anisotropy_kc3.is_some()
            || material.cubic_anisotropy_axis1.is_some()
            || material.cubic_anisotropy_axis2.is_some()
            || material.interfacial_dmi.is_some()
            || material.bulk_dmi.is_some()
            || material.dind_field.is_some()
            || material.dbulk_field.is_some()
    }) {
        failed_predicates.push("v2_unbound_material_field");
    }
    if problem
        .field_drives
        .iter()
        .any(|drive| crate::time_events::resolved_field_drive_is_active(drive, &fem.time_stage))
    {
        failed_predicates.push("v2_regional_field_drive_not_bound_by_certificate");
    }

    let mut exchange_count = 0usize;
    let mut demag_count = 0usize;
    let mut unsupported_energy = false;
    let mut has_dmi = false;
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => exchange_count += 1,
            fullmag_ir::EnergyTermIR::Demag { realization }
                if matches!(
                    realization,
                    fullmag_ir::RequestedFemDemagIR::Auto
                        | fullmag_ir::RequestedFemDemagIR::PoissonRobin
                        | fullmag_ir::RequestedFemDemagIR::PoissonDirichlet
                ) => demag_count += 1,
            fullmag_ir::EnergyTermIR::InterfacialDmi { .. }
            | fullmag_ir::EnergyTermIR::BulkDmi { .. }
            | fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { .. } => has_dmi = true,
            fullmag_ir::EnergyTermIR::Zeeman { .. } => {}
            _ => unsupported_energy = true,
        }
    }
    if exchange_count == 0 {
        failed_predicates.push("missing_exchange");
    } else if exchange_count != 1 {
        failed_predicates.push("exchange_term_count_not_one");
    }
    if demag_count == 0 {
        failed_predicates.push("missing_qualified_demag");
    } else if demag_count != 1 {
        failed_predicates.push("demag_term_count_not_one");
    }
    if unsupported_energy {
        failed_predicates.push("unsupported_energy_term");
    }
    if has_dmi {
        failed_predicates.push("v2_dmi_not_bound_by_certificate");
    }

    if !failed_predicates.is_empty() {
        return Err(RunError {
            message: format!(
                "fem_mixed_p1_v2_runtime_scope_rejected: study={study_kind}; requested_device={requested_device}; precision={precision:?}; failed_predicates=[{}]; fallback=none",
                failed_predicates.join(",")
            ),
        });
    }
    Ok(())
}

fn require_supported_fem_topology(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<(), RunError> {
    let (mesh, build_report, precision, study_kind, fem_plan) = match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => return Ok(()),
        BackendPlanIR::Fem(fem) => (
            &fem.mesh,
            fem.mesh_build_report.as_ref(),
            fem.precision,
            "fem",
            Some(fem),
        ),
        BackendPlanIR::FemEigen(fem) => (
            &fem.mesh,
            fem.mesh_build_report.as_ref(),
            fem.precision,
            "fem_eigen",
            None,
        ),
        BackendPlanIR::FemFrequencyResponse(fem) => (
            &fem.mesh,
            fem.mesh_build_report.as_ref(),
            fem.precision,
            "fem_frequency_response",
            None,
        ),
        BackendPlanIR::Fdm(_)
        | BackendPlanIR::FdmMultilayer(_)
        | BackendPlanIR::FdmEigen(_)
        | BackendPlanIR::FdmFrequencyResponse(_)
        | BackendPlanIR::FemWaveguideOrbit(_)
        | BackendPlanIR::AntennaExternalLeadInspection(_) => return Ok(()),
    };
    let mut cell_families = mesh.cells.types.clone();
    cell_families.sort_unstable();
    cell_families.dedup();
    let mut facet_families = mesh.facets.types.clone();
    facet_families.sort_unstable();
    facet_families.dedup();
    let tetrahedral = !cell_families.is_empty()
        && cell_families
            .iter()
            .all(|family| *family == fullmag_ir::FemCellTypeIR::Tet4)
        && facet_families
            .iter()
            .all(|family| *family == fullmag_ir::FemFacetTypeIR::Tri3);
    let has_v1_certificate = build_report.is_some_and(|report| {
        report.mixed_layer_topology_certificate.is_some()
    });
    let has_v2_certificate = build_report.is_some_and(|report| {
        report.mixed_layer_topology_certificate_v2.is_some()
    });
    let has_pure_prism_certificate = build_report.is_some_and(|report| {
        report.pure_prism_topology_certificate.is_some()
    });
    let has_v3_certificate = build_report.is_some_and(|report| {
        report.mixed_layer_topology_certificate_v3.is_some()
    });
    let certificate_count = usize::from(has_v1_certificate)
        + usize::from(has_v2_certificate)
        + usize::from(has_pure_prism_certificate)
        + usize::from(has_v3_certificate);
    if certificate_count > 1 {
        let message = if has_v3_certificate {
            "fem_mixed_p1_runtime_certificate_rejected: V1, V2, pure_prism, and V3 certificates cannot be carried together; fallback=none"
        } else if has_v1_certificate && has_v2_certificate && !has_pure_prism_certificate {
            "fem_mixed_p1_runtime_certificate_rejected: V1 and V2 certificates cannot be carried together; fallback=none"
        } else {
            "fem_mixed_p1_runtime_certificate_rejected: V1, V2, and pure_prism certificates cannot be carried together; fallback=none"
        };
        return Err(RunError {
            message: message.to_string(),
        });
    }
    let has_mixed_metadata = build_report.is_some_and(|report| {
        has_v1_certificate
            || has_v2_certificate
            || has_pure_prism_certificate
            || has_v3_certificate
            || report.mixed_topology_provenance.is_some()
    });
    if tetrahedral {
        return if has_mixed_metadata {
            Err(RunError {
                message: "fem_mixed_p1_runtime_metadata_without_mixed_topology: mixed certificate/provenance cannot be attached to a tetrahedral plan".to_string(),
            })
        } else {
            Ok(())
        };
    }

    // Mirror crates/fullmag-plan/src/mesh.rs::reject_unsupported_mixed_topology:
    // v2 magnetoelastic FEM plans explicitly support Prism6/Hex8 (MITC6/ANS + EAS-1)
    // and mixed mechanical/air topologies (Prism6/Hex8 + Pyramid5 + Tet4) governed by
    // the mechanics planner contract without requiring a legacy mixed-P1 demag certificate
    // unless one was explicitly attached.
    let v2_mechanics_mixed_allowed = !has_mixed_metadata
        && fem_plan.is_some_and(|fem| {
            fem.mechanics.as_ref().is_some_and(|m| {
                m.mode != fullmag_ir::FemMechanicalModeIR::PrescribedStrain
            })
        })
        && !cell_families.is_empty()
        && cell_families.iter().all(|family| {
            matches!(
                family,
                fullmag_ir::FemCellTypeIR::Tet4
                    | fullmag_ir::FemCellTypeIR::Prism6
                    | fullmag_ir::FemCellTypeIR::Hex8
                    | fullmag_ir::FemCellTypeIR::Pyramid5
            )
        });
    if v2_mechanics_mixed_allowed {
        return Ok(());
    }

    let qualified_mixed_family = cell_families.len() == 3
        && cell_families.contains(&fullmag_ir::FemCellTypeIR::Tet4)
        && cell_families.contains(&fullmag_ir::FemCellTypeIR::Prism6)
        && cell_families.contains(&fullmag_ir::FemCellTypeIR::Pyramid5)
        && facet_families.iter().all(|family| {
            matches!(
                family,
                fullmag_ir::FemFacetTypeIR::Tri3 | fullmag_ir::FemFacetTypeIR::Quad4
            )
        })
        && facet_families.contains(&fullmag_ir::FemFacetTypeIR::Quad4);
    let qualified_pure_prism_family = cell_families == [fullmag_ir::FemCellTypeIR::Prism6]
        && facet_families.iter().all(|family| {
            matches!(
                family,
                fullmag_ir::FemFacetTypeIR::Tri3 | fullmag_ir::FemFacetTypeIR::Quad4
            )
        })
        && facet_families.contains(&fullmag_ir::FemFacetTypeIR::Quad4);
    if !qualified_mixed_family && !qualified_pure_prism_family {
        return Err(RunError {
            message: format!(
                "fem_typed_topology_unsupported_before_backend: cells={cell_families:?}; facets={facet_families:?}; study={study_kind}; fallback=none"
            ),
        });
    }

    let report = build_report.ok_or_else(|| RunError {
        message: if qualified_pure_prism_family {
            "fem_pure_prism_p2_runtime_certificate_required: shared-domain build report is missing; fallback=none".to_string()
        } else {
            "fem_mixed_p1_runtime_certificate_required: shared-domain build report is missing; fallback=none".to_string()
        },
    })?;
    if !report
        .fallbacks_triggered
        .as_ref()
        .is_some_and(Vec::is_empty)
        || report.degraded
    {
        return Err(RunError {
            message: format!(
                "{}: fallbacks_triggered={:?}; degraded={}; required=fallbacks_triggered[]+degraded_false; fallback=none",
                if qualified_pure_prism_family && !has_v3_certificate {
                    "fem_pure_prism_p2_runtime_build_report_rejected"
                } else {
                    "fem_mixed_p1_runtime_build_report_rejected"
                },
                report.fallbacks_triggered,
                report.degraded
            ),
        });
    }
    if let Some(certificate) = report.mixed_layer_topology_certificate_v3.as_ref() {
        return validate_and_check_mixed_v3_runtime_scope(
            problem,
            mesh,
            report,
            certificate,
            study_kind,
            precision,
            fem_plan,
        );
    }
    let (
        is_pure_prism,
        requested_layer_count,
        realized_layer_count,
        magnetic_plane_count,
        cert_fallbacks_empty,
        air_layers_valid,
        requested_device,
    ) = if qualified_pure_prism_family {
        if has_v1_certificate || has_v2_certificate {
            return Err(RunError {
                message: "fem_pure_prism_p2_runtime_certificate_rejected: mixed v1/v2 certificate cannot be attached to a pure prism mesh; fallback=none".to_string(),
            });
        }
        let certificate = report
            .pure_prism_topology_certificate
            .as_ref()
            .ok_or_else(|| RunError {
                message: "fem_pure_prism_p2_runtime_certificate_required: accepted pure prism topology certificate is missing; fallback=none".to_string(),
            })?;
        if certificate.topology_fingerprint_version != "v3" {
            return Err(RunError {
                message: format!(
                    "fem_pure_prism_p2_runtime_certificate_rejected: unsupported fingerprint version {}; required=v3; fallback=none",
                    certificate.topology_fingerprint_version
                ),
            });
        }
        let fingerprint = mesh
            .mixed_topology_fingerprint_v3()
            .map_err(|error| RunError {
                message: format!(
                    "fem_pure_prism_p2_runtime_certificate_rejected: {error}; fallback=none"
                ),
            })?;
        if certificate.topology_fingerprint != fingerprint {
            return Err(RunError {
                message: format!(
                    "fem_pure_prism_p2_runtime_certificate_stale: certificate={} mesh={fingerprint}; fallback=none",
                    certificate.topology_fingerprint
                ),
            });
        }
        fullmag_ir::validate_pure_prism_topology_certificate_against_mesh(mesh, certificate)
            .map_err(|reasons| RunError {
                message: format!(
                    "fem_pure_prism_p2_runtime_certificate_rejected: {}; fallback=none",
                    reasons.join("; ")
                ),
            })?;
        let provenance = report
            .mixed_topology_provenance
            .as_ref()
            .ok_or_else(|| RunError {
                message: "fem_pure_prism_p2_runtime_provenance_required: accepted certificate identity is not bound to the plan; fallback=none".to_string(),
            })?;
        if provenance.accepted_certificate_fingerprint != fingerprint
            || provenance.precision != precision
            || precision != problem.backend_policy.execution_precision
            || provenance.requested_topology != fullmag_ir::FemMeshTopologyFamilyIR::PurePrismP2
            || provenance.resolved_topology != fullmag_ir::FemMeshTopologyFamilyIR::PurePrismP2
        {
            return Err(RunError {
                message: "fem_pure_prism_p2_runtime_provenance_stale: plan provenance does not match the exact mesh fingerprint/topology/precision; fallback=none".to_string(),
            });
        }
        let requested_device = match provenance.requested_device {
            fullmag_ir::ExecutionDevice::Cpu => "cpu".to_string(),
            fullmag_ir::ExecutionDevice::Gpu => "gpu".to_string(),
            fullmag_ir::ExecutionDevice::Auto => "auto".to_string(),
        };
        let metadata_device =
            crate::solver_runtime::selection::effective_fem_device_request_from_metadata(problem);
        let expected_device = match metadata_device.as_str() {
            "cpu" => fullmag_ir::ExecutionDevice::Cpu,
            "gpu" | "cuda" => fullmag_ir::ExecutionDevice::Gpu,
            _ => fullmag_ir::ExecutionDevice::Auto,
        };
        if provenance.requested_device != expected_device {
            return Err(RunError {
                message: "fem_pure_prism_p2_runtime_provenance_stale: authored/managed device metadata does not match plan-bound effective device; fallback=none".to_string(),
            });
        }
        if provenance.capability_status != fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented {
            return Err(RunError {
                message: "fem_pure_prism_p2_runtime_provenance_stale: capability status must be implemented until managed public runtime proof exists; fallback=none".to_string(),
            });
        }
        (
            true,
            certificate.requested_layer_count,
            certificate.realized_layer_count,
            certificate.magnetic_plane_coordinates_m.len(),
            certificate.fallbacks_triggered.is_empty(),
            certificate.lower_air_layer_count > 0 && certificate.upper_air_layer_count > 0,
            requested_device,
        )
    } else {
        if has_pure_prism_certificate {
            return Err(RunError {
                message: "fem_mixed_p1_runtime_certificate_rejected: pure_prism certificate cannot be attached to a mixed prism/pyramid/tet mesh; fallback=none".to_string(),
            });
        }
        if let Some(certificate) = report.mixed_layer_topology_certificate_v2.as_ref() {
            let fingerprint = mesh
                .mixed_topology_fingerprint_for_version(&certificate.topology_fingerprint_version)
                .map_err(|error| RunError {
                    message: format!(
                        "fem_mixed_p1_v2_runtime_certificate_rejected: {error}; fallback=none"
                    ),
                })?;
            if certificate.topology_fingerprint != fingerprint {
                return Err(RunError {
                    message: format!(
                        "fem_mixed_p1_v2_runtime_certificate_stale: certificate={} mesh={fingerprint}; fallback=none",
                        certificate.topology_fingerprint
                    ),
                });
            }
            fullmag_ir::validate_mixed_layer_topology_certificate_v2_against_mesh(mesh, certificate)
                .map_err(|reasons| RunError {
                    message: format!(
                        "fem_mixed_p1_v2_runtime_certificate_rejected: {}; fallback=none",
                        reasons.join("; ")
                    ),
                })?;
            let provenance = report
                .mixed_topology_provenance
                .as_ref()
                .ok_or_else(|| RunError {
                    message: "fem_mixed_p1_runtime_provenance_required: accepted certificate identity is not bound to the plan; fallback=none".to_string(),
                })?;
            if provenance.accepted_certificate_fingerprint != fingerprint
                || provenance.precision != precision
                || precision != problem.backend_policy.execution_precision
                || provenance.requested_topology != fullmag_ir::FemMeshTopologyFamilyIR::MixedP1
                || provenance.resolved_topology != fullmag_ir::FemMeshTopologyFamilyIR::MixedP1
            {
                return Err(RunError {
                    message: "fem_mixed_p1_runtime_provenance_stale: plan provenance does not match the exact mesh fingerprint/topology/precision; fallback=none".to_string(),
                });
            }
            let requested_device = match provenance.requested_device {
                fullmag_ir::ExecutionDevice::Cpu => "cpu",
                fullmag_ir::ExecutionDevice::Gpu => "gpu",
                fullmag_ir::ExecutionDevice::Auto => "auto",
            };
            let metadata_device =
                crate::solver_runtime::selection::effective_fem_device_request_from_metadata(problem);
            let expected_device = match metadata_device.as_str() {
                "cpu" => fullmag_ir::ExecutionDevice::Cpu,
                "gpu" | "cuda" => fullmag_ir::ExecutionDevice::Gpu,
                _ => fullmag_ir::ExecutionDevice::Auto,
            };
            if provenance.requested_device != expected_device {
                return Err(RunError {
                    message: "fem_mixed_p1_runtime_provenance_stale: authored/managed device metadata does not match plan-bound effective device; fallback=none".to_string(),
                });
            }
            if provenance.capability_status
                != fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented
            {
                return Err(RunError {
                    message: "fem_mixed_p1_runtime_provenance_stale: capability status must be implemented until managed public runtime proof exists; fallback=none".to_string(),
                });
            }
            return require_supported_mixed_v2_runtime_scope(
                problem,
                study_kind,
                precision,
                fem_plan,
                certificate,
                requested_device,
            );
        }
        let certificate = report
            .mixed_layer_topology_certificate
            .as_ref()
            .ok_or_else(|| RunError {
                message: "fem_mixed_p1_runtime_certificate_required: accepted topology certificate is missing; fallback=none".to_string(),
            })?;
        let fingerprint = mesh
            .mixed_topology_fingerprint_for_version(&certificate.topology_fingerprint_version)
            .map_err(|error| RunError {
                message: format!("fem_mixed_p1_runtime_certificate_rejected: {error}; fallback=none"),
            })?;
        if certificate.topology_fingerprint != fingerprint {
            return Err(RunError {
                message: format!(
                    "fem_mixed_p1_runtime_certificate_stale: certificate={} mesh={fingerprint}; fallback=none",
                    certificate.topology_fingerprint
                ),
            });
        }
        fullmag_ir::validate_mixed_layer_topology_certificate_against_mesh(mesh, certificate).map_err(
            |reasons| RunError {
                message: format!(
                    "fem_mixed_p1_runtime_certificate_rejected: {}; fallback=none",
                    reasons.join("; ")
                ),
            },
        )?;
        let provenance = report
            .mixed_topology_provenance
            .as_ref()
            .ok_or_else(|| RunError {
                message: "fem_mixed_p1_runtime_provenance_required: accepted certificate identity is not bound to the plan; fallback=none".to_string(),
            })?;
        if provenance.accepted_certificate_fingerprint != fingerprint
            || provenance.precision != precision
            || precision != problem.backend_policy.execution_precision
            || provenance.requested_topology != fullmag_ir::FemMeshTopologyFamilyIR::MixedP1
            || provenance.resolved_topology != fullmag_ir::FemMeshTopologyFamilyIR::MixedP1
        {
            return Err(RunError {
                message: "fem_mixed_p1_runtime_provenance_stale: plan provenance does not match the exact mesh fingerprint/topology/precision; fallback=none".to_string(),
            });
        }
        let requested_device = match provenance.requested_device {
            fullmag_ir::ExecutionDevice::Cpu => "cpu".to_string(),
            fullmag_ir::ExecutionDevice::Gpu => "gpu".to_string(),
            fullmag_ir::ExecutionDevice::Auto => "auto".to_string(),
        };
        let metadata_device =
            crate::solver_runtime::selection::effective_fem_device_request_from_metadata(problem);
        let expected_device = match metadata_device.as_str() {
            "cpu" => fullmag_ir::ExecutionDevice::Cpu,
            "gpu" | "cuda" => fullmag_ir::ExecutionDevice::Gpu,
            _ => fullmag_ir::ExecutionDevice::Auto,
        };
        if provenance.requested_device != expected_device {
            return Err(RunError {
                message: "fem_mixed_p1_runtime_provenance_stale: authored/managed device metadata does not match plan-bound effective device; fallback=none".to_string(),
            });
        }
        if provenance.capability_status != fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented {
            return Err(RunError {
                message: "fem_mixed_p1_runtime_provenance_stale: capability status must be implemented until managed public runtime proof exists; fallback=none".to_string(),
            });
        }
        (
            false,
            certificate.requested_layer_count,
            certificate.realized_layer_count,
            certificate.magnetic_plane_coordinates_m.len(),
            certificate.fallbacks_triggered.is_empty(),
            true,
            requested_device,
        )
    };
    let mut exchange_count = 0usize;
    let mut demag_count = 0usize;
    let mut demag_realization_supported = true;
    let mut energy_supported = true;
    let resolved_demag_is_supported_poisson = fem_plan.is_some_and(|fem| {
        matches!(
            fem.demag_realization,
            Some(
                fullmag_ir::ResolvedFemDemagIR::PoissonRobin
                    | fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
            )
        )
    });
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => exchange_count += 1,
            fullmag_ir::EnergyTermIR::Demag { realization } => {
                demag_count += 1;
                if !matches!(
                    realization,
                    fullmag_ir::RequestedFemDemagIR::PoissonRobin
                        | fullmag_ir::RequestedFemDemagIR::PoissonDirichlet
                ) && !(*realization == fullmag_ir::RequestedFemDemagIR::Auto
                    && resolved_demag_is_supported_poisson)
                {
                    demag_realization_supported = false;
                }
            }
            fullmag_ir::EnergyTermIR::InterfacialDmi { .. }
            | fullmag_ir::EnergyTermIR::BulkDmi { .. }
            | fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { .. } => {}
            fullmag_ir::EnergyTermIR::Zeeman { .. } => {}
            _ => energy_supported = false,
        }
    }
    let mut failed_predicates = Vec::new();
    if problem.backend_policy.requested_backend != fullmag_ir::BackendTarget::Fem {
        failed_predicates.push("backend_not_fem");
    }
    if problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double {
        failed_predicates.push("execution_precision_not_double");
    }
    if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
        failed_predicates.push("execution_mode_not_strict");
    }
    if !matches!(requested_device.as_str(), "cpu" | "gpu") {
        failed_predicates.push("explicit_device_cpu_or_gpu_required");
    }
    let supports_time_evolution = mixed_p1_runtime_supports_time_evolution(problem, fem_plan);
    if let Some(fem) = fem_plan {
        if fem.fe_order != 1 {
            failed_predicates.push("fem_fe_order_not_p1");
        }
        if fem.precision != fullmag_ir::ExecutionPrecision::Double {
            failed_predicates.push("fem_precision_not_double");
        }
        if !fem.enable_exchange {
            failed_predicates.push("fem_exchange_disabled");
        }
        if !fem.enable_demag {
            failed_predicates.push("fem_demag_disabled");
        }
        if !matches!(
            fem.demag_realization,
            Some(
                fullmag_ir::ResolvedFemDemagIR::PoissonRobin
                    | fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
            )
        ) {
            failed_predicates.push("fem_demag_realization_not_poisson_robin_or_dirichlet");
        }
        if fem.relaxation.is_none() && !supports_time_evolution {
            failed_predicates.push("fem_relaxation_plan_missing");
        }
        if fem.relaxation.as_ref().is_some_and(|relaxation| {
            !matches!(
                relaxation.algorithm,
                fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
                    | fullmag_ir::RelaxationAlgorithmIR::NonlinearCg
                    | fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped
            )
        }) {
            failed_predicates.push("fem_relaxation_algorithm_unsupported");
        }
        if !fem.current_modules.is_empty() {
            failed_predicates.push("fem_current_modules_present");
        }
        if !fem.field_drives.is_empty() && !supports_time_evolution && fem.relaxation.is_none() {
            failed_predicates.push("fem_field_drives_present");
        }
        if fem.temperature.is_some() {
            failed_predicates.push("fem_temperature_present");
        }
        if fem.magnetoelastic.is_some() {
            failed_predicates.push("fem_magnetoelastic_present");
        }
        if fem.mechanics.is_some() {
            failed_predicates.push("fem_mechanics_present");
        }
    } else {
        failed_predicates.push("fem_relaxation_plan_missing");
    }
    if problem.geometry.entries.len() != 1 {
        failed_predicates.push("geometry_count_not_one");
    } else if !matches!(
        problem.geometry.entries[0],
        fullmag_ir::GeometryEntryIR::Box { .. }
    ) {
        failed_predicates.push("geometry_not_box");
    }
    if problem.regions.len() != 1 {
        failed_predicates.push("region_count_not_one");
    }
    if problem.materials.len() != 1 {
        failed_predicates.push("material_count_not_one");
    }
    if problem.magnets.len() != 1 {
        failed_predicates.push("magnet_count_not_one");
    }
    if !problem.object_regions.is_empty() {
        failed_predicates.push("object_region_count_not_zero");
    }
    if problem
        .materials
        .iter()
        .any(|material| material.ms_field.is_some())
    {
        failed_predicates.push("ms_field_not_uniform");
    }
    if problem
        .materials
        .iter()
        .any(|material| material.a_field.is_some())
    {
        failed_predicates.push("a_field_not_uniform");
    }
    if problem
        .materials
        .iter()
        .any(|material| material.alpha_field.is_some())
    {
        failed_predicates.push("alpha_field_not_uniform");
    }
    if !problem.material_parameter_fields.is_empty() {
        failed_predicates.push("material_parameter_fields_present");
    }
    if !problem.couplings.is_empty() {
        failed_predicates.push("couplings_present");
    }
    if !problem.current_modules.is_empty() {
        failed_predicates.push("current_modules_present");
    }
    if !problem.spin_torque_modules.is_empty() {
        failed_predicates.push("spin_torque_modules_present");
    }
    if problem.current_density.is_some() {
        failed_predicates.push("current_density_present");
    }
    if problem.stt_degree.is_some() {
        failed_predicates.push("stt_degree_present");
    }
    if problem.stt_beta.is_some() {
        failed_predicates.push("stt_beta_present");
    }
    if problem.stt_spin_polarization.is_some() {
        failed_predicates.push("stt_spin_polarization_present");
    }
    if problem.stt_lambda.is_some() {
        failed_predicates.push("stt_lambda_present");
    }
    if problem.stt_epsilon_prime.is_some() {
        failed_predicates.push("stt_epsilon_prime_present");
    }
    if problem.stt_thickness.is_some() {
        failed_predicates.push("stt_thickness_present");
    }
    if problem.stt_fixed_layer_position.is_some() {
        failed_predicates.push("stt_fixed_layer_position_present");
    }
    if problem.temperature.is_some() {
        failed_predicates.push("temperature_present");
    }
    if !problem.elastic_materials.is_empty() {
        failed_predicates.push("elastic_materials_present");
    }
    if !problem.elastic_bodies.is_empty() {
        failed_predicates.push("elastic_bodies_present");
    }
    if !problem.magnetostriction_laws.is_empty() {
        failed_predicates.push("magnetostriction_laws_present");
    }
    if !problem.mechanical_bcs.is_empty() {
        failed_predicates.push("mechanical_bcs_present");
    }
    if !problem.mechanical_interfaces.is_empty() {
        failed_predicates.push("mechanical_interfaces_present");
    }
    if !problem.mechanical_loads.is_empty() {
        failed_predicates.push("mechanical_loads_present");
    }
    if problem.pbc.is_some() {
        failed_predicates.push("periodic_boundary_conditions_present");
    }
    if exchange_count != 1 {
        failed_predicates.push("exchange_count_not_one");
    }
    if demag_count != 1 {
        failed_predicates.push("demag_count_not_one");
    }
    if !demag_realization_supported {
        failed_predicates.push("demag_realization_not_poisson_robin_or_dirichlet");
    }
    if !energy_supported {
        failed_predicates.push("unsupported_energy_term");
    }
    if is_pure_prism {
        if requested_layer_count == 0 {
            failed_predicates.push("certificate_requested_layer_count_not_supported");
        }
        if !air_layers_valid {
            failed_predicates.push("certificate_air_layer_count_not_supported");
        }
    } else if !(1..=3).contains(&requested_layer_count) {
        failed_predicates.push("certificate_requested_layer_count_not_supported");
    }
    if realized_layer_count != requested_layer_count {
        failed_predicates.push("certificate_realized_layer_count_mismatch");
    }
    if magnetic_plane_count != requested_layer_count as usize + 1 {
        failed_predicates.push("certificate_magnetic_plane_count_mismatch");
    }
    if !cert_fallbacks_empty {
        failed_predicates.push("certificate_fallbacks_triggered");
    }
    match &problem.study {
        fullmag_ir::StudyIR::Relaxation { algorithm, .. } => {
            if !matches!(
                algorithm,
                fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
                    | fullmag_ir::RelaxationAlgorithmIR::NonlinearCg
                    | fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped
            ) {
                failed_predicates.push("study_relaxation_algorithm_unsupported");
            }
        }
        fullmag_ir::StudyIR::TimeEvolution { .. } => {
            if !supports_time_evolution {
                failed_predicates.push("study_time_evolution_integrator_unsupported");
            }
        }
        _ => failed_predicates.push("study_not_relaxation_or_time_evolution"),
    }
    if !failed_predicates.is_empty() {
        let prefix = if is_pure_prism {
            "fem_pure_prism_p2_runtime_scope_rejected"
        } else {
            "fem_mixed_p1_runtime_scope_rejected"
        };
        return Err(RunError {
            message: format!(
                "{prefix}: study={study_kind}; requested_device={requested_device}; precision={precision:?}; required=explicit_cpu_or_gpu+strict+double+P1+exchange+poisson_robin_or_dirichlet+relaxation_PG_BB_NCG_LLG_overdamped_or_time_evolution_heun_rk4_rk23_rk45+regional_field_drive_supported_by_time_evolution; failed_predicates=[{}]; fallback=none",
                failed_predicates.join(",")
            ),
        });
    }
    Ok(())
}

fn validate_mixed_v3_certificate_on_mesh(
    mesh: &fullmag_ir::MeshIR,
    certificate: &fullmag_ir::MixedLayerTopologyCertificateV3IR,
    error_prefix: &str,
) -> Result<String, RunError> {
    if certificate.topology_fingerprint_version != "v3" {
        return Err(RunError {
            message: format!(
                "{error_prefix}_rejected: unsupported fingerprint version {}; required=v3; fallback=none",
                certificate.topology_fingerprint_version
            ),
        });
    }
    let fingerprint = mesh.mixed_topology_fingerprint_v3().map_err(|error| RunError {
        message: format!("{error_prefix}_rejected: {error}; fallback=none"),
    })?;
    if certificate.topology_fingerprint != fingerprint {
        return Err(RunError {
            message: format!(
                "{error_prefix}_stale: certificate={} mesh={fingerprint}; fallback=none",
                certificate.topology_fingerprint
            ),
        });
    }
    fullmag_ir::validate_mixed_layer_topology_certificate_v3_against_mesh(mesh, certificate)
        .map_err(|reasons| RunError {
            message: format!(
                "{error_prefix}_rejected: {}; fallback=none",
                reasons.join("; ")
            ),
        })?;
    Ok(fingerprint)
}

fn validate_and_check_mixed_v3_runtime_scope(
    problem: &ProblemIR,
    mesh: &fullmag_ir::MeshIR,
    report: &fullmag_ir::FemSharedDomainBuildReportIR,
    certificate: &fullmag_ir::MixedLayerTopologyCertificateV3IR,
    study_kind: &str,
    precision: fullmag_ir::ExecutionPrecision,
    fem_plan: Option<&fullmag_ir::FemPlanIR>,
) -> Result<(), RunError> {
    let fingerprint = validate_mixed_v3_certificate_on_mesh(
        mesh,
        certificate,
        "fem_mixed_v3_runtime_certificate",
    )?;
    let metadata_device =
        crate::solver_runtime::selection::effective_fem_device_request_from_metadata(problem);
    let requested_device = if let Some(provenance) = report.mixed_topology_provenance.as_ref() {
        if provenance.accepted_certificate_fingerprint != fingerprint
            || provenance.precision != precision
            || precision != problem.backend_policy.execution_precision
        {
            return Err(RunError {
                message: "fem_mixed_v3_runtime_provenance_stale: plan provenance does not match the exact mesh fingerprint/precision; fallback=none".to_string(),
            });
        }
        let expected_device = match metadata_device.as_str() {
            "cpu" => fullmag_ir::ExecutionDevice::Cpu,
            "gpu" | "cuda" => fullmag_ir::ExecutionDevice::Gpu,
            _ => fullmag_ir::ExecutionDevice::Auto,
        };
        if provenance.requested_device != expected_device {
            return Err(RunError {
                message: "fem_mixed_v3_runtime_provenance_stale: authored/managed device metadata does not match plan-bound effective device; fallback=none".to_string(),
            });
        }
        if provenance.capability_status != fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented
        {
            return Err(RunError {
                message: "fem_mixed_v3_runtime_provenance_stale: capability status must be implemented; fallback=none".to_string(),
            });
        }
        match provenance.requested_device {
            fullmag_ir::ExecutionDevice::Cpu => "cpu",
            fullmag_ir::ExecutionDevice::Gpu => "gpu",
            fullmag_ir::ExecutionDevice::Auto => "auto",
        }
    } else {
        match metadata_device.as_str() {
            "cpu" => "cpu",
            "gpu" | "cuda" => "gpu",
            _ => "auto",
        }
    };

    let mut failed_predicates = Vec::new();
    if problem.backend_policy.requested_backend != fullmag_ir::BackendTarget::Fem {
        failed_predicates.push("backend_not_fem");
    }
    if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
        failed_predicates.push("execution_mode_not_strict");
    }
    if problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double
        || precision != fullmag_ir::ExecutionPrecision::Double
    {
        failed_predicates.push("execution_precision_not_double");
    }
    if certificate.magnetic_regions.is_empty() {
        failed_predicates.push("v3_magnetic_regions_empty");
    }
    if !certificate.fallbacks_triggered.is_empty() {
        failed_predicates.push("certificate_fallbacks_triggered");
    }

    let mut exchange_count = 0usize;
    let mut demag_count = 0usize;
    let mut demag_realization_supported = true;
    let mut energy_supported = true;
    let mut has_thermal_noise = problem.temperature.is_some_and(|t| t > 0.0);
    let resolved_demag_is_supported_poisson = fem_plan.is_some_and(|fem| {
        !fem.enable_demag
            || matches!(
                fem.demag_realization,
                Some(
                    fullmag_ir::ResolvedFemDemagIR::PoissonRobin
                        | fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
                )
            )
    });
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => exchange_count += 1,
            fullmag_ir::EnergyTermIR::ThermalNoise { temperature, .. } => {
                if *temperature > 0.0 {
                    has_thermal_noise = true;
                }
            }
            fullmag_ir::EnergyTermIR::Demag { realization } => {
                demag_count += 1;
                if !matches!(
                    realization,
                    fullmag_ir::RequestedFemDemagIR::PoissonRobin
                        | fullmag_ir::RequestedFemDemagIR::PoissonDirichlet
                ) && !(*realization == fullmag_ir::RequestedFemDemagIR::Auto
                    && (study_kind == "fem_eigen" || resolved_demag_is_supported_poisson))
                {
                    demag_realization_supported = false;
                }
            }
            fullmag_ir::EnergyTermIR::Zeeman { .. }
            | fullmag_ir::EnergyTermIR::InterfacialDmi { .. }
            | fullmag_ir::EnergyTermIR::BulkDmi { .. }
            | fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { .. }
            | fullmag_ir::EnergyTermIR::OerstedCylinder { .. } => {}
            fullmag_ir::EnergyTermIR::OerstedField {
                model: fullmag_ir::OerstedFieldModelIR::FromCurrentSolution,
                ..
            } if fem_plan.is_some_and(|fem| {
                fem.mtj_interfaces
                    .as_ref()
                    .and_then(|m| m.tunnel_transport.as_ref())
                    .is_some_and(|t| t.oersted.enabled)
            }) => {}
            _ => energy_supported = false,
        }
    }
    if exchange_count == 0 {
        failed_predicates.push("exchange_missing");
    } else if exchange_count > 1 {
        failed_predicates.push("exchange_count_above_one");
    }
    if demag_count > 1 {
        failed_predicates.push("demag_count_above_one");
    }
    if !demag_realization_supported {
        failed_predicates.push("demag_realization_not_poisson_robin_or_dirichlet");
    }
    if !energy_supported {
        failed_predicates.push("unsupported_energy_term");
    }

    match study_kind {
        "fem" => {
            let Some(fem) = fem_plan else {
                failed_predicates.push("fem_plan_missing");
                return Err(RunError {
                    message: format!(
                        "fem_mixed_v3_runtime_scope_rejected: study={study_kind}; requested_device={requested_device}; precision={precision:?}; failed_predicates=[{}]; fallback=none",
                        failed_predicates.join(",")
                    ),
                });
            };
            if fem.fe_order != 1 {
                failed_predicates.push("fem_fe_order_not_p1");
            }
            if fem.precision != fullmag_ir::ExecutionPrecision::Double {
                failed_predicates.push("fem_precision_not_double");
            }
            if !fem.enable_exchange {
                failed_predicates.push("fem_exchange_disabled");
            }
            if fem.enable_demag
                && !matches!(
                    fem.demag_realization,
                    Some(
                        fullmag_ir::ResolvedFemDemagIR::PoissonRobin
                            | fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
                    )
                )
            {
                failed_predicates.push("fem_demag_realization_not_poisson_robin_or_dirichlet");
            }
            let thermal_active = has_thermal_noise || fem.temperature.is_some_and(|t| t > 0.0);
            if thermal_active
                && matches!(
                    &problem.study,
                    fullmag_ir::StudyIR::Relaxation { .. }
                        | fullmag_ir::StudyIR::Eigenmodes { .. }
                )
            {
                failed_predicates.push("fem_temperature_present");
            }
            if thermal_active && requested_device == "gpu" && fem.adaptive_timestep.is_some() {
                failed_predicates.push("fem_gpu_thermal_adaptive_unsupported");
            }
            if fem.magnetoelastic.is_some() {
                failed_predicates.push("fem_magnetoelastic_present");
            }
            let supports_time = mixed_p1_runtime_supports_time_evolution(problem, Some(fem));
            match &problem.study {
                fullmag_ir::StudyIR::Relaxation { algorithm, .. } => {
                    if !matches!(
                        algorithm,
                        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
                            | fullmag_ir::RelaxationAlgorithmIR::NonlinearCg
                            | fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped
                    ) || fem.relaxation.as_ref().is_none_or(|r| r.algorithm != *algorithm)
                    {
                        failed_predicates.push("study_relaxation_algorithm_unsupported");
                    }
                }
                fullmag_ir::StudyIR::TimeEvolution { .. } => {
                    if !supports_time {
                        failed_predicates.push("study_time_evolution_integrator_unsupported");
                    }
                }
                fullmag_ir::StudyIR::Hysteresis { .. } => {
                    if !matches!(
                        fem.integrator,
                        Some(
                            fullmag_ir::IntegratorChoice::Heun
                                | fullmag_ir::IntegratorChoice::Rk4
                                | fullmag_ir::IntegratorChoice::Rk23
                                | fullmag_ir::IntegratorChoice::Rk45
                        )
                    ) {
                        failed_predicates.push("study_hysteresis_integrator_unsupported");
                    }
                }
                fullmag_ir::StudyIR::IvSweep { .. }
                | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
                | fullmag_ir::StudyIR::RfFrequencySweep { .. } => {
                    if !fem
                        .mtj_interfaces
                        .as_ref()
                        .and_then(|m| m.tunnel_transport.as_ref())
                        .is_some_and(|t| !t.tunnel_barriers.is_empty())
                    {
                        failed_predicates.push("mtj_sweep_tunnel_transport_missing");
                    }
                    if !matches!(
                        fem.integrator,
                        Some(
                            fullmag_ir::IntegratorChoice::Heun
                                | fullmag_ir::IntegratorChoice::Rk4
                                | fullmag_ir::IntegratorChoice::Rk23
                                | fullmag_ir::IntegratorChoice::Rk45
                        )
                    ) {
                        failed_predicates.push("study_mtj_sweep_integrator_unsupported");
                    }
                }
                _ => failed_predicates.push("study_not_supported_for_mixed_v3"),
            }
        }
        "fem_eigen" => {
            if !matches!(problem.study, fullmag_ir::StudyIR::Eigenmodes { .. }) {
                failed_predicates.push("study_not_eigenmodes");
            }
            if has_thermal_noise {
                failed_predicates.push("fem_temperature_present");
            }
        }
        _ => failed_predicates.push("study_kind_unsupported_for_mixed_v3"),
    }

    if !failed_predicates.is_empty() {
        return Err(RunError {
            message: format!(
                "fem_mixed_v3_runtime_scope_rejected: study={study_kind}; requested_device={requested_device}; precision={precision:?}; failed_predicates=[{}]; fallback=none",
                failed_predicates.join(",")
            ),
        });
    }
    Ok(())
}

fn require_tetrahedral_fem_plan_mesh(
    mesh: &fullmag_ir::MeshIR,
    build_report: Option<&fullmag_ir::FemSharedDomainBuildReportIR>,
    study_kind: &str,
) -> Result<(), RunError> {
    let tetrahedral = !mesh.cells.types.is_empty()
        && mesh
            .cells
            .types
            .iter()
            .all(|family| *family == fullmag_ir::FemCellTypeIR::Tet4)
        && mesh
            .facets
            .types
            .iter()
            .all(|family| *family == fullmag_ir::FemFacetTypeIR::Tri3);
    let has_mixed_metadata = build_report.is_some_and(|report| {
        report.mixed_layer_topology_certificate.is_some()
            || report.mixed_layer_topology_certificate_v2.is_some()
            || report.mixed_layer_topology_certificate_v3.is_some()
            || report.pure_prism_topology_certificate.is_some()
            || report.mixed_topology_provenance.is_some()
    });
    if tetrahedral && !has_mixed_metadata {
        return Ok(());
    }
    Err(RunError {
        message: format!(
            "fem_typed_topology_unsupported_before_backend: study={study_kind}; supported_topology=tet4/tri3; fallback=none"
        ),
    })
}

pub(crate) fn field_only_plan_not_executable_as_llg() -> RunError {
    RunError {
        message: "field_only_plan_not_executable_as_llg: execute the selected resolved antenna action; no magnetic state or fallback is available".to_string(),
    }
}

pub fn fdm_bidirectional_mechanics_pending_error() -> RunError {
    RunError {
        message: "UnsupportedCapability(\"fdm_bidirectional_mechanics_pending_task7_task8_task9\"): bidirectional FDM magnetoelastic elastodynamics / quasistatic runtime execution is pending Tasks 7-9".to_string(),
    }
}

pub fn fem_bidirectional_mechanics_pending_error() -> RunError {
    RunError {
        message: "UnsupportedCapability(\"fem_bidirectional_mechanics_pending_task10_task11\"): bidirectional FEM magnetoelastic elastodynamics / quasistatic runtime execution is pending Tasks 10-11".to_string(),
    }
}

pub fn fem_coupled_spectral_pending_error() -> RunError {
    RunError {
        message: "UnsupportedCapability(\"fem_coupled_spectral_pending_task13\"): coupled FEM magnetoelastic eigenmodes / frequency_response runtime execution is pending Task 13".to_string(),
    }
}

pub fn validate_fdm_plan_mechanics_execution_support(
    plan: &fullmag_ir::FdmPlanIR,
) -> Result<(), RunError> {
    if let Some(elasto) = plan.elastodynamics.as_ref() {
        if elasto.mode != fullmag_ir::FdmMechanicalModeIR::PrescribedStrain {
            return Err(fdm_bidirectional_mechanics_pending_error());
        }
    }
    Ok(())
}

pub fn validate_fdm_multilayer_plan_mechanics_execution_support(
    plan: &fullmag_ir::FdmMultilayerPlanIR,
) -> Result<(), RunError> {
    if let Some(elasto) = plan.elastodynamics.as_ref() {
        if elasto.mode != fullmag_ir::FdmMechanicalModeIR::PrescribedStrain {
            return Err(fdm_bidirectional_mechanics_pending_error());
        }
    }
    Ok(())
}

pub fn validate_fem_plan_mechanics_execution_support(
    plan: &fullmag_ir::FemPlanIR,
) -> Result<(), RunError> {
    if let Some(mech) = plan.mechanics.as_ref() {
        if mech.mode != fullmag_ir::FemMechanicalModeIR::PrescribedStrain {
            return Err(fem_bidirectional_mechanics_pending_error());
        }
    }
    Ok(())
}

pub fn validate_fem_eigen_mechanics_execution_support(
    plan: &fullmag_ir::FemEigenPlanIR,
) -> Result<(), RunError> {
    if plan.include_mechanics || plan.mechanical_plan.is_some() {
        if plan.precision != fullmag_ir::ExecutionPrecision::Double {
            return Err(fem_coupled_spectral_pending_error());
        }
        if !plan.is_elastic_only() || plan.equilibrium_mechanics.is_some() {
            crate::fem::magnon_polaron::validate_equilibrium_mechanics_metadata(
                plan.equilibrium_mechanics.as_ref(),
                "eigenmodes",
            )?;
        }
    }
    Ok(())
}

pub fn validate_fem_frequency_response_mechanics_execution_support(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Result<(), RunError> {
    if plan.include_mechanics || plan.mechanical_plan.is_some() {
        if plan.precision != fullmag_ir::ExecutionPrecision::Double {
            return Err(fem_coupled_spectral_pending_error());
        }
        if !plan.is_elastic_only() || plan.equilibrium_mechanics.is_some() {
            crate::fem::magnon_polaron::validate_equilibrium_mechanics_metadata(
                plan.equilibrium_mechanics.as_ref(),
                "frequency_response",
            )?;
        }
    }
    Ok(())
}

pub fn validate_execution_plan_mechanics_support(
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<(), RunError> {
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => validate_fdm_plan_mechanics_execution_support(fdm),
        BackendPlanIR::FdmMultilayer(ml) => {
            validate_fdm_multilayer_plan_mechanics_execution_support(ml)
        }
        BackendPlanIR::Fem(fem) => validate_fem_plan_mechanics_execution_support(fem),
        BackendPlanIR::FemEigen(eigen) => validate_fem_eigen_mechanics_execution_support(eigen),
        BackendPlanIR::FemFrequencyResponse(fr) => {
            if fr.include_mechanics || fr.mechanical_plan.is_some() {
                fem::magnon_polaron::validate_harmonic_element_topology(fr, &plan.output_plan.outputs)?;
                frequency_response::validate_coupled_driven_outputs(&plan.output_plan.outputs, fr.is_elastic_only(), true)?;
            }
            validate_fem_frequency_response_mechanics_execution_support(fr)
        }
        BackendPlanIR::FdmEigen(eigen) => {
            fdm::spectral::validate_fdm_eigen_execution_support(eigen)
        }
        BackendPlanIR::FdmFrequencyResponse(fr) => {
            frequency_response::validate_coupled_driven_outputs(&plan.output_plan.outputs, fr.is_elastic_only(), true)?;
            fdm::spectral::validate_fdm_frequency_response_execution_support(fr)
        }
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_)
        | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_)
        | BackendPlanIR::FemWaveguideOrbit(_)
        | BackendPlanIR::AntennaExternalLeadInspection(_) => Ok(()),
    }
}

/// Device- and workflow-aware P0.1 mechanics execution guard.
///
/// Lifts the Task 5 fail-closed gate STRICTLY ONLY for non-hysteresis FDM CPU
/// (double precision, `FdmCpuElastodynamicsEngine`), FDM GPU (`fdm_gpu_cuda`,
/// double or single precision) single-grid (`FdmPlanIR`) and multilayer
/// (`FdmMultilayerPlanIR`) plans, and FEM CPU (double precision, `CpuNative`)
/// single-stage plans (Task 10). All FEM GPU (Task 11), coupled spectral
/// (`Eigenmodes`/`FrequencyResponse`, Tasks 13-14), hysteresis, and
/// interactive/live-preview streaming paths remain strictly fail-closed.
pub fn validate_execution_plan_mechanics_support_for_device(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<(), RunError> {
    let requested_device =
        crate::solver_runtime::selection::requested_registry_device_for_fdm(problem);
    let cpu_requested = requested_device == "cpu";
    let gpu_or_auto = matches!(requested_device.as_str(), "gpu" | "auto");
    let is_hysteresis = matches!(problem.study, fullmag_ir::StudyIR::Hysteresis { .. });
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            if fdm
                .elastodynamics
                .as_ref()
                .is_some_and(|e| e.mode != fullmag_ir::FdmMechanicalModeIR::PrescribedStrain)
            {
                let precision_ok = if cpu_requested {
                    fdm.precision == fullmag_ir::ExecutionPrecision::Double
                } else if gpu_or_auto {
                    matches!(
                        fdm.precision,
                        fullmag_ir::ExecutionPrecision::Double
                            | fullmag_ir::ExecutionPrecision::Single
                    )
                } else {
                    false
                };
                if is_hysteresis || !precision_ok {
                    return Err(fdm_bidirectional_mechanics_pending_error());
                }
            }
            Ok(())
        }
        BackendPlanIR::FdmMultilayer(ml) => {
            if ml
                .elastodynamics
                .as_ref()
                .is_some_and(|e| e.mode != fullmag_ir::FdmMechanicalModeIR::PrescribedStrain)
            {
                let precision_ok = if cpu_requested || gpu_or_auto {
                    ml.precision == fullmag_ir::ExecutionPrecision::Double
                } else {
                    false
                };
                if is_hysteresis || !precision_ok {
                    return Err(fdm_bidirectional_mechanics_pending_error());
                }
            }
            Ok(())
        }
        BackendPlanIR::Fem(fem) => {
            if fem
                .mechanics
                .as_ref()
                .is_some_and(|m| m.mode != fullmag_ir::FemMechanicalModeIR::PrescribedStrain)
            {
                let fem_requested_device =
                    crate::solver_runtime::selection::effective_fem_device_request_for_plan(
                        problem, fem,
                    );
                let fem_ok = matches!(fem_requested_device.as_str(), "cpu" | "gpu" | "auto")
                    && fem.precision == fullmag_ir::ExecutionPrecision::Double
                    && !is_hysteresis;
                if !fem_ok {
                    return Err(fem_bidirectional_mechanics_pending_error());
                }
            }
            Ok(())
        }
        _ => validate_execution_plan_mechanics_support(plan),
    }
}

/// Run a kernel-level native FEM CPU mechanics verification probe directly against
/// the production C++ MFEM operators (`MechanicalSubMeshSpace`, `MITC6/ANS+EAS-1`,
/// `B-bar`, `QuasistaticMechanicsSolver`, `GeneralizedAlphaStepper`, `ADE-CFS-PML`,
/// `QuadratureFdtLangevin`).
pub fn run_fem_cpu_mechanics_probe(case: &str) -> Result<String, RunError> {
    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    {
        let c_case = std::ffi::CString::new(case).map_err(|_| RunError {
            message: "FEM CPU mechanics probe case name contains interior NUL byte".to_string(),
        })?;
        let mut buf = vec![0u8; 131072];
        let rc = unsafe {
            fullmag_fem_sys::fullmag_fem_cpu_mechanics_probe_v1(
                c_case.as_ptr(),
                buf.as_mut_ptr() as *mut std::ffi::c_char,
                buf.len() as u64,
            )
        };
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let text = String::from_utf8_lossy(&buf[..end]).into_owned();
        if rc != fullmag_fem_sys::FULLMAG_FEM_OK {
            return Err(RunError {
                message: if text.is_empty() {
                    format!("fullmag_fem_cpu_mechanics_probe_v1 failed (rc={rc})")
                } else {
                    text
                },
            });
        }
        Ok(text)
    }
    #[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
    {
        let _ = case;
        Err(RunError {
            message:
                "fullmag-runner built without fem-native/fem-gpu feature; FEM CPU mechanics probe unavailable"
                    .to_string(),
        })
    }
}

/// Run a kernel-level native FEM GPU mechanics verification probe directly against
/// the production CUDA classes (`GpuElasticCudssSolver`, `CeedElasticOperator`,
/// `HypreElasticDeviceSolver`, `DeviceCsrTriple`, GPU PML/drives/Philox FDT/Defect-Corr).
pub fn run_fem_gpu_mechanics_probe(case: &str) -> Result<String, RunError> {
    #[cfg(feature = "fem-gpu")]
    {
        let c_case = std::ffi::CString::new(case).map_err(|_| RunError {
            message: "FEM GPU mechanics probe case name contains interior NUL byte".to_string(),
        })?;
        let mut buf = vec![0u8; 131072];
        let rc = unsafe {
            fullmag_fem_sys::fullmag_fem_gpu_mechanics_probe_v1(
                c_case.as_ptr(),
                buf.as_mut_ptr() as *mut std::ffi::c_char,
                buf.len() as u64,
            )
        };
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let text = String::from_utf8_lossy(&buf[..end]).into_owned();
        if rc != fullmag_fem_sys::FULLMAG_FEM_OK {
            return Err(RunError {
                message: if text.is_empty() {
                    format!("fullmag_fem_gpu_mechanics_probe_v1 failed (rc={rc})")
                } else {
                    text
                },
            });
        }
        Ok(text)
    }
    #[cfg(not(feature = "fem-gpu"))]
    {
        let _ = case;
        Err(RunError {
            message:
                "fullmag-runner built without fem-gpu feature; FEM GPU mechanics probe unavailable"
                    .to_string(),
        })
    }
}

/// Run a kernel-level native FEM CPU HPC verification probe directly against
/// `CpuMklPardisoSolver`, `partition_multidomain_mesh_parmetis_ncon3`,
/// `MpiMumpsElasticSolver`, and `MpiHypreElasticAmgSolver` (Task 12).
pub fn run_fem_cpu_hpc_probe(case: &str) -> Result<String, RunError> {
    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    {
        let c_case = std::ffi::CString::new(case).map_err(|_| RunError {
            message: "FEM CPU HPC probe case name contains interior NUL byte".to_string(),
        })?;
        let mut buf = vec![0u8; 131072];
        let rc = unsafe {
            fullmag_fem_sys::fullmag_fem_cpu_hpc_probe_v1(
                c_case.as_ptr(),
                buf.as_mut_ptr() as *mut std::ffi::c_char,
                buf.len() as u64,
            )
        };
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let text = String::from_utf8_lossy(&buf[..end]).into_owned();
        if rc != fullmag_fem_sys::FULLMAG_FEM_OK {
            return Err(RunError {
                message: if text.is_empty() {
                    format!("fullmag_fem_cpu_hpc_probe_v1 failed (rc={rc})")
                } else {
                    text
                },
            });
        }
        Ok(text)
    }
    #[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
    {
        let _ = case;
        Err(RunError {
            message:
                "fullmag-runner built without fem-native/fem-gpu feature; FEM CPU HPC probe unavailable"
                    .to_string(),
        })
    }
}

/// Run a kernel-level native FEM coupled magnon-polaron verification probe (Task 13):
/// YIG anticrossing (3D TA doublet 112.6155 MHz + dark TA- vs 1-TA 79.6312 MHz),
/// lossless YIG/GGG HBAR parallel MUMPS Sylvester inertia (np=1 & np=4) & GPU cuDSS,
/// 2.5D cross-section waveguide along canonical z + M_track [J], and Audit #2 §5 floquet_airbox.
pub fn run_fem_magnon_polaron_probe(case: &str) -> Result<String, RunError> {
    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    {
        let c_case = std::ffi::CString::new(case).map_err(|_| RunError {
            message: "FEM magnon-polaron probe case name contains interior NUL byte".to_string(),
        })?;
        let mut buf = vec![0u8; 262144];
        let rc = unsafe {
            fullmag_fem_sys::fullmag_fem_magnon_polaron_probe_v1(
                c_case.as_ptr(),
                buf.as_mut_ptr() as *mut std::ffi::c_char,
                buf.len() as u64,
            )
        };
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let text = String::from_utf8_lossy(&buf[..end]).into_owned();
        if rc != fullmag_fem_sys::FULLMAG_FEM_OK {
            return Err(RunError {
                message: if text.is_empty() {
                    format!("fullmag_fem_magnon_polaron_probe_v1 failed (rc={rc})")
                } else {
                    text
                },
            });
        }
        Ok(text)
    }
    #[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
    {
        let _ = case;
        Err(RunError {
            message:
                "fullmag-runner built without fem-native/fem-gpu feature; FEM magnon-polaron probe unavailable"
                    .to_string(),
        })
    }
}

/// Run a kernel-level native CPU HPC verification probe directly against `fdm_cpu_native_hpc`
/// (AVX-512 / OpenMP / Intel oneMKL PARDISO / OpenMPI).
pub fn run_fdm_cpu_hpc_probe(case: &str) -> Result<String, RunError> {
    crate::fdm::cpu::native_hpc::run_cpu_hpc_probe_json(case)
}

/// Run a kernel-level CUDA GPU mechanics verification probe directly against `fdm_gpu_cuda`.
pub fn run_fdm_gpu_mechanics_probe(case: &str) -> Result<String, RunError> {
    #[cfg(feature = "cuda")]
    {
        let c_case = std::ffi::CString::new(case).map_err(|_| RunError {
            message: "GPU mechanics probe case name contains interior NUL byte".to_string(),
        })?;
        let mut buf = vec![0u8; 65536];
        let rc = unsafe {
            fullmag_fdm_sys::fullmag_fdm_gpu_mechanics_probe_v1(
                c_case.as_ptr(),
                buf.as_mut_ptr() as *mut std::ffi::c_char,
                buf.len() as u64,
            )
        };
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let text = String::from_utf8_lossy(&buf[..end]).into_owned();
        if rc != fullmag_fdm_sys::FULLMAG_FDM_OK {
            return Err(RunError {
                message: if text.is_empty() {
                    format!("fullmag_fdm_gpu_mechanics_probe_v1 failed (rc={rc})")
                } else {
                    text
                },
            });
        }
        Ok(text)
    }
    #[cfg(not(feature = "cuda"))]
    {
        let _ = case;
        Err(RunError {
            message: "fullmag-runner built without cuda feature; GPU mechanics probe unavailable"
                .to_string(),
        })
    }
}

pub(crate) fn require_resolved_runtime_sampling(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<(), RunError> {
    if matches!(
        plan.backend_plan,
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_)
    )
        || matches!(problem.study, fullmag_ir::StudyIR::FieldOnly { .. })
    {
        return Err(field_only_plan_not_executable_as_llg());
    }
    require_supported_fem_topology(problem, plan)?;
    schedules::require_resolved_periodic_outputs(&plan.output_plan.outputs)
        .map_err(|message| RunError { message })?;
    if let Some(table) = problem.study.sampling().table_autosave.as_ref() {
        table_autosave::TableAutosaveConfig::from_ir(table)
            .map_err(|message| RunError { message })?;
    }
    validate_sampling_resolution_provenance(problem, plan)?;
    Ok(())
}

/// The terminal publisher consumes the existing resolved runtime-output owner.
/// Reuse the actual field writer layout and quantity-unit policy for cold decoding.
pub fn terminal_output_field_layout(plan: &fullmag_ir::ExecutionPlanIR) -> serde_json::Value {
    artifacts::field_layout(plan)
}

/// Reuse catalog tensor rank/shape rather than deriving physics from payload width.
pub fn terminal_output_field_component_count(quantity: &str) -> Result<u8, RunError> {
    let base = quantity.split_once('.').map_or(quantity, |(base, _)| base);
    let spec = fullmag_quantities::quantity_spec(base).ok_or_else(|| RunError {
        message: format!("history field {quantity} has no canonical quantity descriptor"),
    })?;
    match spec.shape {
        fullmag_quantities::QuantityShape::VectorField => Ok(3),
        fullmag_quantities::QuantityShape::SpatialScalar => Err(RunError {
            message: format!("history scalar field {quantity} has no existing CPU field-recorder realization; a terminal publication cannot invent a scalar payload layout"),
        }),
        fullmag_quantities::QuantityShape::TensorField => Err(RunError {
            message: format!("history tensor {quantity} requires explicit canonical axes/layout in the existing frame producer; component width alone is insufficient"),
        }),
        _ => Err(RunError { message: format!("quantity {quantity} is not a spatial history field") }),
    }
}

pub fn terminal_output_quantity_unit(quantity: &str) -> Result<&'static str, RunError> {
    artifacts::try_field_unit(quantity)
}

/// Preserve the existing output coalescing predicate without rewriting clocks.
pub fn terminal_output_times_coalesce(left: f64, right: f64) -> bool {
    schedules::same_time(left, right)
}

pub fn terminal_output_scalar_unit(name: &str) -> Result<String, RunError> {
    if let Some(quantity) = fullmag_quantities::quantity_spec(name) { return Ok(quantity.unit.into()); }
    table_autosave::table_column_meta(name).map(|column| column.unit).ok_or_else(|| RunError {
        message: format!("scalar history quantity {name} has no existing unit owner"),
    })
}


/// Bounded cold replay of the existing OutputSchedule transition. This does
/// not introduce a second runtime timer or alter accepted output scheduling.
pub fn terminal_output_advance_existing_cursor(name: &str, every_seconds: f64,
    next_time: f64, last_sampled_time: Option<f64>, sample_time: f64, max_advances: u64)
    -> Result<(f64,Option<f64>),RunError> {
    let invalid = || RunError {message:"committed output cursor exceeds existing-owner replay budget or is not due".into()};
    let due_end=sample_time+schedules::OUTPUT_TIME_TOLERANCE;
    let advances=(due_end-next_time)/every_seconds;
    if !every_seconds.is_finite() || every_seconds<=0.0 || !sample_time.is_finite() || !next_time.is_finite()
        || !due_end.is_finite() || !advances.is_finite() || advances<0.0 || max_advances==0
        || advances>max_advances.saturating_sub(2) as f64 || due_end+every_seconds<=due_end
        || last_sampled_time.is_some_and(|last|!last.is_finite() || sample_time<=last)
        || !schedules::is_due(sample_time,next_time) {return Err(invalid());}
    let mut schedule=schedules::OutputSchedule {name:name.into(),every_seconds,next_time,last_sampled_time};
    schedules::advance_due_schedules(std::slice::from_mut(&mut schedule),sample_time);
    Ok((schedule.next_time,schedule.last_sampled_time))
}

/// Metadata mapping only; execution decisions remain with the existing OutputSchedule.
pub fn terminal_output_schedule_bindings(outputs: &[fullmag_ir::OutputIR])
    -> Result<(Vec<types::TerminalOutputScheduleBinding>, Vec<types::TerminalOutputScheduleBinding>), RunError>
{
    let scalar = schedules::collect_scalar_schedules(outputs)?;
    let field = schedules::collect_field_schedules(outputs)?;
    let mut scalar_bindings = Vec::new();
    let mut field_bindings = Vec::new();
    for (output_index, output) in outputs.iter().enumerate() {
        let (destination, schedule) = match output {
            fullmag_ir::OutputIR::Scalar { .. } | fullmag_ir::OutputIR::ScalarResolvedAuto { .. } => {
                let index = scalar_bindings.len();
                (&mut scalar_bindings, &scalar[index])
            }
            fullmag_ir::OutputIR::Field { .. } | fullmag_ir::OutputIR::FieldResolvedAuto { .. }
                | fullmag_ir::OutputIR::Snapshot { .. } => {
                let index = field_bindings.len();
                (&mut field_bindings, &field[index])
            }
            _ => continue,
        };
        destination.push(types::TerminalOutputScheduleBinding { output_index: output_index as u64,
            schedule_index: destination.len() as u64, name: schedule.name.clone(),
            every_seconds: schedule.every_seconds });
    }
    if scalar_bindings.len() != scalar.len() || field_bindings.len() != field.len() {
        return Err(RunError { message: "terminal metadata differs from existing output schedule mapping".into() });
    }
    Ok((scalar_bindings, field_bindings))
}

pub fn terminal_output_configuration(problem: &ProblemIR, plan: &fullmag_ir::ExecutionPlanIR) -> Vec<fullmag_ir::OutputIR> {
    runtime_outputs_with_table_autosave(problem, plan)
}

pub(crate) fn runtime_outputs_with_table_autosave(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Vec<OutputIR> {
    let mut outputs = plan.output_plan.outputs.clone();
    let Some(sample_period_s) = physical_table_sample_period_s(problem) else {
        return outputs;
    };

    // TableAutosave owns the complete scalar schema, but the solver still
    // needs one executable scalar schedule to observe accepted states. `mx`
    // also requests the global magnetization average before TableStore reads
    // the remaining energy/torque columns from the same StepStats row.
    outputs.push(OutputIR::Scalar {
        name: "mx".to_string(),
        every_seconds: sample_period_s,
    });
    outputs
}

fn physical_table_sample_period_s(problem: &ProblemIR) -> Option<f64> {
    if !matches!(problem.study, fullmag_ir::StudyIR::TimeEvolution { .. }) {
        return None;
    }
    let sampling = problem.study.sampling();
    let table = sampling
        .table_autosave
        .as_ref()
        .or_else(|| sampling.stage_autosave.as_ref()?.table.as_ref())?;
    table.explicit_sample_period_s()
        .or(table.resolved_sample_period_s)
        .filter(|period| period.is_finite() && *period > 0.0)
}

fn validate_sampling_resolution_provenance(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<(), RunError> {
    let table = problem.study.sampling().table_autosave.as_ref();
    let automatic_table_period = table.and_then(|table| {
        table
            .requests_auto_sinc_cutoff()
            .then_some(table.resolved_sample_period_s)
            .flatten()
    });
    let automatic_outputs: Vec<(f64, &fullmag_ir::SamplingPeriodPolicyIR)> = problem
        .study
        .sampling()
        .outputs
        .iter()
        .chain(plan.output_plan.outputs.iter())
        .filter_map(|output| match output {
            OutputIR::FieldResolvedAuto {
                every_seconds,
                requested_policy,
                ..
            }
            | OutputIR::ScalarResolvedAuto {
                every_seconds,
                requested_policy,
                ..
            } => Some((*every_seconds, requested_policy)),
            _ => None,
        })
        .collect();
    let metadata = problem
        .problem_meta
        .runtime_metadata
        .get("sampling_resolution");
    if (automatic_table_period.is_some() || !automatic_outputs.is_empty()) && metadata.is_none() {
        return Err(RunError {
            message: "resolved automatic table or output sampling requires runtime_metadata.sampling_resolution provenance".into(),
        });
    }
    let Some(metadata) = metadata else {
        return Ok(());
    };
    let resolution: fullmag_plan::SamplingResolutionIR = serde_json::from_value(metadata.clone())
        .map_err(|error| RunError {
        message: format!("runtime_metadata.sampling_resolution is malformed: {error}"),
    })?;
    if resolution.schema_version != fullmag_plan::SAMPLING_RESOLUTION_SCHEMA_VERSION {
        return Err(RunError {
            message: format!(
                "sampling_resolution.schema_version must be '{}'",
                fullmag_plan::SAMPLING_RESOLUTION_SCHEMA_VERSION
            ),
        });
    }
    let finite_positive = [
        ("sample_period_s", resolution.sample_period_s),
        ("maximum_cutoff_hz", resolution.maximum_cutoff_hz),
        ("nyquist_guard_factor", resolution.nyquist_guard_factor),
        ("target_nyquist_hz", resolution.target_nyquist_hz),
        ("sampling_frequency_hz", resolution.sampling_frequency_hz),
    ];
    for (field, value) in finite_positive {
        if !value.is_finite() || value <= 0.0 {
            return Err(RunError {
                message: format!("sampling_resolution.{field} must be finite and positive"),
            });
        }
    }
    let fullmag_ir::SamplingPeriodPolicyIR::AutoSincCutoff {
        nyquist_guard_factor: requested_guard_factor,
    } = resolution.requested_policy;
    if requested_guard_factor != fullmag_ir::AUTO_SINC_NYQUIST_GUARD_FACTOR {
        return Err(RunError {
            message:
                "sampling_resolution.requested_policy.nyquist_guard_factor must be exactly 1.3"
                    .into(),
        });
    }
    if resolution.nyquist_guard_factor != fullmag_ir::AUTO_SINC_NYQUIST_GUARD_FACTOR {
        return Err(RunError {
            message: "sampling_resolution.nyquist_guard_factor must be exactly 1.3".into(),
        });
    }
    if resolution.target_nyquist_hz
        != fullmag_ir::AUTO_SINC_NYQUIST_GUARD_FACTOR * resolution.maximum_cutoff_hz
    {
        return Err(RunError {
            message: "sampling_resolution.target_nyquist_hz must equal 1.3 * maximum_cutoff_hz"
                .into(),
        });
    }
    if resolution.sampling_frequency_hz != 2.0 * resolution.target_nyquist_hz {
        return Err(RunError {
            message: "sampling_resolution.sampling_frequency_hz must equal 2 * target_nyquist_hz"
                .into(),
        });
    }
    if resolution.sample_period_s != 1.0 / resolution.sampling_frequency_hz {
        return Err(RunError {
            message: "sampling_resolution.sample_period_s must equal 1 / sampling_frequency_hz"
                .into(),
        });
    }
    if automatic_table_period.is_some_and(|period| period != resolution.sample_period_s) {
        return Err(RunError {
            message: "sampling_resolution.sample_period_s must match table_autosave.resolved_sample_period_s".into(),
        });
    }
    if automatic_outputs
        .iter()
        .any(|(period, _)| *period != resolution.sample_period_s)
    {
        return Err(RunError {
            message: "sampling_resolution.sample_period_s must match every resolved automatic output cadence".into(),
        });
    }
    if automatic_outputs
        .iter()
        .any(|(_, policy)| *policy != &resolution.requested_policy)
    {
        return Err(RunError {
            message: "resolved automatic output requested_policy must match sampling_resolution.requested_policy".into(),
        });
    }
    let active_stage_id = problem
        .problem_meta
        .runtime_metadata
        .get("active_stage_id")
        .and_then(serde_json::Value::as_str)
        .filter(|stage_id| !stage_id.trim().is_empty());
    if active_stage_id != Some(resolution.target_stage_id.as_str()) {
        return Err(RunError {
            message:
                "sampling_resolution.target_stage_id must match runtime_metadata.active_stage_id"
                    .into(),
        });
    }
    let mut expected_source_drive_ids = Vec::new();
    let mut expected_maximum_cutoff_hz: Option<f64> = None;
    for drive in problem.field_drives.iter().filter(|drive| {
        drive.enabled
            && match &drive.activation {
                fullmag_ir::DriveActivationIR::AllTimeEvolution {} => {
                    matches!(problem.study, fullmag_ir::StudyIR::TimeEvolution { .. })
                }
                fullmag_ir::DriveActivationIR::StageIds { stage_ids } => stage_ids
                    .iter()
                    .any(|stage_id| stage_id == &resolution.target_stage_id),
            }
    }) {
        let fullmag_ir::TimeDependenceIR::SincPulse { cutoff_hz, .. } = drive.waveform else {
            continue;
        };
        if !cutoff_hz.is_finite() || cutoff_hz <= 0.0 {
            return Err(RunError {
                message: format!(
                    "active sinc drive '{}' requires a finite positive cutoff_hz",
                    drive.id
                ),
            });
        }
        expected_source_drive_ids.push(drive.id.clone());
        expected_maximum_cutoff_hz = Some(
            expected_maximum_cutoff_hz
                .map(|maximum| maximum.max(cutoff_hz))
                .unwrap_or(cutoff_hz),
        );
    }
    let Some(expected_maximum_cutoff_hz) = expected_maximum_cutoff_hz else {
        return Err(RunError {
            message: "sampling_resolution requires at least one enabled active sinc source drive"
                .into(),
        });
    };
    if resolution.source_drive_ids != expected_source_drive_ids {
        return Err(RunError {
            message: "sampling_resolution.source_drive_ids must exactly match the enabled active sinc drives for target_stage_id".into(),
        });
    }
    if resolution.maximum_cutoff_hz != expected_maximum_cutoff_hz {
        return Err(RunError {
            message: "sampling_resolution.maximum_cutoff_hz must equal the maximum cutoff of its enabled active sinc source drives".into(),
        });
    }
    Ok(())
}

/// Bind a newly executed standalone FEM producer before dispatch. Imported
/// equilibrium records retain their own identity; this only names the execution
/// owned by this entry point. Complete orchestrator bindings are preserved.
fn bind_fem_execution_stage_identity<'a>(
    problem: &'a ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<std::borrow::Cow<'a, ProblemIR>, RunError> {
    let stage_kind = match &plan.backend_plan {
        BackendPlanIR::Fem(fem) if fem.relaxation.is_some() => "relaxation",
        BackendPlanIR::FemEigen(_) => "eigenmodes",
        _ => return Ok(std::borrow::Cow::Borrowed(problem)),
    };
    let keys = ["producer_run_id", "producer_stage_id", "producer_stage_kind"];
    let metadata = &problem.problem_meta.runtime_metadata;
    let declared = keys.iter().filter(|key| metadata.contains_key(**key)).count();
    if declared != 0 {
        if declared != keys.len()
            || fem::eigen_equilibrium_contract::FemRelaxationProducerStageIdentity::from_problem(problem)
                .is_none()
        {
            return Err(RunError {
                message: "fem_producer_stage_identity_incomplete_or_invalid".to_string(),
            });
        }
        return Ok(std::borrow::Cow::Borrowed(problem));
    }
    let mut bound = problem.clone();
    let metadata = &mut bound.problem_meta.runtime_metadata;
    let run_id = format!("run-{}", uuid::Uuid::new_v4());
    metadata.insert("producer_run_id".to_string(), serde_json::json!(run_id));
    metadata.insert("producer_stage_id".to_string(), serde_json::json!("stage-001"));
    metadata.insert("producer_stage_kind".to_string(), serde_json::json!(stage_kind));
    Ok(std::borrow::Cow::Owned(bound))
}

/// Plan and run a problem, writing artifacts to `output_dir`.
///
/// This is the top-level entry point: ProblemIR → plan → execute → artifacts.
pub fn run_problem(
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
) -> Result<RunResult, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    run_planned_problem(problem, &plan, until_seconds, output_dir)
}

#[derive(Debug, Clone)]
struct ValidatedParallelExecution {
    policy: fullmag_ir::ParallelExecutionPolicyIR,
    resolved_mode: &'static str,
    resolved_reason: &'static str,
}

/// Resolve the requested process policy once at every top-level execution
/// boundary.  Adaptive admission is a FEM eigen-k capability; accepting it
/// for FDM, time integration, FEM frequency response, or an unrelated FEM
/// stage would silently execute serial work while claiming the request.
/// FEM relaxation remains legal as a prerequisite stage and resolves to one
/// serial work item.  FEM eigen Single likewise remains serial, while Path
/// is the independent-k process-pool realization.
fn validate_parallel_execution_workflow(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<ValidatedParallelExecution, RunError> {
    let policy = fullmag_ir::ParallelExecutionPolicyIR::from_runtime_metadata(
        &problem.problem_meta.runtime_metadata,
    )
    .map_err(|message| RunError { message })?;
    policy.validate().map_err(|message| RunError { message })?;

    if policy.mode == fullmag_ir::ParallelExecutionModeIR::Adaptive {
        if problem.backend_policy.requested_backend != fullmag_ir::BackendTarget::Fem {
            return Err(RunError {
                message: format!(
                    "parallel_execution adaptive requires requested_backend='fem'; got {:?}; fallback=none",
                    problem.backend_policy.requested_backend
                ),
            });
        }
        let requested_device = crate::solver_runtime::selection::runtime_selection(problem)
            .and_then(|selection| selection.get("device"))
            .and_then(Value::as_str);
        if requested_device != Some("cpu") {
            return Err(RunError {
                message: format!(
                    "parallel_execution adaptive requires runtime_selection.device='cpu' for the FEM CPU lane; got {}; fallback=none",
                    requested_device.unwrap_or("<missing>")
                ),
            });
        }
    }

    let (resolved_mode, resolved_reason) = match policy.mode {
        fullmag_ir::ParallelExecutionModeIR::Serial => ("serial", "requested_serial"),
        fullmag_ir::ParallelExecutionModeIR::Adaptive => match &plan.backend_plan {
            BackendPlanIR::Fem(fem) if fem.relaxation.is_some() => {
                ("serial", "fem_relax_prerequisite")
            }
            BackendPlanIR::FemEigen(fem) => {
                if !fem.bias_field_samples.is_empty() {
                    return Err(RunError {
                        message: "parallel_execution adaptive is unsupported for FEM bias-field continuation; use serial continuation or a k-path without bias_field_samples".into(),
                    });
                }
                match fem.k_sampling.as_ref() {
                    Some(fullmag_ir::KSamplingIR::Path { .. }) => {
                        ("adaptive", "independent_k_path")
                    }
                    Some(fullmag_ir::KSamplingIR::Single { .. }) | None => {
                        ("serial", "single_work_item")
                    }
                }
            }
            BackendPlanIR::Fdm(_)
            | BackendPlanIR::FdmMultilayer(_)
            | BackendPlanIR::FdmEigen(_)
            | BackendPlanIR::FdmFrequencyResponse(_) => {
                return Err(RunError {
                    message: "parallel_execution adaptive is unsupported for FDM and time-integration workflows; use serial execution".into(),
                });
            }
            BackendPlanIR::Fem(_) => {
                return Err(RunError {
                    message: "parallel_execution adaptive is unsupported for FEM stages without a Relax prerequisite or Eigen k-path".into(),
                });
            }
            BackendPlanIR::FemFrequencyResponse(_) | BackendPlanIR::FemWaveguideOrbit(_) => {
                return Err(RunError {
                    message: "parallel_execution adaptive is unsupported for this FEM analysis; use serial execution".into(),
                });
            }
            BackendPlanIR::AntennaFieldOnly(_)
            | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
            | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => {
                return Err(RunError {
                    message: "parallel_execution adaptive is unsupported for antenna field-only workflows; use serial execution".into(),
                });
            }
            BackendPlanIR::AntennaExternalLeadInspection(_) => {
                return Err(RunError {
                    message: "parallel_execution adaptive is unsupported for antenna external-lead inspection workflows; use serial execution".into(),
                });
            }
        },
    };

    Ok(ValidatedParallelExecution {
        policy,
        resolved_mode,
        resolved_reason,
    })
}

fn append_parallel_execution_provenance(
    executed: &mut types::ExecutedRun,
    resolution: &ValidatedParallelExecution,
) -> Result<(), RunError> {
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "schema_version": "parallel_execution.runtime.v1",
        "requested_policy": &resolution.policy,
        "resolved_mode": resolution.resolved_mode,
        "resolved_reason": resolution.resolved_reason,
    }))
    .map_err(|error| RunError {
        message: format!("serialize parallel execution provenance: {error}"),
    })?;
    executed.auxiliary_artifacts.push(AuxiliaryArtifact {
        relative_path: "execution/parallel_execution.v1.json".to_string(),
        bytes,
    });
    Ok(())
}

fn append_fdm_multilayer_observation_snapshot(
    plan: &fullmag_ir::ExecutionPlanIR,
    executed: &mut types::ExecutedRun,
) -> Result<(), RunError> {
    if !matches!(plan.backend_plan, BackendPlanIR::FdmMultilayer(_)) {
        return Ok(());
    }
    if executed.result.status != RunStatus::Completed {
        return Ok(());
    }
    let execution_engine = executed.provenance.execution_engine.as_str();
    let lane = match execution_engine {
        "cpu_reference_multilayer" | "fdm_cpu_native_hpc" => FdmMultilayerObservationLane::Cpu,
        "cuda_assisted_multilayer"
        | "cuda_native_multilayer_convolution"
        | "cuda_native_multilayer_single_grid" => FdmMultilayerObservationLane::Gpu,
        other => {
            return Err(RunError {
                message: format!(
                    "FDM multilayer observation snapshot does not support execution engine '{other}'"
                ),
            });
        }
    };
    let final_stats = executed.result.steps.last().ok_or_else(|| RunError {
        message: "FDM multilayer observation snapshot requires a terminal solver clock".into(),
    })?;
    let clock = ObservationClock {
        accepted_step: final_stats.step,
        time_seconds: final_stats.time,
        dt_seconds: (final_stats.dt > 0.0).then_some(final_stats.dt),
    };
    let layout = study_magnetization_layout_for_plan(plan)?;
    let snapshot = FdmMultilayerObservationSnapshotV1::from_final_magnetization(
        clock,
        lane,
        execution_engine,
        &layout,
        &executed.result.final_magnetization,
    )
    .map_err(|error| RunError {
        message: format!("materializing FDM multilayer observation snapshot: {error}"),
    })?;
    let bytes = serde_json::to_vec_pretty(&snapshot).map_err(|error| RunError {
        message: format!("serializing FDM multilayer observation snapshot: {error}"),
    })?;
    executed.auxiliary_artifacts.push(AuxiliaryArtifact {
        relative_path: FDM_MULTILAYER_OBSERVATION_SNAPSHOT_FILE.to_string(),
        bytes,
    });
    Ok(())
}

/// Return the runner's canonical layout identity for supported study state
/// inputs. The exact artifact layout is the contract; the worker must never
/// infer compatibility from vector length alone.
pub fn study_magnetization_layout_for_plan(
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<serde_json::Value, RunError> {
    if matches!(
        plan.backend_plan,
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_)
    ) {
        return Err(field_only_plan_not_executable_as_llg());
    }
    if let BackendPlanIR::FemFrequencyResponse(response) = &plan.backend_plan {
        if !matches!(response.fe_order, 1 | 2) || plan.common.resolved_backend != fullmag_ir::BackendTarget::Fem {
            return Err(RunError {
                message: "study magnetization input requires native FEM H1/P1 or H1/P2".into(),
            });
        }
        if response.dg0_material.is_some()
            && (!matches!(response.equilibrium, fullmag_ir::EquilibriumSourceIR::Provided)
                || response.equilibrium_provenance.is_some())
        {
            return Err(RunError {
                message: "Mapped DG0 requires a provided PG-BB handoff without periodic provenance".into(),
            });
        }
        if !response.supports_accepted_equilibrium() {
            return Err(RunError {
                message: "FEM frequency-response P1 requires Provided or RelaxedInitialState. P2 requires Provided with vertex and edge coefficients.".into(),
            });
        }
        if response.fe_order == 2 {
            if response.mechanical_plan.is_some() {
                return Err(RunError { message: "P2 magnetic RF handoff does not support mechanics".into() });
            }
            let mut layout = artifacts::p2_layout_for_basis(&response.mesh, &response.mesh_source, response.hmax, response.is_lagrange_consistent())?;
            artifacts::bind_mapped_equilibrium_layout(&plan.backend_plan, &mut layout)?;
            return Ok(layout);
        }
        let semantics = artifacts::fem_frequency_response_equilibrium_field_semantics(plan)
            .map_err(|message| RunError { message })?
            .ok_or_else(|| RunError {
                message: "FEM frequency-response equilibrium M0 support semantics are unavailable".into(),
            })?;
        let mut layout = serde_json::json!({
            "backend": "fem",
            "mesh_name": response.mesh.mesh_name,
            "mesh_source": response.mesh_source,
            "fe_order": response.fe_order,
            "hmax": response.hmax,
            "topology_fingerprint": response.mesh.topology_fingerprint_v6(),
            "n_nodes": response.mesh.nodes.len(),
            "n_elements": response.mesh.cell_count(),
        });
        layout["field_semantics"] = serde_json::to_value(semantics).map_err(|error| RunError {
            message: format!("serialize canonical FEM frequency-response M0 semantics: {error}"),
        })?;
        artifacts::bind_mapped_equilibrium_layout(&plan.backend_plan, &mut layout)?;
        return Ok(layout);
    }
    let mut layout = artifacts::field_layout(plan);
    let backend = layout
        .get("backend")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if layout.get("layout_error").is_some()
        || !matches!(backend, "fdm" | "fdm_multilayer" | "fem")
        || matches!(&plan.backend_plan, fullmag_ir::BackendPlanIR::Fem(fem) if fem.fe_order != 1 && !fem.is_p2_magnetization())
    {
        return Err(RunError {
            message: format!(
                "study magnetization input is unsupported for runner layout `{backend}`"
            ),
        });
    }
    // The final native M artifact carries this canonical H1/P1 support
    // envelope in its layout. Compare the same layout at the input/live
    // boundary instead of rejecting every real FEM output for an extra key.
    if let Some(semantics) = artifacts::fem_p1_magnetization_field_semantics(plan)
        .map_err(|message| RunError { message })?
    {
        layout["field_semantics"] = serde_json::to_value(semantics).map_err(|error| RunError {
            message: format!("serialize canonical FEM magnetization semantics: {error}"),
        })?;
    }
    Ok(layout)
}

fn bind_live_magnetization_layout(
    plan: &fullmag_ir::ExecutionPlanIR,
    mut downstream: impl FnMut(StepUpdate) -> StepAction + Send,
) -> impl FnMut(StepUpdate) -> StepAction + Send {
    // The FR canonical FEM layout belongs only to its provided equilibrium
    // input. Do not publish it as a live or terminal FR response-field layout.
    let layout = if matches!(plan.backend_plan, BackendPlanIR::FemFrequencyResponse(_)) {
        None
    } else {
        study_magnetization_layout_for_plan(plan).ok()
    };
    let expected_sample_count = layout
        .as_ref()
        .and_then(|layout| study_plan_state_sample_count(plan, layout).ok());
    let expected_fdm_grid = match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => Some(fdm.grid.cells),
        _ => None,
    };
    move |mut update| {
        if let (Some(carrier), Some(layout)) =
            (update.magnetization_carrier.as_mut(), layout.as_ref())
        {
            carrier.layout = layout.clone();
        } else if let Some(expected_grid) = expected_fdm_grid {
            // A synchronous full-field generation is authoritative over an
            // older asynchronous preview/m callback. Use its own complete m
            // so no H field is paired with a delayed magnetization payload.
            if let Some(field) = update.cached_preview_fields.as_ref().and_then(|fields| {
                fields.iter().find(|field| field.quantity == "m"
                    && field.original_grid == expected_grid && field.preview_grid == expected_grid
                    && !field.auto_downscaled && field.applied_layer_stride <= 1
                    && field.source_step == update.stats.step
                    && field.source_time_seconds.map(f64::to_bits) == Some(update.stats.time.to_bits())
                    && expected_sample_count.is_some_and(|count| field.vector_field_values.len() == count.saturating_mul(3)))
            }) {
                update.magnetization = Some(field.vector_field_values.clone());
                update.stats.magnetization_source_step = Some(update.stats.step);
            }
            let source_step = update
                .stats
                .magnetization_source_step
                .unwrap_or(update.stats.step);
            let exact_native_payload = expected_sample_count.is_some_and(|sample_count| {
                update.magnetization.as_ref().is_some_and(|values| {
                    values.len() == sample_count.saturating_mul(3)
                })
            });
            if source_step == update.stats.step
                && update.grid == expected_grid
                && exact_native_payload
            {
                if let Some(layout) = layout.as_ref() {
                    update.magnetization_carrier = Some(types::LiveMagnetizationCarrier {
                        layout: layout.clone(),
                        source_clock: ObservationClock {
                            accepted_step: update.stats.step,
                            time_seconds: update.stats.time,
                            dt_seconds: (update.stats.dt > 0.0).then_some(update.stats.dt),
                        },
                        fem_local_node_map: None,
                    });
                }
            }
        }
        downstream(update)
    }
}

/// Apply an immutable, decoded study magnetization to a copy of the accepted
/// execution plan. Only exact same-space FDM, FDM multilayer, and FEM H1 P1
/// layouts are supported; this performs no interpolation or backend change.
pub fn materialize_study_magnetization_input(
    plan: &fullmag_ir::ExecutionPlanIR,
    source_layout: &serde_json::Value,
    values: &[[f64; 3]],
) -> Result<fullmag_ir::ExecutionPlanIR, RunError> {
    materialize_study_magnetization_input_with_overlay(plan, source_layout, values, None)
}

const FEM_FREQUENCY_RESPONSE_M0_ACTIVE_NORM_THRESHOLD: f64 = 1.0e-12;
const FEM_FREQUENCY_RESPONSE_M0_UNIT_NORM_TOLERANCE: f64 = 1.0e-8;

/// Apply an accepted predecessor and keep the canonical authored samples only
/// at degrees of freedom selected by the qualified overlay scopes.
pub fn materialize_study_magnetization_input_with_overlay(
    plan: &fullmag_ir::ExecutionPlanIR,
    source_layout: &serde_json::Value,
    values: &[[f64; 3]],
    overlay: Option<(&fullmag_ir::ProblemIR, &[fullmag_ir::RegionRefIR])>,
) -> Result<fullmag_ir::ExecutionPlanIR, RunError> {
    if matches!(plan.backend_plan, BackendPlanIR::FemFrequencyResponse(_)) && overlay.is_some() {
        return Err(RunError {
            message: "provided FEM frequency-response equilibrium M0 cannot be altered by a study overlay".into(),
        });
    }
    let expected_layout = study_magnetization_layout_for_plan(plan)?;
    // The static field is part of an RF equilibrium, but a new PG-BB step
    // can start from another field on exactly the same coefficient space.
    let warm_start = matches!(&plan.backend_plan, BackendPlanIR::Fem(fem)
        if fem.mesh.quadratic_geometry.is_some() && fem.relaxation.is_some())
        && expected_layout.get("mapped_uniform_equilibrium").is_some();
    let matches = if warm_start {
        expected_layout.as_object().zip(source_layout.as_object()).is_some_and(|(to, from)| {
            to.len() == from.len() && from.contains_key("mapped_uniform_equilibrium")
                && to.iter().all(|(key, value)| key == "mapped_uniform_equilibrium" || from.get(key) == Some(value))
        })
    } else {
        &expected_layout == source_layout
    };
    if !matches {
        if matches!(&plan.backend_plan, BackendPlanIR::FemFrequencyResponse(_))
            && expected_layout.get("mapped_uniform_equilibrium") != source_layout.get("mapped_uniform_equilibrium")
        {
            return Err(RunError { message: "Mapped RF requires a PG-BB predecessor with matching static field, Ms, exchange and demag settings. Relax again for this model. fallback=none".into() });
        }
        return Err(RunError {
            message: "study magnetization input space does not exactly match the accepted execution plan; cross-space transfer is unsupported".into(),
        });
    }
    if values.is_empty() || values.iter().flatten().any(|value| !value.is_finite()) {
        return Err(RunError {
            message: "study magnetization input must contain finite three-component samples"
                .into(),
        });
    }

    let expected_samples = study_plan_state_sample_count(plan, &expected_layout)?;
    if values.len() != expected_samples {
        return Err(RunError {
            message: format!(
                "study magnetization input has {} samples but the accepted execution plan requires {expected_samples}",
                values.len()
            ),
        });
    }

    let magnetic_p2 = expected_layout.get("p2_magnetization").is_some();
    if magnetic_p2 && overlay.is_some() {
        return Err(RunError { message: "P2 study magnetization overlays require coefficient-aware support".into() });
    }
    let mapped_p1 = matches!(&plan.backend_plan, BackendPlanIR::Fem(fem)
        if fem.fe_order == 1 && fem.mesh.quadratic_geometry.is_some());
    if magnetic_p2 || mapped_p1 || matches!(plan.backend_plan, BackendPlanIR::FemFrequencyResponse(_)) {
        let support = if magnetic_p2 { "p2_magnetization" } else { "field_semantics" };
        let active_mask = expected_layout[support]["active_node_mask"]
            .as_array()
            .ok_or_else(|| RunError {
                message: "FEM frequency-response M0 layout has no canonical magnetic support mask".into(),
            })?;
        if active_mask.len() != expected_samples {
            return Err(RunError {
                message: "FEM frequency-response M0 support mask does not match the canonical sample count".into(),
            });
        }
        for (index, (value, active)) in values.iter().zip(active_mask).enumerate() {
            let active = active.as_bool().ok_or_else(|| RunError {
                message: "FEM frequency-response M0 support mask contains a non-boolean sample".into(),
            })?;
            if active {
                let norm = (value[0] * value[0] + value[1] * value[1] + value[2] * value[2]).sqrt();
                if !norm.is_finite()
                    || norm <= FEM_FREQUENCY_RESPONSE_M0_ACTIVE_NORM_THRESHOLD
                    || (norm - 1.0).abs() > FEM_FREQUENCY_RESPONSE_M0_UNIT_NORM_TOLERANCE
                {
                    return Err(RunError {
                        message: format!(
                            "FEM frequency-response equilibrium M0 at magnetic node {index} must be unit length within 1e-8 and exceed the native 1e-12 support threshold (norm={norm:.17e})"
                        ),
                    });
                }
            } else if value.iter().any(|component| *component != 0.0) {
                return Err(RunError {
                    message: format!(
                        "FEM frequency-response equilibrium M0 has a nonzero value at non-magnetic node {index}"
                    ),
                });
            }
        }
    }

    let authored_mask = overlay.map(|(problem, scopes)| {
        fullmag_plan::study_magnetization_overlay_mask(problem, plan, scopes)
            .map_err(|error| RunError { message: error.to_string() })
    }).transpose()?;
    if authored_mask.as_ref().is_some_and(|mask| mask.len() != expected_samples) {
        return Err(RunError {
            message: "study magnetization overlay does not match the native sample layout".into(),
        });
    }

    let copy_predecessor = |target: &mut [[f64; 3]], offset: usize| {
        let range = offset..offset + target.len();
        let predecessor = &values[range.clone()];
        if let Some(mask) = authored_mask.as_ref() {
            for ((target, value), &authored) in target.iter_mut().zip(predecessor).zip(&mask[range]) {
                if !authored {
                    *target = *value;
                }
            }
        } else {
            target.copy_from_slice(predecessor);
        }
    };
    let mut materialized = plan.clone();
    match &mut materialized.backend_plan {
        fullmag_ir::BackendPlanIR::Fdm(fdm) => copy_predecessor(&mut fdm.initial_magnetization, 0),
        fullmag_ir::BackendPlanIR::FdmMultilayer(multilayer) => {
            let mut offset = 0usize;
            for layer in &mut multilayer.layers {
                copy_predecessor(&mut layer.initial_magnetization, offset);
                offset += layer.initial_magnetization.len();
            }
        }
        fullmag_ir::BackendPlanIR::Fem(fem) if magnetic_p2 => {
            fem.initial_magnetization = values.to_vec();
        }
        fullmag_ir::BackendPlanIR::FemFrequencyResponse(response) if magnetic_p2 => {
            response.equilibrium_magnetization = values.to_vec();
        }
        fullmag_ir::BackendPlanIR::Fem(fem) => copy_predecessor(&mut fem.initial_magnetization, 0),
        fullmag_ir::BackendPlanIR::FemFrequencyResponse(response) => {
            copy_predecessor(&mut response.equilibrium_magnetization, 0);
            response.equilibrium = fullmag_ir::EquilibriumSourceIR::Provided;
        }
        _ => unreachable!("accepted layout was validated above"),
    }
    if let BackendPlanIR::FemFrequencyResponse(response) = &mut materialized.backend_plan {
        if response.dg0_material.is_some() {
            // The immutable predecessor layout was checked above, including the
            // producer, geometry, material, field and exact basis numbering.
            let binding = frequency_response::mapped_dg0_handoff_sha256(response)?;
            if let Some(data) = response.dg0_material.as_mut() {
                data.handoff_sha256 = Some(binding);
            }
        } else if response.is_lagrange_consistent() || response.mesh.quadratic_geometry.is_some() {
            response.mapped_uniform_handoff_sha256 =
                Some(frequency_response::mapped_uniform_handoff_sha256(response)?);
        }
    }
    Ok(materialized)
}

fn study_plan_state_sample_count(
    plan: &fullmag_ir::ExecutionPlanIR,
    layout: &serde_json::Value,
) -> Result<usize, RunError> {
    let invalid_layout = || RunError {
        message: "study magnetization layout sample identity differs from the accepted execution plan".into(),
    };
    if let Some(p2) = layout.get("p2_magnetization") {
        let (mesh, current_count) = match &plan.backend_plan {
            BackendPlanIR::Fem(fem) if fem.is_p2_magnetization() =>
                (&fem.mesh, fem.initial_magnetization.len()),
            BackendPlanIR::FemFrequencyResponse(response) if response.fe_order == 2 =>
                (&response.mesh, response.equilibrium_magnetization.len()),
            _ => return Err(invalid_layout()),
        };
        let n = mesh.p2_tet4_dof_count().map_err(|message| RunError { message })?;
        if layout["n_nodes"].as_u64() != Some(n as u64)
            || p2["vertex_count"].as_u64() != Some(mesh.nodes.len() as u64)
            || (current_count != n && current_count != mesh.nodes.len())
        {
            return Err(invalid_layout());
        }
        return Ok(n);
    }
    match (&plan.backend_plan, layout["backend"].as_str()) {
        (fullmag_ir::BackendPlanIR::Fdm(fdm), Some("fdm")) => {
            let sample_count = layout["total_cell_count"]
                .as_u64()
                .and_then(|count| usize::try_from(count).ok())
                .ok_or_else(invalid_layout)?;
            if sample_count != fdm.initial_magnetization.len() {
                return Err(invalid_layout());
            }
            Ok(sample_count)
        }
        (fullmag_ir::BackendPlanIR::FdmMultilayer(multilayer), Some("fdm_multilayer")) => {
            let layout_layers = layout["layers"].as_array().ok_or_else(invalid_layout)?;
            if layout_layers.len() != multilayer.layers.len() {
                return Err(invalid_layout());
            }
            let mut expected_offset = 0usize;
            for (layer, descriptor) in multilayer.layers.iter().zip(layout_layers) {
                let offset = descriptor["value_offset"]
                    .as_u64()
                    .and_then(|offset| usize::try_from(offset).ok())
                    .ok_or_else(invalid_layout)?;
                let count = descriptor["value_count"]
                    .as_u64()
                    .and_then(|count| usize::try_from(count).ok())
                    .ok_or_else(invalid_layout)?;
                if offset != expected_offset || count != layer.initial_magnetization.len() {
                    return Err(invalid_layout());
                }
                expected_offset = expected_offset
                    .checked_add(count)
                    .ok_or_else(invalid_layout)?;
            }
            Ok(expected_offset)
        }
        (fullmag_ir::BackendPlanIR::Fem(fem), Some("fem")) if fem.fe_order == 1 => {
            let sample_count = layout["n_nodes"]
                .as_u64()
                .and_then(|count| usize::try_from(count).ok())
                .ok_or_else(invalid_layout)?;
            if sample_count != fem.mesh.nodes.len()
                || sample_count != fem.initial_magnetization.len()
            {
                return Err(invalid_layout());
            }
            Ok(sample_count)
        }
        (fullmag_ir::BackendPlanIR::FemFrequencyResponse(response), Some("fem"))
            if response.fe_order == 1 =>
        {
            let sample_count = layout["n_nodes"]
                .as_u64()
                .and_then(|count| usize::try_from(count).ok())
                .ok_or_else(invalid_layout)?;
            if sample_count != response.mesh.nodes.len()
                || sample_count != response.equilibrium_magnetization.len()
                || layout["topology_fingerprint"]
                    != response.mesh.topology_fingerprint_v6()
                || layout["n_elements"].as_u64()
                    != Some(response.mesh.cell_count() as u64)
            {
                return Err(invalid_layout());
            }
            Ok(sample_count)
        }
        _ => Err(invalid_layout()),
    }
}

fn require_frequency_response_artifact_identity(
    plan: &fullmag_ir::ExecutionPlanIR,
    identity: Option<&eigen::FrequencyDomainArtifactIdentity>,
) -> Result<(), RunError> {
    let Some(identity) = identity else {
        return Ok(());
    };
    identity.validate().map_err(|error| RunError {
        message: format!("invalid frequency-domain artifact identity: {error}"),
    })?;
    let BackendPlanIR::FemFrequencyResponse(response) = &plan.backend_plan else {
        return Err(RunError {
            message: "exact FMR artifact identity requires a FEM frequency-response plan".into(),
        });
    };
    frequency_response::validate_frequency_response_artifact_identity(response, Some(identity))
}

/// Run a problem with an already materialized execution plan.
///
/// Interactive frontends use this to preserve the materialize -> wait ->
/// compute contract: once the mesh and initial state have been planned, the
/// compute click should execute that snapshot instead of re-sampling initial
/// textures by planning the same `ProblemIR` again.
pub fn run_planned_problem(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
) -> Result<RunResult, RunError> {
    run_planned_problem_with_artifact_context(problem, plan, until_seconds, output_dir, None, None)
}

/// Execute an FMR plan with exact artifact ownership.
/// Native execution requires the FEM feature; dense execution must be explicit.
/// Identity is runner-owned and does not change the canonical ProblemIR.
pub fn run_planned_problem_with_artifact_identity(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    artifact_identity: &eigen::FrequencyDomainArtifactIdentity,
) -> Result<RunResult, RunError> {
    run_planned_problem_with_artifact_context(
        problem,
        plan,
        until_seconds,
        output_dir,
        Some(artifact_identity),
        None,
    )
}

fn antenna_plan_requires_dedicated_inspection() -> RunError {
    RunError {
        message: "antenna_field_solve requires the dedicated antenna inspection workflow; no magnetic Run, Relax, or preview state exists".into(),
    }
}

fn require_magnetic_execution_plan(plan: &fullmag_ir::ExecutionPlanIR) -> Result<(), RunError> {
    if matches!(
        plan.backend_plan,
        BackendPlanIR::AntennaExternalLeadInspection(_)
    ) {
        return Err(antenna_plan_requires_dedicated_inspection());
    }
    Ok(())
}

fn run_planned_problem_with_artifact_context(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    artifact_identity: Option<&eigen::FrequencyDomainArtifactIdentity>,
    frozen_stage: Option<(&constraints::FrozenStageContextV1, Option<&fullmag_ir::ResolvedFrozenSpinsPlanIR>)>,
) -> Result<RunResult, RunError> {
    if matches!(problem.study, fullmag_ir::StudyIR::FloquetStability { .. }) {
        return Err(RunError { message: "floquet_stability requires a completed orbit from the ordered study".into() });
    }
    if matches!(problem.study, fullmag_ir::StudyIR::DispersiveNep { .. }) {
        return dispersive_nep::run_dispersive_nep(problem, plan, output_dir, None);
    }
    if matches!(problem.study, fullmag_ir::StudyIR::NonlinearDispersion { .. }) {
        return nonlinear_orbit::run_nonlinear_dispersion(problem, plan, output_dir, None);
    }
    let mut performance = run_performance_integration::start(problem, plan, output_dir, "terminal_replay_no_callback");
    let result = (|| {
    if frozen_stage.is_some() && !matches!(plan.backend_plan, BackendPlanIR::Fdm(_)) {
        return Err(RunError { message: "frozen stage context requires an accepted FDM CPU plan".into() });
    }
    if frozen_stage.is_some()
        && matches!(
            problem.study,
            fullmag_ir::StudyIR::Hysteresis { .. }
                | fullmag_ir::StudyIR::IvSweep { .. }
                | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
                | fullmag_ir::StudyIR::RfFrequencySweep { .. }
        )
    {
        return Err(RunError { message: "full-history frozen context is not implemented by the hysteresis/MTJ sweep workflow; legacy calls remain separate".into() });
    }
    require_magnetic_execution_plan(plan)?;
    validate_execution_plan_mechanics_support_for_device(problem, plan)?;
    require_frequency_response_artifact_identity(plan, artifact_identity)?;
    let execution_problem = bind_fem_execution_stage_identity(problem, plan)?;
    let problem = execution_problem.as_ref();
    require_resolved_runtime_sampling(problem, plan)?;
    require_physics_graph_runtime_provenance(problem, plan)?;
    let parallel_execution = validate_parallel_execution_workflow(problem, plan)?;
    if let fullmag_ir::StudyIR::Hysteresis { .. } = &problem.study {
        return hysteresis::run_planned_hysteresis(problem, plan, until_seconds, output_dir, None);
    }
    if matches!(
        problem.study,
        fullmag_ir::StudyIR::IvSweep { .. }
            | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
            | fullmag_ir::StudyIR::RfFrequencySweep { .. }
    ) {
        return mtj_sweeps::run_planned_mtj_sweep(problem, plan, until_seconds, output_dir, None);
    }
    let mut artifact_pipeline = artifact_pipeline::ArtifactPipeline::start_for_problem_and_plan(
        problem,
        plan,
        output_dir.to_path_buf(),
        artifacts::build_field_context(problem, plan),
        artifact_pipeline::DEFAULT_ARTIFACT_PIPELINE_CAPACITY,
    )?;
    let artifact_writer = Some(artifact_pipeline.sender());
    let runtime_outputs = runtime_outputs_with_table_autosave(problem, plan);

    let cpu_threads = configured_control_pool_threads(problem, plan);
    let mut terminal_pipeline_summary = None;
    let mut drain_writer = || {
        terminal_pipeline_summary = Some(artifact_pipeline.finish()?);
        Ok(())
    };
    let executed_result = with_cpu_parallelism(cpu_threads, || match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => Err(crate::field_only_plan_not_executable_as_llg()),
        BackendPlanIR::Fdm(fdm) => {
            let resolution = dispatch::resolve_fdm_engine_for_plan_with_trail(problem, fdm)?;
            let bound_gpu = if resolution.engine == dispatch::FdmEngine::CudaFdm {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fdm", None)?
            } else {
                None
            };
            let mut executed = crate::solvers::fdm::execute::execute_fdm_in_mode_with_terminal_context(
                resolution.engine,
                plan.common.requested_backend,
                &solver_runtime::selection::requested_registry_device_for_fdm(problem),
                plan.common.execution_mode,
                fdm,
                until_seconds,
                &runtime_outputs,
                None,
                artifact_writer.clone(),
                frozen_stage.map(|(frozen, source_frozen_plan)| crate::constraints::FdmTerminalContext {
                    frozen, source_frozen_plan, drain_writer: &mut drain_writer,
                }),
            )?;
            attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
        BackendPlanIR::FdmMultilayer(fdm) => {
            let resolution = dispatch::resolve_fdm_engine_with_trail(problem)?;
            let bound_gpu = if resolution.engine == dispatch::FdmEngine::CudaFdm {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fdm", None)?
            } else {
                None
            };
            let mut executed = dispatch::execute_fdm_multilayer(
                resolution.engine,
                fdm,
                until_seconds,
                &runtime_outputs,
                None,
                artifact_writer.clone(),
            )?;
            attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
        BackendPlanIR::Fem(fem) => {
            let physics_execution_context =
                physics_graph_execution::PhysicsGraphExecutionContext::from_problem_and_plan(
                    problem, plan,
                )?;
            let fem_stage_context =
                types::FemStageExecutionContext::from_backend_plan(&plan.backend_plan)
                    .expect("FEM stage context");
            let resolution = dispatch::resolve_fem_engine_for_plan_with_trail(problem, fem, false)?;
            let bound_gpu = if resolution.engine == dispatch::FemEngine::NativeGpu {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fem", None)?
            } else {
                None
            };
            let crossover_decision = resolution.fem_crossover_decision.clone();
            let mut executed = if fem.relaxation.is_some() {
                fem::relax::execute_fem_relax_with_context_in_mode(
                    fem_engine_kind(resolution.engine),
                    fem,
                    &fem_stage_context,
                    until_seconds,
                    &runtime_outputs,
                    None,
                    artifact_writer.clone(),
                    Some(&physics_execution_context),
                    plan.common.execution_mode,
                )
            } else {
                dispatch::execute_fem_with_context_in_mode(
                    resolution.engine,
                    fem,
                    &fem_stage_context,
                    until_seconds,
                    &runtime_outputs,
                    None,
                    artifact_writer.clone(),
                    Some(&physics_execution_context),
                    plan.common.execution_mode,
                )
            }?;
            attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            attach_fem_crossover_decision_to_executed_run(&mut executed, crossover_decision);
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
        BackendPlanIR::FemEigen(fem) => {
            let execution = dispatch::resolve_planned_fem_eigen_execution(problem, plan, fem)?;
            let producer_identity =
                fem::eigen_equilibrium_contract::FemRelaxationProducerStageIdentity::from_problem(
                    problem,
                );
            dispatch::execute_fem_eigen_with_producer_identity_and_parallel_policy(
                execution,
                fem,
                &plan.output_plan.outputs,
                producer_identity.as_ref(),
                &parallel_execution.policy,
                Some(output_dir),
            )
        }
        BackendPlanIR::AntennaExternalLeadInspection(_) => {
            Err(antenna_plan_requires_dedicated_inspection())
        }
        BackendPlanIR::FdmEigen(eigen) => {
            let engine = dispatch::resolve_fdm_eigen_engine(problem, eigen)?;
            fdm::spectral::execute_fdm_eigen(eigen, engine, &plan.output_plan.outputs)
        }
        BackendPlanIR::FdmFrequencyResponse(response) => {
            let use_gpu =
                dispatch::resolve_fdm_spectral_use_gpu(problem, response.fdm_base.precision)?;
            fdm::spectral::execute_fdm_coupled_frequency_response(
                response, use_gpu, &plan.output_plan.outputs, output_dir,
            )
        }
        BackendPlanIR::FemWaveguideOrbit(_) => Err(RunError {
            message: "FEM waveguide orbit requires its nonlinear_dispersion entry point".into(),
        }),
        BackendPlanIR::FemFrequencyResponse(response) => {
            let stage_context =
                types::FemStageExecutionContext::from_backend_plan(&plan.backend_plan)
                    .expect("FEM stage context");
            let coupled_resolution =
                resolve_fem_coupled_frequency_response_engine(problem, response)?;
            let resolved_use_gpu = Some(match &coupled_resolution {
                Some(resolution) => resolution.engine == dispatch::FemEngine::NativeGpu,
                None => resolve_fem_frequency_response_use_gpu(problem, response)?,
            });
            let bound_gpu = if should_bind_fem_frequency_response_gpu(response, resolved_use_gpu) {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fem", None)?
            } else {
                None
            };
            let mut executed =
                frequency_response::execute_fem_frequency_response_validation_with_artifact_context(
                    response,
                    &plan.output_plan.outputs,
                    &stage_context,
                    artifact_identity,
                    resolved_use_gpu,
                    output_dir,
                    None,
                    None,
                )?;
            if let Some(resolution) = coupled_resolution {
                attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            }
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
    });
    drop(drain_writer);
    let pipeline_summary = match terminal_pipeline_summary {
        Some(summary) => Ok(summary),
        None => artifact_pipeline.finish(),
    };
    let mut executed = match executed_result {
        Ok(executed) => executed,
        Err(error) => {
            if let Err(writer_error) = pipeline_summary {
                return Err(RunError {
                    message: format!(
                        "{}\nartifact pipeline shutdown also failed: {}",
                        error.message, writer_error.message
                    ),
                });
            }
            return Err(error);
        }
    };
    let pipeline_summary = pipeline_summary?;
    attach_plan_integrator_resolution(&mut executed, plan);
    physics_graph_execution::attach_executed_module_ids(problem, &mut executed)?;
    spin_wave_response::append_requested_spin_wave_artifacts(problem, plan, &mut executed, until_seconds)?;
    spin_wave_sampling::append_requested_finite_k_artifacts(problem, plan, output_dir, &mut executed)?;
    append_parallel_execution_provenance(&mut executed, &parallel_execution)?;
    append_fdm_multilayer_observation_snapshot(plan, &mut executed)?;

    if let Err(e) = artifacts::write_artifacts(
        output_dir,
        problem,
        plan,
        &executed,
        Some(&pipeline_summary),
    ) {
        return Err(RunError {
            message: format!("Failed to write artifacts: {}", e),
        });
    }

    Ok(executed.result)
    })();
    if let Ok(run) = &result {
        for stats in &run.steps { performance.observe(stats); }
    }
    run_performance_integration::finish(&mut performance, &result);
    result
}

/// Run a problem while providing the canonical stage id for hysteresis artifacts.
///
/// Existing callers can use `run_planned_problem`; scripted stage orchestrators
/// use this variant so persisted hysteresis snapshot refs can be scoped to the
/// owning stage.
pub fn run_planned_problem_with_hysteresis_stage_id(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    hysteresis_stage_id: Option<&str>,
) -> Result<RunResult, RunError> {
    validate_execution_plan_mechanics_support_for_device(problem, plan)?;
    require_resolved_runtime_sampling(problem, plan)?;
    require_physics_graph_runtime_provenance(problem, plan)?;
    if let fullmag_ir::StudyIR::Hysteresis { .. } = &problem.study {
        validate_parallel_execution_workflow(problem, plan)?;
        return hysteresis::run_planned_hysteresis(
            problem,
            plan,
            until_seconds,
            output_dir,
            hysteresis_stage_id,
        );
    }
    run_planned_problem(problem, plan, until_seconds, output_dir)
}

pub fn fem_observables_for_magnetization(
    plan: &fullmag_ir::FemPlanIR,
    magnetization: &[[f64; 3]],
) -> Result<fullmag_engine::EffectiveFieldObservables, RunError> {
    require_tetrahedral_fem_plan_mesh(&plan.mesh, plan.mesh_build_report.as_ref(), "fem")?;
    fem_baseline::fem_observables_for_magnetization(plan, magnetization)
}

fn insert_parallel_u64_scalars(
    scalars: &mut std::collections::HashMap<String, f64>,
    key: &str,
    value: u64,
) {
    scalars.insert(
        format!("{key}_lo"),
        f64::from((value & u64::from(u32::MAX)) as u32),
    );
    scalars.insert(format!("{key}_hi"), f64::from((value >> 32) as u32));
}

fn fem_eigen_progress_update(
    progress: fem_eigen::FemEigenProgress,
    fem_mesh_generation_id: Option<String>,
) -> StepUpdate {
    let mut progress_scalars = std::collections::HashMap::new();
    // Preserve categorical solver/phase identity in the existing scalar envelope.
    // These flags carry identity only; they are not measured physical fields.
    if !progress.solver_kind.is_empty() {
        progress_scalars.insert(format!("solver_kind:{}", progress.solver_kind), 1.0);
    }
    progress_scalars.insert(format!("phase_kind:{}", progress.phase), 1.0);
    progress_scalars.insert("phase_code".to_string(), f64::from(progress.phase_index));
    progress_scalars.insert("phase_count".to_string(), f64::from(progress.phase_count));
    progress_scalars.insert("percent".to_string(), progress.percent);
    progress_scalars.insert("active_nodes".to_string(), progress.active_nodes as f64);
    progress_scalars.insert("effective_dof".to_string(), progress.effective_dof as f64);
    progress_scalars.insert(
        "requested_modes".to_string(),
        progress.requested_modes as f64,
    );
    progress_scalars.insert(
        "candidate_modes".to_string(),
        progress.candidate_modes as f64,
    );
    progress_scalars.insert("computed_modes".to_string(), progress.computed_modes as f64);
    if let Some(iteration) = progress.iteration {
        progress_scalars.insert("iteration".to_string(), f64::from(iteration));
    }
    if let Some(max_iterations) = progress.max_iterations {
        progress_scalars.insert("max_iterations".to_string(), f64::from(max_iterations));
    }
    if let Some(residual) = progress.residual {
        progress_scalars.insert("residual".to_string(), residual);
    }
    if let Some(linear_solve) = progress.linear_solve.as_ref() {
        progress_scalars.insert(
            "linear_iteration".to_string(),
            linear_solve.linear_iteration as f64,
        );
        if let Some(limit) = linear_solve.max_linear_iterations {
            progress_scalars.insert("max_linear_iterations".to_string(), limit as f64);
        }
        if let Some(residual_norm) = linear_solve
            .linear_residual_norm
            .filter(|value| value.is_finite() && *value >= 0.0)
        {
            progress_scalars.insert("linear_residual_norm".to_string(), residual_norm);
        }
        if matches!(linear_solve.linear_solver_role, "poisson" | "shift_invert") {
            progress_scalars.insert(
                format!("linear_solver_role:{}", linear_solve.linear_solver_role),
                1.0,
            );
        }
        if let Some(ksp_type @ ("cg" | "gmres" | "fgmres" | "preonly")) = linear_solve.linear_ksp_type {
            progress_scalars.insert(format!("linear_ksp_type:{ksp_type}"), 1.0);
        }
        progress_scalars.insert("residual_source:ksp_norm".to_string(), 1.0);
    }
    if let Some(current_subwindow) = progress.current_subwindow {
        progress_scalars.insert(
            "current_subwindow".to_string(),
            f64::from(current_subwindow),
        );
    }
    if let Some(total_subwindows) = progress.total_subwindows {
        progress_scalars.insert("total_subwindows".to_string(), f64::from(total_subwindows));
    }
    if let Some(subwindow_elapsed_seconds) = progress.subwindow_elapsed_seconds {
        progress_scalars.insert(
            "subwindow_elapsed_seconds".to_string(),
            subwindow_elapsed_seconds,
        );
    }
    if let Some(window_elapsed_seconds) = progress.window_elapsed_seconds {
        progress_scalars.insert("window_elapsed_seconds".to_string(), window_elapsed_seconds);
    }
    if let Some(current_sample) = progress.current_sample {
        progress_scalars.insert("current_sample".to_string(), f64::from(current_sample));
    }
    if let Some(total_samples) = progress.total_samples {
        progress_scalars.insert("total_samples".to_string(), f64::from(total_samples));
    }
    if let Some(parallel) = progress.parallel_execution.as_ref() {
        progress_scalars.insert("parallel_telemetry_available".to_string(), 1.0);
        progress_scalars.insert(
            "parallel_active_workers".to_string(),
            f64::from(parallel.active_workers),
        );
        progress_scalars.insert(
            "parallel_admission_desired_workers".to_string(),
            f64::from(parallel.admission_desired_workers),
        );
        progress_scalars.insert(
            "parallel_admission_pending_samples".to_string(),
            f64::from(parallel.admission_pending_samples),
        );
        progress_scalars.insert(
            "parallel_cpu_target_percent".to_string(),
            parallel.cpu_target_percent,
        );
        progress_scalars.insert(
            "parallel_memory_target_percent".to_string(),
            parallel.memory_target_percent,
        );
        insert_parallel_u64_scalars(
            &mut progress_scalars,
            "parallel_memory_reserve_bytes",
            parallel.memory_reserve_bytes,
        );
        insert_parallel_u64_scalars(
            &mut progress_scalars,
            "parallel_sampled_at_unix_ms",
            parallel.sampled_at_unix_ms,
        );
        progress_scalars.insert(
            "parallel_telemetry_terminal".to_string(),
            parallel.terminal as u8 as f64,
        );
        for (key, value) in [
            ("parallel_admission_worker_limit", parallel.admission_worker_limit),
            ("parallel_resolved_workers", parallel.resolved_workers),
        ] {
            if let Some(value) = value {
                progress_scalars.insert(key.to_string(), f64::from(value));
            }
        }
        for (key, value) in [
            ("parallel_cpu_busy_percent", parallel.cpu_busy_percent),
            ("parallel_allocated_cpu_cores", parallel.allocated_cpu_cores),
            ("parallel_cpu_available_cores", parallel.cpu_available_cores),
            ("parallel_worker_peak_cpu_cores", parallel.worker_peak_cpu_cores),
        ] {
            if let Some(value) = value.filter(|value| value.is_finite()) {
                progress_scalars.insert(key.to_string(), value);
            }
        }
        for (key, value) in [
            ("parallel_memory_limit_bytes", parallel.memory_limit_bytes),
            ("parallel_memory_available_bytes", parallel.memory_available_bytes),
            ("parallel_worker_peak_rss_bytes", parallel.worker_peak_rss_bytes),
        ] {
            if let Some(value) = value {
                insert_parallel_u64_scalars(&mut progress_scalars, key, value);
            }
        }
        if !parallel.cpu_target_kind.is_empty() {
            progress_scalars.insert(
                format!("parallel_cpu_target_kind:{}", parallel.cpu_target_kind),
                1.0,
            );
        }
        if !parallel.admission_reason.is_empty() {
            progress_scalars.insert(
                format!("parallel_admission_reason:{}", parallel.admission_reason),
                1.0,
            );
        }
    }
    progress_scalars.insert(
        "window_phase_base".to_string(),
        (progress.window_phase == Some("base")) as u8 as f64,
    );
    progress_scalars.insert(
        "window_phase_refinement".to_string(),
        (progress.window_phase == Some("refinement")) as u8 as f64,
    );
    progress_scalars.insert(
        "phase_materializing_equilibrium".to_string(),
        (progress.phase == "materializing_equilibrium") as u8 as f64,
    );
    progress_scalars.insert(
        "phase_assembling_operator".to_string(),
        (progress.phase == "assembling_operator") as u8 as f64,
    );
    progress_scalars.insert(
        "phase_solving_dense".to_string(),
        (progress.phase == "solving_dense") as u8 as f64,
    );
    progress_scalars.insert(
        "phase_solving_sparse_lobpcg".to_string(),
        (progress.phase == "solving_sparse_lobpcg") as u8 as f64,
    );
    progress_scalars.insert(
        "phase_writing_artifacts".to_string(),
        (progress.phase == "writing_artifacts") as u8 as f64,
    );
    progress_scalars.insert(
        "phase_completed".to_string(),
        (progress.phase == "completed") as u8 as f64,
    );
    progress_scalars.insert(
        "solver_cpu_sparse_lobpcg".to_string(),
        (progress.solver_kind == "cpu_sparse_lobpcg") as u8 as f64,
    );
    progress_scalars.insert(
        "warning_dense_o_n3".to_string(),
        (progress.warning == Some("dense_o_n3_eigensolve_without_iteration_progress")) as u8 as f64,
    );

    StepUpdate {
        coupled_checkpoint: None,
        stats: StepStats {
            step: progress
                .iteration
                .map(u64::from)
                .unwrap_or(u64::from(progress.phase_index)),
            kind: fullmag_quantities::StepDataKind::SolverProgress,
            solver_progress: Some(fullmag_quantities::SolverProgress::FemEigen {
                metrics: progress_scalars,
            }),
            ..StepStats::default()
        },
        grid: [0, 0, 0],
        fem_mesh_generation_id,
        magnetization: None,
        magnetization_carrier: None,
        preview_field: None,
        cached_preview_fields: None,
        hysteresis_field_m_t: None,
        hysteresis_point_index: None,
        hysteresis_settle_step_index: None,
        hysteresis_settle_step_kind: None,
        hysteresis_settle_step_method: None,
        scalar_row_due: false,
        terminal_field_snapshot: false,
        finished: progress.phase == "completed",
    }
}

/// Run a problem with a per-step callback for live streaming.
///
/// The callback receives a `StepUpdate` after each simulation step and returns
/// `StepAction::Continue` to keep running or `StepAction::Stop` to cancel.
/// Heavy live payloads such as magnetization snapshots are included every
/// `field_every_n` steps.
pub fn run_problem_with_callback(
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    mut on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    run_planned_problem_with_callback(
        problem,
        &plan,
        until_seconds,
        output_dir,
        field_every_n,
        &mut on_step,
    )
}

/// Run a problem with an already materialized execution plan and live callback.
pub fn run_planned_problem_with_callback(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    let stage_asset = StageFemMeshAsset::build_from_backend_plan(&plan.backend_plan);
    run_planned_problem_with_callback_and_fem_mesh_identity(
        problem,
        plan,
        stage_asset.as_ref().map(|asset| &asset.identity),
        until_seconds,
        output_dir,
        field_every_n,
        on_step,
    )
}

pub fn run_planned_problem_with_callback_and_fem_mesh_identity(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    run_planned_problem_with_callback_and_fem_mesh_identity_and_relax_handoff(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        field_every_n,
        None,
        on_step,
    )
}

pub fn run_planned_problem_with_callback_and_fem_mesh_identity_and_relax_handoff(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    run_planned_problem_with_callback_artifact_context(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        field_every_n,
        relax_handoff,
        on_step,
        None,
        None,
    )
}

/// Execute a FEM frequency response or modal plan with exact artifact ownership.
/// Exact modal publication requires a certified Relax handoff.
/// Identity is runner-owned and does not change the canonical ProblemIR.
pub fn run_planned_problem_with_callback_and_artifact_identity(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
    artifact_identity: &eigen::FrequencyDomainArtifactIdentity,
) -> Result<RunResult, RunError> {
    run_planned_problem_with_callback_artifact_context(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        field_every_n,
        relax_handoff,
        on_step,
        Some(artifact_identity),
        None,
    )
}

fn run_planned_problem_with_callback_artifact_context(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
    artifact_identity: Option<&eigen::FrequencyDomainArtifactIdentity>,
    frozen_stage: Option<(&constraints::FrozenStageContextV1, Option<&fullmag_ir::ResolvedFrozenSpinsPlanIR>)>,
) -> Result<RunResult, RunError> {
    if matches!(problem.study, fullmag_ir::StudyIR::FloquetStability { .. }) {
        return Err(RunError { message: "floquet_stability requires a completed orbit from the ordered study".into() });
    }
    if matches!(problem.study, fullmag_ir::StudyIR::DispersiveNep { .. }) {
        return dispersive_nep::run_dispersive_nep(problem, plan, output_dir, None);
    }
    if matches!(problem.study, fullmag_ir::StudyIR::NonlinearDispersion { .. }) {
        return nonlinear_orbit::run_nonlinear_dispersion(problem, plan, output_dir, None);
    }
    let mut performance = run_performance_integration::start(problem, plan, output_dir, "live_callback");
    let result = (|| {
    let mut consumer = bind_live_magnetization_layout(plan, on_step);
    let mut on_step = |update: StepUpdate| {
        if !update.terminal_field_snapshot { performance.observe(&update.stats); }
        consumer(update)
    };
    let live_layout = study_magnetization_layout_for_plan(plan).ok();
    if frozen_stage.is_some() && !matches!(plan.backend_plan, BackendPlanIR::Fdm(_)) {
        return Err(RunError { message: "frozen stage context requires an accepted FDM CPU plan".into() });
    }
    if frozen_stage.is_some()
        && matches!(
            problem.study,
            fullmag_ir::StudyIR::Hysteresis { .. }
                | fullmag_ir::StudyIR::IvSweep { .. }
                | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
                | fullmag_ir::StudyIR::RfFrequencySweep { .. }
        )
    {
        return Err(RunError { message: "full-history frozen context is not implemented by the hysteresis/MTJ sweep workflow; legacy calls remain separate".into() });
    }
    require_magnetic_execution_plan(plan)?;
    validate_execution_plan_mechanics_support(plan)?;
    let modal_identity = match (&plan.backend_plan, artifact_identity) {
        (BackendPlanIR::FdmEigen(eigen), Some(identity))
            if matches!(eigen.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) =>
        {
            identity.validate().map_err(|error| RunError { message: error.to_string() })?;
            if relax_handoff.is_some() || fem_mesh_identity.is_some() {
                return Err(RunError { message: "BDMM cannot consume a FEM handoff or mesh".into() });
            }
            Some(identity)
        }
        (BackendPlanIR::FemEigen(_), Some(identity)) => {
            identity.validate().map_err(|error| RunError { message: error.to_string() })?;
            if relax_handoff.is_none() {
                return Err(RunError {
                    message: "exact modal publication requires a certified FEM Relax handoff"
                        .to_string(),
                });
            }
            Some(identity)
        }
        _ => {
            require_frequency_response_artifact_identity(plan, artifact_identity)?;
            None
        }
    };
    let execution_problem = bind_fem_execution_stage_identity(problem, plan)?;
    if let Some(identity) = modal_identity {
        artifacts::validate_modal_publication_owner(execution_problem.as_ref(), identity)
            .map_err(|error| RunError { message: error.to_string() })?;
    }
    let problem = execution_problem.as_ref();
    require_resolved_runtime_sampling(problem, plan)?;
    require_physics_graph_runtime_provenance(problem, plan)?;
    let parallel_execution = validate_parallel_execution_workflow(problem, plan)?;
    if let fullmag_ir::StudyIR::Hysteresis { .. } = &problem.study {
        return hysteresis::run_planned_hysteresis_with_callback(
            problem,
            plan,
            until_seconds,
            output_dir,
            field_every_n,
            None,
            fem_mesh_identity,
            &mut on_step,
        );
    }
    if matches!(
        problem.study,
        fullmag_ir::StudyIR::IvSweep { .. }
            | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
            | fullmag_ir::StudyIR::RfFrequencySweep { .. }
    ) {
        return mtj_sweeps::run_planned_mtj_sweep(
            problem,
            plan,
            until_seconds,
            output_dir,
            Some(&mut on_step),
        );
    }
    let fem_stage_context = fem_mesh_identity
        .cloned()
        .map(types::FemStageExecutionContext::from_mesh_identity)
        .or_else(|| {
            artifact_identity.and_then(|_| {
                types::FemStageExecutionContext::from_backend_plan(&plan.backend_plan)
            })
        });
    let mut artifact_pipeline = artifact_pipeline::ArtifactPipeline::start_for_problem_and_plan(
        problem,
        plan,
        output_dir.to_path_buf(),
        artifacts::build_field_context(problem, plan),
        artifact_pipeline::DEFAULT_ARTIFACT_PIPELINE_CAPACITY,
    )?;
    let activity = artifact_pipeline.activity();
    if let Some(observer) = &activity {
        observer.runner("executing stage");
    }
    let artifact_writer = Some(artifact_pipeline.sender());
    let runtime_outputs = runtime_outputs_with_table_autosave(problem, plan);

    let cpu_threads = configured_control_pool_threads(problem, plan);
    let mut terminal_pipeline_summary = None;
    let mut drain_writer = || {
        terminal_pipeline_summary = Some(artifact_pipeline.finish()?);
        Ok(())
    };
    let executed_result = with_cpu_parallelism(cpu_threads, || match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => Err(crate::field_only_plan_not_executable_as_llg()),
        BackendPlanIR::Fdm(fdm) => {
            let grid = fdm.grid.cells;
            let resolution = dispatch::resolve_fdm_engine_for_plan_with_trail(problem, fdm)?;
            let bound_gpu = if resolution.engine == dispatch::FdmEngine::CudaFdm {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fdm", None)?
            } else {
                None
            };
            let mut executed = crate::solvers::fdm::execute::execute_fdm_in_mode_with_terminal_context(
                resolution.engine,
                plan.common.requested_backend,
                &solver_runtime::selection::requested_registry_device_for_fdm(problem),
                plan.common.execution_mode,
                fdm,
                until_seconds,
                &runtime_outputs,
                Some(types::LiveStepConsumer {
                    grid,
                    field_cadence: LiveFieldCadence::every_n_steps(field_every_n),
                    initial_snapshot: false,
                    display_selection: None,
                    interrupt_requested: None,
                    on_step: &mut on_step,
                }),
                artifact_writer.clone(),
                frozen_stage.map(|(frozen, source_frozen_plan)| crate::constraints::FdmTerminalContext {
                    frozen, source_frozen_plan, drain_writer: &mut drain_writer,
                }),
            )?;
            attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
        BackendPlanIR::FdmMultilayer(fdm) => {
            let resolution = dispatch::resolve_fdm_engine_with_trail(problem)?;
            let bound_gpu = if resolution.engine == dispatch::FdmEngine::CudaFdm {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fdm", None)?
            } else {
                None
            };
            let mut executed = dispatch::execute_fdm_multilayer(
                resolution.engine,
                fdm,
                until_seconds,
                &runtime_outputs,
                Some((
                    &fdm.common_cells,
                    LiveFieldCadence::every_n_steps(field_every_n),
                    live_layout.as_ref(),
                    &mut on_step as &mut dyn FnMut(StepUpdate) -> StepAction,
                )),
                artifact_writer.clone(),
            )?;
            attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
        BackendPlanIR::Fem(fem) => {
            let physics_execution_context =
                physics_graph_execution::PhysicsGraphExecutionContext::from_problem_and_plan(
                    problem, plan,
                )?;
            let resolution = dispatch::resolve_fem_engine_for_plan_with_trail(
                problem,
                fem,
                field_every_n != u64::MAX,
            )?;
            let bound_gpu = if resolution.engine == dispatch::FemEngine::NativeGpu {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fem", None)?
            } else {
                None
            };
            let crossover_decision = resolution.fem_crossover_decision.clone();
            let live = Some(types::LiveStepConsumer {
                grid: [0, 0, 0],
                field_cadence: LiveFieldCadence::every_n_steps(field_every_n),
                initial_snapshot: false,
                display_selection: None,
                interrupt_requested: None,
                on_step: &mut on_step,
            });
            let mut executed = if fem.relaxation.is_some() {
                fem::relax::execute_fem_relax_with_context_in_mode(
                    fem_engine_kind(resolution.engine),
                    fem,
                    fem_stage_context.as_ref().expect("FEM stage context"),
                    until_seconds,
                    &runtime_outputs,
                    live,
                    artifact_writer.clone(),
                    Some(&physics_execution_context),
                    plan.common.execution_mode,
                )
            } else {
                dispatch::execute_fem_with_context_in_mode(
                    resolution.engine,
                    fem,
                    fem_stage_context.as_ref().expect("FEM stage context"),
                    until_seconds,
                    &runtime_outputs,
                    live,
                    artifact_writer.clone(),
                    Some(&physics_execution_context),
                    plan.common.execution_mode,
                )
            }?;
            attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            attach_fem_crossover_decision_to_executed_run(&mut executed, crossover_decision);
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
        BackendPlanIR::FemEigen(fem) => {
            let execution = dispatch::resolve_planned_fem_eigen_execution(problem, plan, fem)?;
            let producer_identity =
                fem::eigen_equilibrium_contract::FemRelaxationProducerStageIdentity::from_problem(
                    problem,
                );
            let mut progress_callback = |progress| {
                on_step(fem_eigen_progress_update(
                    progress,
                    fem_stage_context
                        .as_ref()
                        .and_then(|context| context.generation_id()),
                ))
            };
            match relax_handoff {
                Some(handoff) => dispatch::execute_fem_eigen_with_progress_and_stage_handoff_and_producer_identity_and_parallel_policy(
                    execution,
                    fem,
                    &runtime_outputs,
                    &mut progress_callback,
                    handoff,
                    producer_identity.as_ref(),
                    &parallel_execution.policy,
                    Some(output_dir),
                ),
                None => dispatch::execute_fem_eigen_with_progress_and_producer_identity_and_parallel_policy(
                    execution,
                    fem,
                    &runtime_outputs,
                    &mut progress_callback,
                    producer_identity.as_ref(),
                    &parallel_execution.policy,
                    Some(output_dir),
                ),
            }
        }
        BackendPlanIR::AntennaExternalLeadInspection(_) => {
            Err(antenna_plan_requires_dedicated_inspection())
        }
        BackendPlanIR::FdmEigen(eigen) => {
            let engine = dispatch::resolve_fdm_eigen_engine(problem, eigen)?;
            fdm::spectral::execute_fdm_eigen(eigen, engine, &plan.output_plan.outputs)
        }
        BackendPlanIR::FdmFrequencyResponse(response) => {
            let use_gpu =
                dispatch::resolve_fdm_spectral_use_gpu(problem, response.fdm_base.precision)?;
            fdm::spectral::execute_fdm_coupled_frequency_response(
                response, use_gpu, &plan.output_plan.outputs, output_dir,
            )
        }
        BackendPlanIR::FemWaveguideOrbit(_) => Err(RunError {
            message: "FEM waveguide orbit requires its nonlinear_dispersion entry point".into(),
        }),
        BackendPlanIR::FemFrequencyResponse(response) => {
            let coupled_resolution =
                resolve_fem_coupled_frequency_response_engine(problem, response)?;
            let resolved_use_gpu = Some(match &coupled_resolution {
                Some(resolution) => resolution.engine == dispatch::FemEngine::NativeGpu,
                None => resolve_fem_frequency_response_use_gpu(problem, response)?,
            });
            let bound_gpu = if should_bind_fem_frequency_response_gpu(response, resolved_use_gpu) {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fem", None)?
            } else {
                None
            };
            let mut executed =
                frequency_response::execute_fem_frequency_response_validation_with_artifact_context(
                    response,
                    &plan.output_plan.outputs,
                    fem_stage_context.as_ref().expect("FEM stage context"),
                    artifact_identity,
                    resolved_use_gpu,
                    output_dir,
                    None,
                    Some(&mut on_step as &mut dyn FnMut(StepUpdate) -> StepAction),
                )?;
            if let Some(resolution) = coupled_resolution {
                attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            }
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
    });
    drop(drain_writer);
    let pipeline_summary = match terminal_pipeline_summary {
        Some(summary) => Ok(summary),
        None => artifact_pipeline.finish(),
    };
    let mut executed = match executed_result {
        Ok(executed) => executed,
        Err(error) => {
            if let Err(writer_error) = pipeline_summary {
                return Err(RunError {
                    message: format!(
                        "{}\nartifact pipeline shutdown also failed: {}",
                        error.message, writer_error.message
                    ),
                });
            }
            return Err(error);
        }
    };
    let pipeline_summary = pipeline_summary?;
    if let Some(identity) = modal_identity {
        artifacts::bind_exact_modal_manifest(&mut executed, plan, identity)
            .map_err(|error| RunError { message: error.to_string() })?;
    }
    attach_plan_integrator_resolution(&mut executed, plan);
    physics_graph_execution::attach_executed_module_ids(problem, &mut executed)?;
    spin_wave_response::append_requested_spin_wave_artifacts(problem, plan, &mut executed, until_seconds)?;
    spin_wave_sampling::append_requested_finite_k_artifacts(problem, plan, output_dir, &mut executed)?;
    append_parallel_execution_provenance(&mut executed, &parallel_execution)?;
    append_fdm_multilayer_observation_snapshot(plan, &mut executed)?;

    if let Some(observer) = &activity {
        observer.runner("publishing final artifacts");
    }
    if let Err(e) = artifacts::write_artifacts_with_modal_identity(
        output_dir,
        problem,
        plan,
        &executed,
        Some(&pipeline_summary),
        modal_identity,
    ) {
        return Err(RunError {
            message: format!("Failed to write artifacts: {}", e),
        });
    }

    if let Some(observer) = &activity {
        observer.runner("finalizing stage callback");
    }
    // Emit final update with finished flag
    let final_stats = executed.result.steps.last().cloned().unwrap_or(StepStats {
        step: 0,
        time: 0.0,
        dt: 0.0,
        e_ex: 0.0,
        e_demag: 0.0,
        e_ext: 0.0,
        e_ani: 0.0,
        e_total: 0.0,
        max_dm_dt: 0.0,
        max_h_eff: 0.0,
        max_h_demag: 0.0,
        wall_time_ns: 0,
        ..StepStats::default()
    });
    let final_m = match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => None,
        BackendPlanIR::Fem(_) => None,
        _ => Some(
            executed
                .result
                .final_magnetization
                .iter()
                .flat_map(|v| v.iter().copied())
                .collect(),
        ),
    };
    let final_grid = match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => [0, 0, 0],
        BackendPlanIR::Fdm(fdm) => [fdm.grid.cells[0], fdm.grid.cells[1], fdm.grid.cells[2]],
        BackendPlanIR::FdmMultilayer(fdm) => [
            fdm.common_cells[0],
            fdm.common_cells[1],
            fdm.common_cells[2],
        ],
        BackendPlanIR::Fem(_)
        | BackendPlanIR::FemEigen(_)
        | BackendPlanIR::FdmEigen(_)
        | BackendPlanIR::FdmFrequencyResponse(_)
        | BackendPlanIR::AntennaExternalLeadInspection(_)
        | BackendPlanIR::FemFrequencyResponse(_)
        | BackendPlanIR::FemWaveguideOrbit(_) => [0, 0, 0],
    };
    on_step(StepUpdate {
        coupled_checkpoint: None,
        stats: final_stats,
        grid: final_grid,
        fem_mesh_generation_id: fem_stage_context
            .as_ref()
            .and_then(|context| context.generation_id()),
        magnetization: final_m,
        magnetization_carrier: None,
        preview_field: None,
        cached_preview_fields: None,
        hysteresis_field_m_t: None,
        hysteresis_point_index: None,
        hysteresis_settle_step_index: None,
        hysteresis_settle_step_kind: None,
        hysteresis_settle_step_method: None,
        scalar_row_due: true,
        terminal_field_snapshot: false,
        finished: true,
    });
    Ok(executed.result)
    })();
    run_performance_integration::finish(&mut performance, &result);
    result
}

/// Run a problem with a live callback and scoped hysteresis artifact refs.
pub fn run_planned_problem_with_callback_and_hysteresis_stage_id(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    hysteresis_stage_id: Option<&str>,
    mut on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    require_resolved_runtime_sampling(problem, plan)?;
    require_physics_graph_runtime_provenance(problem, plan)?;
    if let fullmag_ir::StudyIR::Hysteresis { .. } = &problem.study {
        return hysteresis::run_planned_hysteresis_with_callback(
            problem,
            plan,
            until_seconds,
            output_dir,
            field_every_n,
            hysteresis_stage_id,
            None,
            &mut on_step,
        );
    }
    run_planned_problem_with_callback(
        problem,
        plan,
        until_seconds,
        output_dir,
        field_every_n,
        on_step,
    )
}

pub fn run_planned_problem_with_callback_and_hysteresis_stage_id_and_relax_handoff(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    hysteresis_stage_id: Option<&str>,
    relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    mut on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    require_resolved_runtime_sampling(problem, plan)?;
    require_physics_graph_runtime_provenance(problem, plan)?;
    if let fullmag_ir::StudyIR::Hysteresis { .. } = &problem.study {
        if relax_handoff.is_some() {
            return Err(RunError {
                message: "relax_stage_handoff_requires_single_k_target".to_string(),
            });
        }
        return hysteresis::run_planned_hysteresis_with_callback(
            problem,
            plan,
            until_seconds,
            output_dir,
            field_every_n,
            hysteresis_stage_id,
            None,
            &mut on_step,
        );
    }
    if matches!(
        problem.study,
        fullmag_ir::StudyIR::IvSweep { .. }
            | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
            | fullmag_ir::StudyIR::RfFrequencySweep { .. }
    ) {
        if relax_handoff.is_some() {
            return Err(RunError {
                message: "relax_stage_handoff_requires_single_k_target".to_string(),
            });
        }
        return mtj_sweeps::run_planned_mtj_sweep(
            problem,
            plan,
            until_seconds,
            output_dir,
            Some(&mut on_step),
        );
    }
    let stage_asset = StageFemMeshAsset::build_from_backend_plan(&plan.backend_plan);
    run_planned_problem_with_callback_and_fem_mesh_identity_and_relax_handoff(
        problem,
        plan,
        stage_asset.as_ref().map(|asset| &asset.identity),
        until_seconds,
        output_dir,
        field_every_n,
        relax_handoff,
        on_step,
    )
}

/// Run a problem with a live-preview request provider.
///
/// The runner samples only the currently requested quantity instead of
/// streaming every available field.
pub fn run_problem_with_live_preview(
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    mut on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    run_problem_with_live_preview_interruptible(
        problem,
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        None,
        &mut on_step,
    )
}

pub fn run_problem_with_live_preview_interruptible(
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    run_problem_with_live_preview_interruptible_with_initial_snapshot(
        problem,
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        interrupt_requested,
        true,
        on_step,
    )
}

pub fn run_problem_with_live_preview_interruptible_with_initial_snapshot(
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    mut on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    run_planned_problem_with_live_preview_interruptible_with_initial_snapshot(
        problem,
        &plan,
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        interrupt_requested,
        initial_snapshot,
        &mut on_step,
    )
}

/// Run a problem with an already materialized execution plan and live-preview
/// callback.
pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    let stage_asset = StageFemMeshAsset::build_from_backend_plan(&plan.backend_plan);
    run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_fem_mesh_identity(
        problem,
        plan,
        stage_asset.as_ref().map(|asset| &asset.identity),
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        interrupt_requested,
        initial_snapshot,
        on_step,
    )
}

pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_fem_mesh_identity(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_fem_mesh_identity_and_autosave_root(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        output_dir,
        LiveFieldCadence::every_n_steps(field_every_n),
        display_selection,
        interrupt_requested,
        initial_snapshot,
        on_step,
    )
}

pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_fem_mesh_identity_and_autosave_root(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    autosave_root: &Path,
    field_cadence: LiveFieldCadence,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    run_planned_problem_with_live_preview_artifact_context(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        autosave_root,
        field_cadence,
        display_selection,
        interrupt_requested,
        initial_snapshot,
        on_step,
        None,
        None,
        None,
        None,
    )
}

/// Run an accepted attempt using its own durable checkpoint lineage.
// A fresh physical-time texture stream starts with the native t=0 state.
// Static probes and non-time-evolution stages have their own observation rules.
fn initial_texture_snapshot_requested(problem: &ProblemIR) -> Result<bool, RunError> {
    initial_texture_snapshot_for_study(
        problem,
        live_field_cadence::live_texture_due_at(Some(0.0)),
    )
}

fn initial_texture_snapshot_for_study(
    problem: &ProblemIR,
    texture_due_at_start: bool,
) -> Result<bool, RunError> {
    Ok(texture_due_at_start
        && matches!(problem.study, fullmag_ir::StudyIR::TimeEvolution { .. })
        && problem.static_field_probe().map_err(|message| RunError { message })?.is_none())
}

#[allow(clippy::too_many_arguments)]
pub fn run_with_accepted_step_recovery(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    autosave_root: &Path,
    field_cadence: LiveFieldCadence,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    recovery: solver_recovery::StepRecovery,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    // A fresh time-evolution run with a pre-registered texture monitor also
    // publishes its native initial state. Never replay it when resuming.
    let initial_texture_snapshot = !recovery.is_resuming()
        && initial_texture_snapshot_requested(problem)?;
    // A probe always observes the prescribed state, including on a fresh retry.
    let recovery = if problem.static_field_probe().map_err(|message| RunError { message })?.is_some() {
        if recovery.is_resuming() {
            return Err(RunError { message: "static_field_probe cannot resume a solver checkpoint".into() });
        }
        None
    } else {
        Some(recovery)
    };
    run_planned_problem_with_live_preview_artifact_context(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        autosave_root,
        field_cadence,
        display_selection,
        interrupt_requested,
        initial_texture_snapshot,
        on_step,
        None,
        None,
        recovery,
        None,
    )
}

/// Execute an FMR plan with exact artifact ownership.
/// Native execution requires the FEM feature; dense execution must be explicit.
/// Identity is runner-owned and does not change the canonical ProblemIR.
pub fn run_planned_problem_with_live_preview_and_artifact_identity(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    autosave_root: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
    artifact_identity: &eigen::FrequencyDomainArtifactIdentity,
) -> Result<RunResult, RunError> {
    run_planned_problem_with_live_preview_artifact_context(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        autosave_root,
        LiveFieldCadence::every_n_steps(field_every_n),
        display_selection,
        interrupt_requested,
        initial_snapshot,
        on_step,
        Some(artifact_identity),
        None,
        None,
        None,
    )
}

/// Run one accepted stage with its durably admitted complete frozen lineage.
/// The same artifact writer drains before the single terminal primary snapshot.
pub fn run_planned_problem_with_live_preview_and_frozen_stage_context(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    autosave_root: &Path,
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    frozen: &constraints::FrozenStageContextV1,
    source_frozen_plan: Option<&fullmag_ir::ResolvedFrozenSpinsPlanIR>,
) -> Result<RunResult, RunError> {
    run_planned_problem_with_live_preview_and_frozen_stage_context_and_observer(
        problem, plan, until_seconds, output_dir, autosave_root, interrupt_requested,
        frozen, source_frozen_plan, LiveFieldCadence::every_n_steps(u64::MAX), |_| StepAction::Continue,
    )
}

/// Preserve accepted live observations while using the same admitted frozen lineage.
#[allow(clippy::too_many_arguments)]
pub fn run_planned_problem_with_live_preview_and_frozen_stage_context_and_observer(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    autosave_root: &Path,
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    frozen: &constraints::FrozenStageContextV1,
    source_frozen_plan: Option<&fullmag_ir::ResolvedFrozenSpinsPlanIR>,
    field_cadence: LiveFieldCadence,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    let display_selection = DisplaySelectionState::default;
    let initial_snapshot = initial_texture_snapshot_requested(problem)?;
    run_planned_problem_with_live_preview_artifact_context(problem, plan, None, until_seconds,
        output_dir, autosave_root, field_cadence, &display_selection, interrupt_requested,
        initial_snapshot, on_step, None, Some((frozen, source_frozen_plan)), None, None)
}

fn live_step_action_with_interrupt<T>(
    update: T,
    on_step: &mut dyn FnMut(T) -> StepAction,
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
) -> StepAction {
    // Publish the accepted update before checking cancellation so a terminal
    // accepted state is not lost when the stop signal is already set.
    let action = on_step(update);
    if interrupt_requested.is_some_and(|signal| {
        signal.load(std::sync::atomic::Ordering::Acquire)
    }) {
        StepAction::Stop
    } else {
        action
    }
}

fn with_interruptible_fem_live_consumer<R>(
    live: types::LiveStepConsumer<'_>,
    execute: impl for<'consumer> FnOnce(types::LiveStepConsumer<'consumer>) -> R,
) -> R {
    let types::LiveStepConsumer {
        grid, field_cadence, initial_snapshot, display_selection,
        interrupt_requested, on_step,
    } = live;
    // The native step loops consume callback actions at accepted boundaries.
    // Forward the shared Stop flag even when the observer only publishes data.
    let mut interruptible_on_step = |update| {
        live_step_action_with_interrupt(update, on_step, interrupt_requested)
    };
    execute(types::LiveStepConsumer {
        grid,
        field_cadence,
        initial_snapshot,
        display_selection,
        interrupt_requested,
        on_step: &mut interruptible_on_step,
    })
}

/// Validate the state-only route before any stage of a script starts.
/// Workflows that depend on other published artifacts use the standard runner.
pub fn validate_fdm_checkpoint_only(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<(), RunError> {
    let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
        return Err(RunError {
            message: "--checkpoint-only requires a single-grid FDM plan".into(),
        });
    };
    if !matches!(
        &problem.study,
        fullmag_ir::StudyIR::TimeEvolution { .. } | fullmag_ir::StudyIR::Relaxation { .. }
    ) || fdm.frozen_spins.is_some()
        || !fdm.fdm_gpu_charge_transports.is_empty()
        || fdm
            .spin_transport_plans
            .iter()
            .any(|transport| transport.fdm_cpu_double_transient.is_some())
    {
        return Err(RunError {
            message: "--checkpoint-only requires FDM Run or Relax with magnetization-only handoff"
                .into(),
        });
    }
    let sampling = problem.study.sampling();
    if !sampling.outputs.is_empty()
        || sampling.table_autosave.is_some()
        || sampling.stage_autosave.is_some()
        || !plan.output_plan.outputs.is_empty()
    {
        return Err(RunError {
            message: "--checkpoint-only conflicts with requested periodic or auxiliary output"
                .into(),
        });
    }
    Ok(())
}

/// Execute a scripted FDM stage with the normal engine resolution and accepted
/// step control. The caller owns publication of the explicitly saved state.
pub fn run_planned_fdm_checkpoint_only(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    mut on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    validate_fdm_checkpoint_only(problem, plan)?;
    require_resolved_runtime_sampling(problem, plan)?;
    require_physics_graph_runtime_provenance(problem, plan)?;
    validate_parallel_execution_workflow(problem, plan)?;
    let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
        unreachable!("state-only plan was validated")
    };
    let resolution = dispatch::resolve_fdm_engine_for_plan_with_trail(problem, fdm)?;
    let bound_gpu = if resolution.engine == dispatch::FdmEngine::CudaFdm {
        solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fdm", None)?
    } else {
        None
    };
    let cpu_threads = configured_control_pool_threads(problem, plan);
    let mut observe = |update: StepUpdate| {
        live_step_action_with_interrupt(update, &mut on_step, interrupt_requested)
    };
    let mut executed = with_cpu_parallelism(cpu_threads, || {
        crate::solvers::fdm::execute::execute_fdm_in_mode(
            resolution.engine,
            plan.common.requested_backend,
            &solver_runtime::selection::requested_registry_device_for_fdm(problem),
            plan.common.execution_mode,
            fdm,
            until_seconds,
            &[],
            Some(types::LiveStepConsumer {
                grid: fdm.grid.cells,
                field_cadence: LiveFieldCadence::every_n_steps(u64::MAX),
                initial_snapshot: false,
                display_selection: None,
                interrupt_requested,
                on_step: &mut observe,
            }),
            None,
        )
    })?;
    attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
    attach_gpu_selection_provenance_to_executed_run(
        &mut executed,
        bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
    );
    physics_graph_execution::attach_executed_module_ids(problem, &mut executed)?;
    Ok(executed.result)
}

fn run_planned_problem_with_live_preview_artifact_context(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    autosave_root: &Path,
    field_cadence: LiveFieldCadence,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
    artifact_identity: Option<&eigen::FrequencyDomainArtifactIdentity>,
    frozen_stage: Option<(&constraints::FrozenStageContextV1, Option<&fullmag_ir::ResolvedFrozenSpinsPlanIR>)>,
    recovery: Option<solver_recovery::StepRecovery>,
    omitted: Option<&mut OmittedStepCounts>,
) -> Result<RunResult, RunError> {
    if matches!(problem.study, fullmag_ir::StudyIR::FloquetStability { .. }) {
        return Err(RunError { message: "floquet_stability requires a completed orbit from the ordered study".into() });
    }
    if matches!(problem.study, fullmag_ir::StudyIR::DispersiveNep { .. }) {
        return dispersive_nep::run_dispersive_nep(problem, plan, output_dir, interrupt_requested);
    }
    if matches!(problem.study, fullmag_ir::StudyIR::NonlinearDispersion { .. }) {
        return nonlinear_orbit::run_nonlinear_dispersion(problem, plan, output_dir, interrupt_requested);
    }
    let mut performance = run_performance_integration::start(problem, plan, output_dir, "live_callback");
    let result = (|| {
    let mut consumer = bind_live_magnetization_layout(plan, on_step);
    let mut on_step = |update: StepUpdate| {
        if !update.terminal_field_snapshot { performance.observe(&update.stats); }
        consumer(update)
    };
    let field_every_n = field_cadence.every_n();
    let live_layout = study_magnetization_layout_for_plan(plan).ok();
    if frozen_stage.is_some() && !matches!(plan.backend_plan, BackendPlanIR::Fdm(_)) {
        return Err(RunError { message: "frozen stage context requires an accepted FDM CPU plan".into() });
    }
    if frozen_stage.is_some()
        && matches!(
            problem.study,
            fullmag_ir::StudyIR::Hysteresis { .. }
                | fullmag_ir::StudyIR::IvSweep { .. }
                | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
                | fullmag_ir::StudyIR::RfFrequencySweep { .. }
        )
    {
        return Err(RunError { message: "full-history frozen context is not implemented by the hysteresis/MTJ sweep workflow; legacy calls remain separate".into() });
    }
    require_magnetic_execution_plan(plan)?;
    validate_execution_plan_mechanics_support(plan)?;
    require_frequency_response_artifact_identity(plan, artifact_identity)?;
    let execution_problem = bind_fem_execution_stage_identity(problem, plan)?;
    let problem = execution_problem.as_ref();
    require_resolved_runtime_sampling(problem, plan)?;
    if recovery.as_ref().is_some_and(solver_recovery::StepRecovery::is_resuming)
        && (!matches!(plan.backend_plan, BackendPlanIR::Fdm(_) | BackendPlanIR::Fem(_))
            || matches!(problem.study,
                fullmag_ir::StudyIR::Hysteresis { .. }
                | fullmag_ir::StudyIR::IvSweep { .. }
                | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
                | fullmag_ir::StudyIR::RfFrequencySweep { .. }))
    {
        return Err(RunError { message: "This workflow cannot resume a single solver step.".into() });
    }
    let parallel_execution = validate_parallel_execution_workflow(problem, plan)?;
    if let fullmag_ir::StudyIR::Hysteresis { .. } = &problem.study {
        // Keep the caller's wall-clock gate: a settle step must not copy the
        // full field on every minimizer iteration.
        return hysteresis::run_planned_hysteresis_with_live_cadence(
            problem,
            plan,
            fem_mesh_identity,
            until_seconds,
            output_dir,
            &field_cadence,
            display_selection,
            interrupt_requested,
            initial_snapshot,
            None,
            &mut on_step,
        );
    }
    if matches!(
        problem.study,
        fullmag_ir::StudyIR::IvSweep { .. }
            | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
            | fullmag_ir::StudyIR::RfFrequencySweep { .. }
    ) {
        return mtj_sweeps::run_planned_mtj_sweep(
            problem,
            plan,
            until_seconds,
            output_dir,
            Some(&mut on_step),
        );
    }
    let fem_stage_context = fem_mesh_identity
        .cloned()
        .map(types::FemStageExecutionContext::from_mesh_identity)
        .or_else(|| {
            artifact_identity.and_then(|_| {
                types::FemStageExecutionContext::from_backend_plan(&plan.backend_plan)
            })
        });
    let mut artifact_pipeline =
        artifact_pipeline::ArtifactPipeline::start_for_problem_and_plan_with_autosave_root(
            problem,
            plan,
            output_dir.to_path_buf(),
            autosave_root.to_path_buf(),
            artifacts::build_field_context(problem, plan),
            artifact_pipeline::DEFAULT_ARTIFACT_PIPELINE_CAPACITY,
        )?;
    let activity = artifact_pipeline.activity();
    if let Some(observer) = &activity {
        observer.runner("executing stage");
    }
    let sender = artifact_pipeline.sender();
    let runtime_outputs = runtime_outputs_with_table_autosave(problem, plan);
    let artifact_writer = Some(sender.clone());
    let writer_for_lane = |eligible: bool, lane: &str, gpu_uuid: Option<&str>| {
        let mut writer = sender.clone();
        #[cfg(feature = "fem-native")]
        if omitted.is_some() && !sender.requests_vortex_core() && sender.thermal_spectrum_request.is_none() {
            writer.stream_solver_steps = true;
        }
        if let Some(recovery) = &recovery {
            let sampling = problem.study.sampling();
            let worker_outputs=sampling.table_autosave.is_none() && sampling.stage_autosave.is_none()
                && !sender.has_physical_time_stage_autosave_table();
            if eligible && (recovery.script_outputs() || worker_outputs)
                && frozen_stage.is_none() && !sender.requests_vortex_core()
                && !sender.has_accepted_step_autosave_schedules()
            {
                #[cfg(feature="fem-native")]
                if recovery.script_outputs() {
                    script_recovery::check_outputs(problem,&runtime_outputs)?;
                    writer.begin_script(recovery.script_directory())?;
                }
                writer.solver_recovery = Some(recovery.for_lane(
                    lane, gpu_uuid, fem_mesh_identity.map(StageFemMeshIdentity::generation_id),
                )?);
            } else if recovery.is_resuming() || recovery.script_outputs() {
                return Err(RunError {
                    message: "The selected solver cannot restore this checkpoint with the current outputs.".into(),
                });
            }
        }
        Ok::<_, RunError>(Some(writer))
    };

    let cpu_threads = configured_control_pool_threads(problem, plan);
    let live_display_selection = (field_every_n != u64::MAX).then_some(display_selection);
    let mut terminal_fdm_fields = None;
    let mut terminal_pipeline_summary = None;
    let mut drain_writer = || {
        terminal_pipeline_summary = Some(artifact_pipeline.finish()?);
        Ok(())
    };
    let executed_result = with_cpu_parallelism(cpu_threads, || match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => Err(crate::field_only_plan_not_executable_as_llg()),
        BackendPlanIR::Fdm(fdm) => {
            let grid = fdm.grid.cells;
            let resolution = dispatch::resolve_fdm_engine_for_plan_with_trail(problem, fdm)?;
            let bound_gpu = if resolution.engine == dispatch::FdmEngine::CudaFdm {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fdm", None)?
            } else {
                None
            };
            let (eligible, lane) = match resolution.engine {
                dispatch::FdmEngine::CpuReference => (
                    cpu_reference::supports_step_recovery(fdm, &runtime_outputs), "fdm_cpu_reference",
                ),
                #[cfg(feature = "cuda")]
                dispatch::FdmEngine::CudaFdm => (
                    fdm::gpu::cuda::execute::supports_step_recovery(fdm, &runtime_outputs), "fdm_cuda",
                ),
                _ => (false, "unsupported"),
            };
            let artifact_writer = writer_for_lane(
                eligible, lane, bound_gpu.as_ref().and_then(|gpu| gpu.provenance.resolved_gpu_uuid.as_deref()),
            )?;
            let mut capture_terminal_fields = |update: StepUpdate| {
                if let Some(fields) = update.cached_preview_fields.as_ref() {
                    terminal_fdm_fields = Some(fields.clone());
                }
                on_step(update)
            };
            let mut executed = crate::solvers::fdm::execute::execute_fdm_in_mode_with_terminal_context(
                resolution.engine,
                plan.common.requested_backend,
                &solver_runtime::selection::requested_registry_device_for_fdm(problem),
                plan.common.execution_mode,
                fdm,
                until_seconds,
                &runtime_outputs,
                Some(types::LiveStepConsumer {
                    grid,
                    field_cadence: field_cadence.clone(),
                    initial_snapshot,
                    display_selection: live_display_selection,
                    interrupt_requested,
                    on_step: &mut capture_terminal_fields,
                }),
                artifact_writer.clone(),
                frozen_stage.map(|(frozen, source_frozen_plan)| crate::constraints::FdmTerminalContext {
                    frozen, source_frozen_plan, drain_writer: &mut drain_writer,
                }),
            )?;
            attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
        BackendPlanIR::FdmMultilayer(fdm) => {
            let resolution = dispatch::resolve_fdm_engine_with_trail(problem)?;
            let bound_gpu = if resolution.engine == dispatch::FdmEngine::CudaFdm {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fdm", None)?
            } else {
                None
            };
            let mut interruptible_on_step = |update| {
                live_step_action_with_interrupt(
                    update,
                    &mut on_step,
                    interrupt_requested,
                )
            };
            let mut executed = dispatch::execute_fdm_multilayer(
                resolution.engine,
                fdm,
                until_seconds,
                &runtime_outputs,
                Some((
                    &fdm.common_cells,
                    field_cadence.clone(),
                    live_layout.as_ref(),
                    &mut interruptible_on_step as &mut dyn FnMut(StepUpdate) -> StepAction,
                )),
                artifact_writer.clone(),
            )?;
            attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
        BackendPlanIR::Fem(fem) => {
            let physics_execution_context =
                physics_graph_execution::PhysicsGraphExecutionContext::from_problem_and_plan(
                    problem, plan,
                )?;
            let resolution = dispatch::resolve_fem_engine_for_plan_with_trail(
                problem,
                fem,
                field_every_n != u64::MAX,
            )?;
            let bound_gpu = if resolution.engine == dispatch::FemEngine::NativeGpu {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fem", None)?
            } else {
                None
            };
            #[cfg(feature = "fem-native")]
            let eligible = if recovery.as_ref().is_some_and(|r| r.script_outputs()) {
                fem::relax::supports_script_recovery(fem, &runtime_outputs)
            } else {
                fem::relax::supports_step_recovery(fem, &runtime_outputs)
            };
            #[cfg(not(feature = "fem-native"))]
            let eligible = false;
            let artifact_writer = writer_for_lane(
                eligible, dispatch::fem_engine_label(resolution.engine),
                bound_gpu.as_ref().and_then(|gpu| gpu.provenance.resolved_gpu_uuid.as_deref()),
            )?;
            let crossover_decision = resolution.fem_crossover_decision.clone();
            eprintln!(
                "[fullmag-runner] live FEM engine: resolved_engine_id={} fallback={:?}",
                dispatch::fem_engine_label(resolution.engine),
                resolution.fallback.as_ref().map(|f| &f.reason),
            );
            let live = types::LiveStepConsumer {
                grid: [0, 0, 0],
                field_cadence: field_cadence.clone(),
                initial_snapshot,
                display_selection: live_display_selection,
                interrupt_requested,
                on_step: &mut on_step,
            };
            let mut executed = with_interruptible_fem_live_consumer(live, |live| {
                let live = Some(live);
                if fem.relaxation.is_some() {
                    fem::relax::execute_fem_relax_with_context_in_mode(
                        fem_engine_kind(resolution.engine),
                        fem,
                        fem_stage_context.as_ref().expect("FEM stage context"),
                        until_seconds,
                        &runtime_outputs,
                        live,
                        artifact_writer.clone(),
                        Some(&physics_execution_context),
                        plan.common.execution_mode,
                    )
                } else {
                    dispatch::execute_fem_with_context_in_mode(
                        resolution.engine,
                        fem,
                        fem_stage_context.as_ref().expect("FEM stage context"),
                        until_seconds,
                        &runtime_outputs,
                        live,
                        artifact_writer.clone(),
                        Some(&physics_execution_context),
                        plan.common.execution_mode,
                    )
                }
            })?;
            attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            attach_fem_crossover_decision_to_executed_run(&mut executed, crossover_decision);
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
        BackendPlanIR::FemEigen(fem) => {
            let execution = dispatch::resolve_planned_fem_eigen_execution(problem, plan, fem)?;
            let producer_identity =
                fem::eigen_equilibrium_contract::FemRelaxationProducerStageIdentity::from_problem(
                    problem,
                );
            let mut progress_callback = |progress| {
                on_step(fem_eigen_progress_update(
                    progress,
                    fem_stage_context
                        .as_ref()
                        .and_then(|context| context.generation_id()),
                ))
            };
            dispatch::execute_fem_eigen_with_progress_and_producer_identity_and_parallel_policy(
                execution,
                fem,
                &runtime_outputs,
                &mut progress_callback,
                producer_identity.as_ref(),
                &parallel_execution.policy,
                Some(output_dir),
            )
        }
        BackendPlanIR::AntennaExternalLeadInspection(_) => {
            Err(antenna_plan_requires_dedicated_inspection())
        }
        BackendPlanIR::FdmEigen(eigen) => {
            let engine = dispatch::resolve_fdm_eigen_engine(problem, eigen)?;
            fdm::spectral::execute_fdm_eigen(eigen, engine, &plan.output_plan.outputs)
        }
        BackendPlanIR::FdmFrequencyResponse(response) => {
            let use_gpu =
                dispatch::resolve_fdm_spectral_use_gpu(problem, response.fdm_base.precision)?;
            fdm::spectral::execute_fdm_coupled_frequency_response(
                response, use_gpu, &plan.output_plan.outputs, output_dir,
            )
        }
        BackendPlanIR::FemWaveguideOrbit(_) => Err(RunError {
            message: "FEM waveguide orbit requires its nonlinear_dispersion entry point".into(),
        }),
        BackendPlanIR::FemFrequencyResponse(response) => {
            let coupled_resolution =
                resolve_fem_coupled_frequency_response_engine(problem, response)?;
            let resolved_use_gpu = Some(match &coupled_resolution {
                Some(resolution) => resolution.engine == dispatch::FemEngine::NativeGpu,
                None => resolve_fem_frequency_response_use_gpu(problem, response)?,
            });
            let bound_gpu = if should_bind_fem_frequency_response_gpu(response, resolved_use_gpu) {
                solver_runtime::selection::resolve_and_bind_problem_gpu(problem, "fem", None)?
            } else {
                None
            };
            let mut executed =
                frequency_response::execute_fem_frequency_response_validation_with_artifact_context(
                    response,
                    &plan.output_plan.outputs,
                    fem_stage_context.as_ref().expect("FEM stage context"),
                    artifact_identity,
                    resolved_use_gpu,
                    output_dir,
                    interrupt_requested,
                    Some(&mut on_step as &mut dyn FnMut(StepUpdate) -> StepAction),
                )?;
            if let Some(resolution) = coupled_resolution {
                attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            }
            attach_gpu_selection_provenance_to_executed_run(
                &mut executed,
                bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            );
            Ok(executed)
        }
    });
    drop(drain_writer);
    let pipeline_summary = match terminal_pipeline_summary {
        Some(summary) => Ok(summary),
        None => artifact_pipeline.finish(),
    };
    let mut executed = match executed_result {
        Ok(executed) => executed,
        Err(error) => {
            if let Err(writer_error) = pipeline_summary {
                return Err(RunError {
                    message: format!(
                        "{}\nartifact pipeline shutdown also failed: {}",
                        error.message, writer_error.message
                    ),
                });
            }
            return Err(error);
        }
    };
    let mut pipeline_summary = pipeline_summary?;
    if let Some(recovery) = &recovery {
        pipeline_summary.solver_resume = recovery.resume_provenance()?;
    }
    if let (Some(counts), Some(trace)) = (omitted, pipeline_summary.solver_trace.as_ref()) {
        let retained = &executed.result.steps;
        let retained_rhs: u64 = retained.iter().map(|row| u64::from(row.rhs_evals)).sum();
        if trace.step_count < retained.len() || trace.rhs_evals < retained_rhs {
            eprintln!(
                "[fullmag-runner] warning: FEM trace has {} steps and {} RHS evaluations, \
                 retained samples have {} steps and {retained_rhs} RHS evaluations",
                trace.step_count, trace.rhs_evals, retained.len(),
            );
        }
        counts.steps = trace.step_count.saturating_sub(retained.len());
        counts.rhs_evals = trace.rhs_evals.saturating_sub(retained_rhs);
    }
    attach_plan_integrator_resolution(&mut executed, plan);
    physics_graph_execution::attach_executed_module_ids(problem, &mut executed)?;
    spin_wave_response::append_requested_spin_wave_artifacts(problem, plan, &mut executed, until_seconds)?;
    spin_wave_sampling::append_requested_finite_k_artifacts(problem, plan, output_dir, &mut executed)?;
    append_parallel_execution_provenance(&mut executed, &parallel_execution)?;
    append_fdm_multilayer_observation_snapshot(plan, &mut executed)?;

    if let Some(observer) = &activity {
        observer.runner("publishing final artifacts");
    }
    if let Err(e) = artifacts::write_artifacts(
        output_dir,
        problem,
        plan,
        &executed,
        Some(&pipeline_summary),
    ) {
        return Err(RunError {
            message: format!("Failed to write artifacts: {}", e),
        });
    }
    if let Some(observer) = &activity {
        observer.runner("finalizing stage callback");
    }
    let final_stats = executed.result.steps.last().cloned().unwrap_or(StepStats {
        step: 0,
        time: 0.0,
        dt: 0.0,
        e_ex: 0.0,
        e_demag: 0.0,
        e_ext: 0.0,
        e_ani: 0.0,
        e_total: 0.0,
        max_dm_dt: 0.0,
        max_h_eff: 0.0,
        max_h_demag: 0.0,
        wall_time_ns: 0,
        ..StepStats::default()
    });
    let final_grid = match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => [0, 0, 0],
        BackendPlanIR::Fdm(fdm) => [fdm.grid.cells[0], fdm.grid.cells[1], fdm.grid.cells[2]],
        BackendPlanIR::FdmMultilayer(fdm) => [
            fdm.common_cells[0],
            fdm.common_cells[1],
            fdm.common_cells[2],
        ],
        BackendPlanIR::Fem(_)
        | BackendPlanIR::FemEigen(_)
        | BackendPlanIR::FdmEigen(_)
        | BackendPlanIR::FdmFrequencyResponse(_)
        | BackendPlanIR::AntennaExternalLeadInspection(_)
        | BackendPlanIR::FemFrequencyResponse(_)
        | BackendPlanIR::FemWaveguideOrbit(_) => [0, 0, 0],
    };
    let final_m = match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => None,
        BackendPlanIR::Fdm(_) | BackendPlanIR::FdmMultilayer(_) => Some(
            executed
                .result
                .final_magnetization
                .iter()
                .flat_map(|vector| vector.iter().copied())
                .collect(),
        ),
        BackendPlanIR::Fem(_)
        | BackendPlanIR::FemEigen(_)
        | BackendPlanIR::FdmEigen(_)
        | BackendPlanIR::FdmFrequencyResponse(_)
        | BackendPlanIR::AntennaExternalLeadInspection(_)
        | BackendPlanIR::FemFrequencyResponse(_)
        | BackendPlanIR::FemWaveguideOrbit(_) => None,
    };
    let cached_preview_fields = if matches!(plan.backend_plan, BackendPlanIR::Fdm(_))
        && interactive_runtime::should_materialize_terminal_fields(executed.result.status)
    {
        let materialized_at_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        terminal_fdm_fields.map(|mut fields| {
            for field in &mut fields {
                field.source_step = final_stats.step;
                field.source_time_seconds = Some(final_stats.time);
                field.source_revision = final_stats.step;
                field.materialized_at_unix_ms = materialized_at_unix_ms;
            }
            fields
        })
    } else {
        None
    };
    on_step(StepUpdate {
        coupled_checkpoint: None,
        stats: final_stats,
        grid: final_grid,
        fem_mesh_generation_id: fem_stage_context
            .as_ref()
            .and_then(|context| context.generation_id()),
        magnetization: final_m,
        magnetization_carrier: None,
        preview_field: None,
        cached_preview_fields,
        hysteresis_field_m_t: None,
        hysteresis_point_index: None,
        hysteresis_settle_step_index: None,
        hysteresis_settle_step_kind: None,
        hysteresis_settle_step_method: None,
        scalar_row_due: true,
        terminal_field_snapshot: false,
        finished: true,
    });
    Ok(executed.result)
    })();
    run_performance_integration::finish(&mut performance, &result);
    result
}

/// Run a problem with live preview and scoped hysteresis artifact refs.
pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    hysteresis_stage_id: Option<&str>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    let stage_asset = StageFemMeshAsset::build_from_backend_plan(&plan.backend_plan);
    run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id_and_fem_mesh_identity(
        problem,
        plan,
        stage_asset.as_ref().map(|asset| &asset.identity),
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        interrupt_requested,
        initial_snapshot,
        hysteresis_stage_id,
        on_step,
    )
}

pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id_and_fem_mesh_identity(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    hysteresis_stage_id: Option<&str>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id_and_fem_mesh_identity_and_autosave_root(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        output_dir,
        field_every_n,
        display_selection,
        interrupt_requested,
        initial_snapshot,
        hysteresis_stage_id,
        on_step,
    )
}

pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id_and_fem_mesh_identity_and_autosave_root(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    autosave_root: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    hysteresis_stage_id: Option<&str>,
    mut on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    validate_execution_plan_mechanics_support(plan)?;
    require_resolved_runtime_sampling(problem, plan)?;
    if let fullmag_ir::StudyIR::Hysteresis { .. } = &problem.study {
        return hysteresis::run_planned_hysteresis_with_live_preview(
            problem,
            plan,
            fem_mesh_identity,
            until_seconds,
            output_dir,
            field_every_n,
            display_selection,
            interrupt_requested,
            initial_snapshot,
            hysteresis_stage_id,
            &mut on_step,
        );
    }
    run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_fem_mesh_identity_and_autosave_root(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        autosave_root,
        LiveFieldCadence::every_n_steps(field_every_n),
        display_selection,
        interrupt_requested,
        initial_snapshot,
        on_step,
    )
}

/// Totals for accepted steps written to the trace but omitted from the CLI result.
#[derive(Default)]
pub struct OmittedStepCounts {
    pub steps: usize,
    pub rhs_evals: u64,
}

fn can_stream_scripted_steps(problem: &ProblemIR, plan: &fullmag_ir::ExecutionPlanIR) -> bool {
    // The standalone table and spectral analysis consume the full step slice.
    matches!(&plan.backend_plan, BackendPlanIR::Fem(fem)
        if fem.relaxation.is_none()
            && fem.mechanics.is_none()
            && fem.magnetoelastic.is_none()
            && fem.mtj_interfaces.is_none())
        && matches!(problem.study, fullmag_ir::StudyIR::TimeEvolution { .. })
        && problem.study.sampling().table_autosave.is_none()
        && !problem
            .problem_meta
            .runtime_metadata
            .contains_key("spin_wave_response")
}

/// Check the final time stage before a preceding relaxation starts. The
/// resolved native lane checks the actual configuration again at dispatch.
pub fn validate_script_recovery_plan(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<(), RunError> {
    if !can_stream_scripted_steps(problem, plan) {
        return Err(RunError {
            message: "script continuation requires a native FEM time stage with Zarr outputs"
                .into(),
        });
    }
    #[cfg(feature = "fem-native")]
    if let BackendPlanIR::Fem(fem) = &plan.backend_plan {
        let outputs = runtime_outputs_with_table_autosave(problem, plan);
        script_recovery::check_outputs(problem, &outputs)?;
        if fem::relax::supports_script_recovery(fem, &outputs) {
            return Ok(());
        }
        let requested = plan
            .provenance
            .integrator_resolution
            .as_ref()
            .and_then(|r| r.requested_integrator)
            .map(|method| method.as_str())
            .unwrap_or("unspecified");
        let resolved = fem.integrator.map(integrator_choice_name).unwrap_or("none");
        if fem.llb.is_some() {
            return Err(RunError {
                message: format!(
                    "FEM LLB does not support script continuation (requested {requested}, resolved {resolved}). \
                     The LLG checkpoint requires unit magnetization at active nodes."
                ),
            });
        }
        return Err(RunError {
            message: format!(
                "the selected FEM plan cannot resume a script (requested {requested}, resolved {resolved}). \
                 Use heun or rk4 with fix_dt, or adaptive rk23 with dt_max. \
                 Use P1 magnetization (order=1) and double precision. For demagnetization, \
                 use Robin or Dirichlet Poisson without demag_interval_s. \
                 Thermal noise requires fix_dt and a fixed seed. \
                 Spin torque, frozen spins, periodic meshes and antenna currents cannot resume."
            ),
        });
    }
    Err(RunError {
        message: "script continuation requires native FEM support".into(),
    })
}

/// Execute a CLI stage. Native FEM time runs can return only the boundary
/// and timing samples. The callback and the on-disk diagnostics stay complete.
/// Use the full-history entry points if later work needs every step in memory.
pub fn run_scripted_stage_with_live_preview(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    autosave_root: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    hysteresis_stage_id: Option<&str>,
    frozen_stage: Option<(
        &constraints::FrozenStageContextV1,
        Option<&fullmag_ir::ResolvedFrozenSpinsPlanIR>,
    )>,
    recovery: Option<solver_recovery::StepRecovery>,
    omitted: &mut OmittedStepCounts,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    *omitted = OmittedStepCounts::default();
    if frozen_stage.is_none()
        && can_stream_scripted_steps(problem, plan)
        && !artifacts::is_non_zero_mpi_rank()
    {
        return run_planned_problem_with_live_preview_artifact_context(
            problem,
            plan,
            fem_mesh_identity,
            until_seconds,
            output_dir,
            autosave_root,
            LiveFieldCadence::every_n_steps(field_every_n),
            display_selection,
            interrupt_requested,
            initial_snapshot,
            on_step,
            None,
            None,
            recovery,
            Some(omitted),
        );
    }
    if recovery.is_some() {
        return Err(RunError {
            message:
                "script continuation requires a native FEM time stage with standard Zarr outputs"
                    .into(),
        });
    }
    run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id_and_fem_mesh_identity_and_autosave_root_and_frozen_stage_context(
        problem, plan, fem_mesh_identity, until_seconds, output_dir, autosave_root,
        field_every_n, display_selection, interrupt_requested, initial_snapshot,
        hysteresis_stage_id, frozen_stage, on_step,
    )
}

/// Headless full-history stage entry with the existing preview callback owner.
pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id_and_fem_mesh_identity_and_autosave_root_and_frozen_stage_context(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    fem_mesh_identity: Option<&StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    autosave_root: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    hysteresis_stage_id: Option<&str>,
    frozen_stage: Option<(&constraints::FrozenStageContextV1, Option<&fullmag_ir::ResolvedFrozenSpinsPlanIR>)>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    if frozen_stage.is_none() {
        return run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id_and_fem_mesh_identity_and_autosave_root(
            problem, plan, fem_mesh_identity, until_seconds, output_dir, autosave_root,
            field_every_n, display_selection, interrupt_requested, initial_snapshot, hysteresis_stage_id, on_step);
    }
    run_planned_problem_with_live_preview_artifact_context(problem, plan, fem_mesh_identity,
        until_seconds, output_dir, autosave_root, LiveFieldCadence::every_n_steps(field_every_n),
        display_selection, interrupt_requested, initial_snapshot, on_step, None, frozen_stage, None, None)
}

/// Run an FDM problem using a persistent interactive runtime for low-latency
/// live preview and interactive follow-up commands.
pub fn run_problem_with_interactive_fdm_runtime_live_preview(
    runtime: &mut InteractiveFdmPreviewRuntime,
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    mut on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    run_problem_with_interactive_fdm_runtime_live_preview_interruptible(
        runtime,
        problem,
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        None,
        &mut on_step,
    )
}

pub fn run_problem_with_interactive_fdm_runtime_live_preview_interruptible(
    runtime: &mut InteractiveFdmPreviewRuntime,
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    validate_execution_plan_mechanics_support(&plan)?;
    let mut performance = run_performance_integration::start(problem, &plan, output_dir, "live_callback");
    let result = (|| {
    let mut consumer = on_step;
    let mut on_step = |update: StepUpdate| {
        if !update.terminal_field_snapshot { performance.observe(&update.stats); }
        consumer(update)
    };
    require_physics_graph_runtime_provenance(problem, &plan)?;
    let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
        return Err(RunError {
            message:
                "interactive FDM runtime execute path requires a single-layer FDM execution plan"
                    .to_string(),
        });
    };

    let mut artifact_pipeline = artifact_pipeline::ArtifactPipeline::start_for_problem_and_plan(
        problem,
        &plan,
        output_dir.to_path_buf(),
        artifacts::build_field_context(problem, &plan),
        artifact_pipeline::DEFAULT_ARTIFACT_PIPELINE_CAPACITY,
    )?;
    let artifact_writer = Some(artifact_pipeline.sender());
    let runtime_outputs = runtime_outputs_with_table_autosave(problem, &plan);

    let executed_result = runtime.execute_with_live_preview_streaming(
        fdm,
        until_seconds,
        &runtime_outputs,
        fdm.grid.cells,
        field_every_n,
        display_selection,
        interrupt_requested,
        artifact_writer,
        &mut on_step,
    );
    let pipeline_summary = artifact_pipeline.finish();
    let mut executed = match executed_result {
        Ok(executed) => executed,
        Err(error) => {
            if let Err(writer_error) = pipeline_summary {
                return Err(RunError {
                    message: format!(
                        "{}\nartifact pipeline shutdown also failed: {}",
                        error.message, writer_error.message
                    ),
                });
            }
            return Err(error);
        }
    };
    let pipeline_summary = pipeline_summary?;
    attach_plan_integrator_resolution(&mut executed, &plan);
    physics_graph_execution::attach_executed_module_ids(problem, &mut executed)?;

    if let Err(error) = artifacts::write_artifacts(
        output_dir,
        problem,
        &plan,
        &executed,
        Some(&pipeline_summary),
    ) {
        return Err(RunError {
            message: format!("Failed to write artifacts: {}", error),
        });
    }

    interactive::runtime::publish_atomic_terminal_update(
        runtime,
        &plan,
        display_selection().revision,
        &executed,
        &mut on_step,
    )?;

    Ok(executed.result)
    })();
    run_performance_integration::finish(&mut performance, &result);
    result
}

/// Run a FEM problem using a persistent interactive runtime for low-latency
/// live preview and interactive follow-up commands.
pub fn run_problem_with_interactive_fem_runtime_live_preview(
    runtime: &mut InteractiveFemPreviewRuntime,
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    mut on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    run_problem_with_interactive_fem_runtime_live_preview_interruptible(
        runtime,
        problem,
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        None,
        &mut on_step,
    )
}

pub fn run_problem_with_interactive_fem_runtime_live_preview_interruptible(
    runtime: &mut InteractiveFemPreviewRuntime,
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    validate_execution_plan_mechanics_support(&plan)?;
    let mut performance = run_performance_integration::start(problem, &plan, output_dir, "live_callback");
    let result = (|| {
    let mut consumer = on_step;
    let mut on_step = |update: StepUpdate| {
        if !update.terminal_field_snapshot { performance.observe(&update.stats); }
        consumer(update)
    };
    let execution_problem = bind_fem_execution_stage_identity(problem, &plan)?;
    let problem = execution_problem.as_ref();
    require_physics_graph_runtime_provenance(problem, &plan)?;
    let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
        return Err(RunError {
            message: "interactive FEM runtime execute path requires a FEM execution plan"
                .to_string(),
        });
    };
    let fem_mesh_generation_id = runtime.stage_context().generation_id();

    let mut artifact_pipeline = artifact_pipeline::ArtifactPipeline::start_for_problem_and_plan(
        problem,
        &plan,
        output_dir.to_path_buf(),
        artifacts::build_field_context(problem, &plan),
        artifact_pipeline::DEFAULT_ARTIFACT_PIPELINE_CAPACITY,
    )?;
    let artifact_writer = Some(artifact_pipeline.sender());
    let runtime_outputs = runtime_outputs_with_table_autosave(problem, &plan);

    let executed_result = runtime.execute_with_live_preview_streaming(
        fem,
        until_seconds,
        &runtime_outputs,
        field_every_n,
        artifact_writer,
        display_selection,
        interrupt_requested,
        &mut on_step,
    );
    let pipeline_summary = artifact_pipeline.finish();
    let mut executed = match executed_result {
        Ok(executed) => executed,
        Err(error) => {
            if let Err(writer_error) = pipeline_summary {
                return Err(RunError {
                    message: format!(
                        "{}\nartifact pipeline shutdown also failed: {}",
                        error.message, writer_error.message
                    ),
                });
            }
            return Err(error);
        }
    };
    let pipeline_summary = pipeline_summary?;
    attach_plan_integrator_resolution(&mut executed, &plan);
    physics_graph_execution::attach_executed_module_ids(problem, &mut executed)?;

    if let Err(error) = artifacts::write_artifacts(
        output_dir,
        problem,
        &plan,
        &executed,
        Some(&pipeline_summary),
    ) {
        return Err(RunError {
            message: format!("Failed to write artifacts: {}", error),
        });
    }

    let final_stats = executed.result.steps.last().cloned().unwrap_or(StepStats {
        step: 0,
        time: 0.0,
        dt: 0.0,
        e_ex: 0.0,
        e_demag: 0.0,
        e_ext: 0.0,
        e_ani: 0.0,
        e_total: 0.0,
        max_dm_dt: 0.0,
        max_h_eff: 0.0,
        max_h_demag: 0.0,
        wall_time_ns: 0,
        ..StepStats::default()
    });
    on_step(StepUpdate {
        coupled_checkpoint: None,
        stats: final_stats,
        grid: [0, 0, 0],
        fem_mesh_generation_id,
        magnetization: Some(
            executed
                .result
                .final_magnetization
                .iter()
                .flat_map(|vector| vector.iter().copied())
                .collect(),
        ),
        magnetization_carrier: None,
        preview_field: None,
        cached_preview_fields: None,
        hysteresis_field_m_t: None,
        hysteresis_point_index: None,
        hysteresis_settle_step_index: None,
        hysteresis_settle_step_kind: None,
        hysteresis_settle_step_method: None,
        scalar_row_due: true,
        terminal_field_snapshot: false,
        finished: true,
    });

    Ok(executed.result)
    })();
    run_performance_integration::finish(&mut performance, &result);
    result
}

// ---------------------------------------------------------------------------
// Unified InteractiveRuntime API (new)
// ---------------------------------------------------------------------------

/// Create a unified `InteractiveRuntime` for the given problem.
///
/// Automatically selects FDM or FEM backend based on the execution plan.
/// If `continuation_magnetization` is provided, it is uploaded into the backend.
pub fn create_interactive_runtime(
    problem: &ProblemIR,
    continuation_magnetization: Option<&[[f64; 3]]>,
) -> Result<InteractiveRuntime, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    create_planned_interactive_runtime(problem, &plan, continuation_magnetization)
}

/// Create a unified `InteractiveRuntime` from an already materialized plan.
pub fn create_planned_interactive_runtime(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    continuation_magnetization: Option<&[[f64; 3]]>,
) -> Result<InteractiveRuntime, RunError> {
    create_planned_interactive_runtime_with_stage_fem_mesh_asset(
        problem,
        plan,
        None,
        continuation_magnetization,
    )
}

/// Create a unified interactive runtime while reusing the stage-owned FEM mesh asset.
pub fn create_planned_interactive_runtime_with_stage_fem_mesh_asset(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    stage_fem_mesh_asset: Option<&StageFemMeshAsset>,
    continuation_magnetization: Option<&[[f64; 3]]>,
) -> Result<InteractiveRuntime, RunError> {
    create_planned_interactive_runtime_with_stage_fem_mesh_asset_and_preview_cadence(
        problem,
        plan,
        stage_fem_mesh_asset,
        u64::MAX,
        continuation_magnetization,
    )
}

/// Create a persistent runtime with the actual live-preview cadence known by the caller.
pub fn create_planned_interactive_runtime_with_stage_fem_mesh_asset_and_preview_cadence(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    stage_fem_mesh_asset: Option<&StageFemMeshAsset>,
    field_every_n: u64,
    continuation_magnetization: Option<&[[f64; 3]]>,
) -> Result<InteractiveRuntime, RunError> {
    create_planned_interactive_runtime_with_stage_fem_mesh_asset_preview_cadence_and_frozen_spins_lifecycle(
        problem,
        plan,
        stage_fem_mesh_asset,
        field_every_n,
        continuation_magnetization,
        None,
        false,
    )
}

/// Create a persistent runtime while carrying solver-owned Frozen Spins epoch
/// history across a physical CUDA/FEM backend rebuild.
pub fn create_planned_interactive_runtime_with_stage_fem_mesh_asset_preview_cadence_and_frozen_spins_lifecycle(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    stage_fem_mesh_asset: Option<&StageFemMeshAsset>,
    field_every_n: u64,
    continuation_magnetization: Option<&[[f64; 3]]>,
    previous_frozen_spins_activation_set: Option<crate::constraints::FrozenSpinsActivationSet>,
    frozen_spins_explicit_reactivation: bool,
) -> Result<InteractiveRuntime, RunError> {
    validate_execution_plan_mechanics_support(plan)?;
    require_supported_fem_topology(problem, plan)?;
    require_physics_graph_runtime_provenance(problem, plan)?;
    let (backend, requires_continuation_upload): (Box<dyn InteractiveBackend>, bool) =
        match &plan.backend_plan {
            BackendPlanIR::Fdm(fdm) => {
                // Frozen-spin CaptureCurrentAtActivation must observe the actual
                // continuation state. Materialize that state before constructing
                // the engine problem, which performs the initial atomic capture.
                let mut activation_plan = fdm.clone();
                if let Some(magnetization) = continuation_magnetization {
                    activation_plan.initial_magnetization = magnetization.to_vec();
                }
                (
                    Box::new(InteractiveFdmPreviewRuntime::create_from_plan(
                        problem,
                        &activation_plan,
                    )?),
                    false,
                )
            }
            BackendPlanIR::Fem(fem) => {
                // Native FEM captures CaptureCurrentAtActivation while the
                // backend descriptor is constructed. Uploading continuation
                // magnetization afterwards would update m but leave the
                // frozen reference bound to the authored initial state.
                // Materialize continuation into the activation plan first,
                // exactly as the FDM path does above.
                let mut activation_plan = fem.clone();
                if let Some(magnetization) = continuation_magnetization {
                    activation_plan.initial_magnetization = magnetization.to_vec();
                }
                (
                    Box::new(InteractiveFemPreviewRuntime::create_from_plan(
                        problem,
                        &activation_plan,
                        stage_fem_mesh_asset,
                        field_every_n != u64::MAX,
                    )?),
                    false,
                )
            }
            _ => {
                return Err(RunError {
                    message: "interactive runtime requires FDM or FEM execution plan".to_string(),
                });
            }
        };
    let mut runtime = InteractiveRuntime::new_with_frozen_spins_activation_set(
        backend,
        previous_frozen_spins_activation_set,
        frozen_spins_explicit_reactivation,
    )?;
    if requires_continuation_upload {
        if let Some(magnetization) = continuation_magnetization {
            runtime.upload_magnetization(magnetization)?;
        }
    }
    Ok(runtime)
}

/// Run a problem using a unified `InteractiveRuntime` with live preview.
///
/// This replaces the separate `run_problem_with_interactive_fdm_runtime_live_preview`
/// and `run_problem_with_interactive_fem_runtime_live_preview` functions.
pub fn run_problem_with_interactive_runtime_live_preview(
    runtime: &mut InteractiveRuntime,
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    run_problem_with_interactive_runtime_live_preview_interruptible(
        runtime,
        problem,
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        None,
        on_step,
    )
}

pub fn run_problem_with_interactive_runtime_live_preview_interruptible(
    runtime: &mut InteractiveRuntime,
    problem: &ProblemIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    runtime.execute_streaming(
        problem,
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        interrupt_requested,
        on_step,
    )
}

pub fn run_planned_problem_with_interactive_runtime_live_preview_interruptible(
    runtime: &mut InteractiveRuntime,
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    on_step: impl FnMut(StepUpdate) -> StepAction + Send,
) -> Result<RunResult, RunError> {
    validate_execution_plan_mechanics_support(plan)?;
    require_magnetic_execution_plan(plan)?;
    require_resolved_runtime_sampling(problem, plan)?;
    require_physics_graph_runtime_provenance(problem, plan)?;
    runtime.execute_planned_streaming(
        problem,
        plan,
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        interrupt_requested,
        on_step,
    )
}

pub fn snapshot_problem_preview(
    problem: &ProblemIR,
    request: &LivePreviewRequest,
) -> Result<LivePreviewField, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    snapshot_planned_problem_preview(problem, &plan, request)
}

/// Observe an already materialized plan without discarding its field bases.
pub fn snapshot_planned_problem_preview(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    request: &LivePreviewRequest,
) -> Result<LivePreviewField, RunError> {
    require_physics_graph_runtime_provenance(problem, plan)?;
    match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => Err(crate::field_only_plan_not_executable_as_llg()),
        BackendPlanIR::Fdm(fdm) => {
            let engine = dispatch::resolve_fdm_engine_for_plan_with_trail(problem, fdm)?.engine;
            dispatch::snapshot_fdm_preview(engine, fdm, request)
        }
        BackendPlanIR::FdmMultilayer(fdm) => {
            let engine = dispatch::resolve_fdm_engine(problem)?;
            if engine != dispatch::FdmEngine::CpuReference {
                return Err(RunError {
                    message: format!(
                        "FDM multilayer interactive snapshot requires CPU reference; resolved {:?} is not supported",
                        engine
                    ),
                });
            }
            multilayer_reference::snapshot_preview(fdm, request)
        }
        BackendPlanIR::Fem(fem) => {
            let engine = dispatch::resolve_fem_engine(problem)?;
            dispatch::snapshot_fem_preview(engine, fem, request)
        }
        BackendPlanIR::FemEigen(_) => Err(RunError {
            message: "interactive preview snapshot is not supported for FEM eigenmode plans"
                .to_string(),
        }),
        BackendPlanIR::FemWaveguideOrbit(_) => Err(RunError {
            message: "waveguide orbit fields are available from the saved phase samples".into(),
        }),
        BackendPlanIR::FemFrequencyResponse(_) => Err(RunError {
            message:
                "interactive preview snapshot is not supported for FEM frequency-response plans"
                    .to_string(),
        }),
        BackendPlanIR::FdmEigen(_) => Err(RunError {
            message: "interactive preview snapshot is not supported for FDM eigenmode plans"
                .to_string(),
        }),
        BackendPlanIR::FdmFrequencyResponse(_) => Err(RunError {
            message:
                "interactive preview snapshot is not supported for FDM frequency-response plans"
                    .to_string(),
        }),
        BackendPlanIR::AntennaExternalLeadInspection(_) => {
            Err(antenna_plan_requires_dedicated_inspection())
        }
    }
}

pub fn snapshot_problem_vector_fields(
    problem: &ProblemIR,
    quantities: &[&str],
    request: &LivePreviewRequest,
) -> Result<Vec<LivePreviewField>, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    snapshot_planned_problem_vector_fields(problem, &plan, quantities, request)
}

/// Materialize vector observations from the exact prepared consumer plan.
pub fn snapshot_planned_problem_vector_fields(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    quantities: &[&str],
    request: &LivePreviewRequest,
) -> Result<Vec<LivePreviewField>, RunError> {
    require_physics_graph_runtime_provenance(problem, plan)?;
    match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => Err(crate::field_only_plan_not_executable_as_llg()),
        BackendPlanIR::Fdm(fdm) => {
            let engine = dispatch::resolve_fdm_engine_for_plan_with_trail(problem, fdm)?.engine;
            dispatch::snapshot_fdm_vector_fields(engine, fdm, quantities, request)
        }
        BackendPlanIR::FdmMultilayer(fdm) => {
            let engine = dispatch::resolve_fdm_engine(problem)?;
            if engine != dispatch::FdmEngine::CpuReference {
                return Err(RunError {
                    message: format!(
                        "FDM multilayer interactive vector snapshots require CPU reference; resolved {:?} is not supported",
                        engine
                    ),
                });
            }
            multilayer_reference::snapshot_vector_fields(fdm, quantities, request)
        }
        BackendPlanIR::Fem(fem) => {
            let engine = dispatch::resolve_fem_engine(problem)?;
            dispatch::snapshot_fem_vector_fields(engine, fem, quantities, request)
        }
        BackendPlanIR::FemEigen(_) => Err(RunError {
            message: "interactive vector-field snapshots are not supported for FEM eigenmode plans"
                .to_string(),
        }),
        BackendPlanIR::FemWaveguideOrbit(_) => Err(RunError {
            message: "waveguide orbit fields are available from the saved phase samples".into(),
        }),
        BackendPlanIR::FemFrequencyResponse(_) => Err(RunError {
            message:
                "interactive vector-field snapshots are not supported for FEM frequency-response plans"
                    .to_string(),
        }),
        BackendPlanIR::FdmEigen(_) => Err(RunError {
            message: "interactive vector-field snapshots are not supported for FDM eigenmode plans"
                .to_string(),
        }),
        BackendPlanIR::FdmFrequencyResponse(_) => Err(RunError {
            message:
                "interactive vector-field snapshots are not supported for FDM frequency-response plans"
                    .to_string(),
        }),
        BackendPlanIR::AntennaExternalLeadInspection(_) => {
            Err(antenna_plan_requires_dedicated_inspection())
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProblemVectorFieldBatch {
    pub fields: Vec<LivePreviewField>,
    pub auxiliary_artifacts: Vec<AuxiliaryArtifact>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AntennaFieldSolveQuantity {
    pub quantity_id: String,
    pub unit: String,
    pub component_count: u8,
    pub component_order: String,
    pub location: String,
    pub scope: String,
    pub revision: u64,
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AntennaFieldSolveResult {
    pub schema_version: String,
    pub stage_id: String,
    pub port_mode_id: String,
    pub solution_id: String,
    pub field_solution: AntennaFieldSolutionSamples,
    pub quantities: Vec<AntennaFieldSolveQuantity>,
    pub auxiliary_artifacts: Vec<AuxiliaryArtifact>,
    pub transport_provenance: Vec<TransportExecutionProvenance>,
}

/// Execute only the static charge -> RT0 -> Oersted antenna pipeline.
/// No magnetization state, LLG integrator, relaxation loop, or time step is
/// created by this entry point.
#[cfg(feature = "fem-gpu")]
pub fn execute_antenna_field_solve_plan(
    plan: &fullmag_ir::AntennaFieldSolvePlanIR,
) -> Result<AntennaFieldSolveResult, RunError> {
    execute_antenna_field_solve_plan_with_interrupt(plan, None, None)
}

/// Execute the static antenna solve while observing an optional interrupt
/// signal between charge, RT0/Oersted, and artifact-materialization blocks.
/// The native solve itself remains non-preemptive; cancellation is reported
/// before a ready result can be returned to the publisher.
#[cfg(feature = "fem-gpu")]
pub fn execute_antenna_field_solve_plan_interruptible(
    plan: &fullmag_ir::AntennaFieldSolvePlanIR,
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
) -> Result<AntennaFieldSolveResult, RunError> {
    execute_antenna_field_solve_plan_with_interrupt(plan, interrupt_requested, None)
}

#[cfg(feature = "fem-gpu")]
pub fn execute_antenna_field_solve_plan_with_progress_interruptible(
    plan: &fullmag_ir::AntennaFieldSolvePlanIR,
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    progress: &mut dyn FnMut(AntennaFieldStageStatus, Option<String>) -> Result<(), RunError>,
) -> Result<AntennaFieldSolveResult, RunError> {
    execute_antenna_field_solve_plan_with_interrupt(plan, interrupt_requested, Some(progress))
}

#[cfg(feature = "fem-gpu")]
fn execute_antenna_field_solve_plan_with_interrupt(
    plan: &fullmag_ir::AntennaFieldSolvePlanIR,
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    progress: Option<
        &mut dyn FnMut(AntennaFieldStageStatus, Option<String>) -> Result<(), RunError>,
    >,
) -> Result<AntennaFieldSolveResult, RunError> {
    if plan.schema_version != fullmag_ir::ANTENNA_FIELD_SOLVE_PLAN_SCHEMA_VERSION {
        return Err(RunError {
            message: format!(
                "unsupported antenna field-solve plan schema '{}'",
                plan.schema_version
            ),
        });
    }
    if plan.conductor.charge_transport_plans.len() != 1 {
        return Err(RunError {
            message:
                "antenna_field_solve_plan.v1 requires exactly one charge-only CurrentTransport"
                    .into(),
        });
    }
    let request = plan.conductor.charge_transport_plans[0]
        .antenna_field_solution_request
        .as_ref()
        .ok_or_else(|| RunError {
            message: "antenna field-solve plan has no bound field-solution request".into(),
        })?;
    if request.stage_id != plan.stage_id
        || request.port_mode_id != plan.port_mode_id
        || request.solution_id != plan.solution_id
        || request.source_object_id != plan.source_object_id
    {
        return Err(RunError {
            message: "antenna field-solve plan identity disagrees with its bound charge request"
                .into(),
        });
    }

    let bundle = crate::native_fem::execute_native_fem_antenna_field_solve_plan_interruptible(
        plan,
        interrupt_requested,
        progress,
    )?
    .ok_or_else(|| RunError {
        message: "antenna field-solve plan produced no charge/Oersted result".into(),
    })?;
    if interrupt_requested.is_some_and(|signal| {
        signal.load(std::sync::atomic::Ordering::Acquire)
    }) {
        return Err(RunError {
            message: "antenna field solve cancelled before result materialization: interrupt_requested"
                .into(),
        });
    }
    let manifest_path = format!(
        "antenna/field_solutions/{}/manifest.v1.json",
        plan.solution_id
    );
    let manifest = bundle
        .artifacts
        .iter()
        .find(|artifact| artifact.relative_path == manifest_path)
        .ok_or_else(|| RunError {
            message: format!("antenna field-solve result is missing manifest '{manifest_path}'"),
        })?;
    let manifest_value: serde_json::Value =
        serde_json::from_slice(&manifest.bytes).map_err(|error| RunError {
            message: format!("parse antenna field-solve result manifest: {error}"),
        })?;
    let content_digest = manifest_value
        .get("content_digest")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| RunError {
            message: "antenna field-solve result manifest has no content_digest".into(),
        })?;
    let field_solution = load_antenna_field_solution_samples(
        &manifest.bytes,
        &bundle.artifacts,
        &plan.port_mode_id,
        &plan.solution_id,
        &plan.source_object_id,
        content_digest,
    )?;
    let mut quantities = bundle
        .field_snapshots
        .iter()
        .map(|snapshot| AntennaFieldSolveQuantity {
            quantity_id: snapshot.name.clone(),
            unit: fullmag_quantities::quantity_spec(&snapshot.name)
                .map(|spec| spec.unit)
                .unwrap_or("1")
                .into(),
            component_count: snapshot.component_count,
            component_order: snapshot.component_order.clone(),
            location: snapshot.location.clone(),
            scope: snapshot.scope.clone(),
            revision: snapshot.revision,
            values: snapshot.values.clone(),
        })
        .collect::<Vec<_>>();
    let sampling_scope = match &plan.field_sampling.domain {
        fullmag_ir::FieldTargetIR::Global {} => "global".to_string(),
        fullmag_ir::FieldTargetIR::Object { object_id } => format!("object:{object_id}"),
        fullmag_ir::FieldTargetIR::Region {
            object_id,
            region_id,
        } => format!("region:{object_id}:{region_id}"),
    };
    quantities.push(AntennaFieldSolveQuantity {
        quantity_id: "H_ant_basis".into(),
        unit: "A/m/A".into(),
        component_count: 3,
        component_order: "xyz".into(),
        location: plan.field_sampling.location.clone(),
        scope: sampling_scope,
        revision: quantities.len() as u64 + 1,
        values: field_solution
            .magnetic_field_xyz_apm_per_a
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect(),
    });

    Ok(AntennaFieldSolveResult {
        schema_version: "antenna_field_solve_result.v1".into(),
        stage_id: plan.stage_id.clone(),
        port_mode_id: plan.port_mode_id.clone(),
        solution_id: plan.solution_id.clone(),
        field_solution,
        quantities,
        auxiliary_artifacts: bundle.artifacts,
        transport_provenance: bundle.provenance,
    })
}

#[cfg(not(feature = "fem-gpu"))]
pub fn execute_antenna_field_solve_plan(
    _plan: &fullmag_ir::AntennaFieldSolvePlanIR,
) -> Result<AntennaFieldSolveResult, RunError> {
    Err(RunError {
        message: "antenna field precomputation requires a runner built with the managed native FEM feature"
            .into(),
    })
}

#[cfg(not(feature = "fem-gpu"))]
pub fn execute_antenna_field_solve_plan_interruptible(
    _plan: &fullmag_ir::AntennaFieldSolvePlanIR,
    _interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
) -> Result<AntennaFieldSolveResult, RunError> {
    Err(RunError {
        message: "antenna field precomputation requires a runner built with the managed native FEM feature"
            .into(),
    })
}

#[cfg(not(feature = "fem-gpu"))]
pub fn execute_antenna_field_solve_plan_with_progress_interruptible(
    _plan: &fullmag_ir::AntennaFieldSolvePlanIR,
    _interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    _progress: &mut dyn FnMut(AntennaFieldStageStatus, Option<String>) -> Result<(), RunError>,
) -> Result<AntennaFieldSolveResult, RunError> {
    Err(RunError {
        message: "antenna field precomputation requires a runner built with the managed native FEM feature"
            .into(),
    })
}

/// Materialize vector fields together with separately scoped carriers such as
/// the target-only CPU FDM multilayer Airbox field.
pub fn snapshot_problem_vector_field_batch(
    problem: &ProblemIR,
    quantities: &[&str],
    request: &LivePreviewRequest,
) -> Result<ProblemVectorFieldBatch, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    snapshot_planned_problem_vector_field_batch(problem, &plan, quantities, request)
}

/// Preserve both prepared field bases and backend-owned observation artifacts.
pub fn snapshot_planned_problem_vector_field_batch(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    quantities: &[&str],
    request: &LivePreviewRequest,
) -> Result<ProblemVectorFieldBatch, RunError> {
    let fields = snapshot_planned_problem_vector_fields(problem, plan, quantities, request)?;
    let auxiliary_artifacts = match &plan.backend_plan {
        BackendPlanIR::FdmMultilayer(fdm)
            if quantities.iter().any(|quantity| {
                fullmag_quantities::normalize_quantity_id(quantity)
                    .ok()
                    .is_some_and(|quantity| quantity.as_str() == "H_demag")
            }) =>
        {
            let engine = dispatch::resolve_fdm_engine(problem)?;
            if engine != dispatch::FdmEngine::CpuReference {
                return Err(RunError {
                    message: format!(
                        "FDM multilayer Airbox materialization requires CPU reference; resolved {:?} is not supported",
                        engine
                    ),
                });
            }
            crate::fdm::cpu::airbox_observation::materialize_airbox_observation_snapshot(
                problem, fdm,
            )
            .map_err(|message| RunError { message })?
        }
        _ => Vec::new(),
    };
    Ok(ProblemVectorFieldBatch {
        fields,
        auxiliary_artifacts,
    })
}

pub fn resolve_runtime_engine(problem: &ProblemIR) -> Result<RuntimeEngineInfo, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    resolve_planned_runtime_engine(problem, &plan)
}

pub fn resolve_planned_runtime_engine(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<RuntimeEngineInfo, RunError> {
    require_supported_fem_topology(problem, plan)?;
    let is_nep = matches!(problem.study, fullmag_ir::StudyIR::DispersiveNep { .. });
    if is_nep {
        dispersive_nep::checked_plan(problem, plan)?;
    }
    if is_nep
        || matches!(problem.study, fullmag_ir::StudyIR::FloquetStability { .. })
        || matches!(&plan.backend_plan, BackendPlanIR::Fem(fem)
            if solver_runtime::registry::is_nonlinear_fem_stage(fem))
    {
        let resolved = dispatch::resolve_fem_nonlinear_orbit_runtime(problem, None)?;
        let dispatch::DispatchEngine::Fem(engine) = resolved.engine else {
            return Err(RunError { message: "nonlinear FEM requires an FEM runtime".into() });
        };
        let (engine_id, label, accelerator) = fem_runtime_engine_info(engine);
        let (backend_family, engine_label) = match &problem.study {
            fullmag_ir::StudyIR::FloquetStability { .. } if engine == dispatch::FemEngine::NativeGpu =>
                ("fem_floquet_stability", "FEM GPU Fourier–Hill stability"),
            fullmag_ir::StudyIR::FloquetStability { .. } =>
                ("fem_floquet_stability", "FEM CPU Fourier–Hill stability"),
            fullmag_ir::StudyIR::DispersiveNep { .. } =>
                ("fem_dispersive_nep", "FEM CPU dispersive NEP (SLEPc EPS)"),
            _ => ("fem", label),
        };
        return Ok(RuntimeEngineInfo {
            backend_family: backend_family.into(),
            engine_id: engine_id.into(),
            engine_label: engine_label.into(),
            accelerator: accelerator.into(),
        });
    }
    match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => Err(crate::field_only_plan_not_executable_as_llg()),
        BackendPlanIR::AntennaExternalLeadInspection(inspection) => {
            solver_runtime::registry::resolve_antenna_inspection_runtime(inspection, None)?;
            Ok(RuntimeEngineInfo {
                backend_family: "fem".into(),
                engine_id: "fem_cpu_native".into(),
                engine_label: "CPU FEM antenna inspection (MFEM)".into(),
                accelerator: "cpu".into(),
            })
        }
        BackendPlanIR::Fdm(fdm) => {
            let engine = dispatch::resolve_fdm_engine_for_plan_with_trail(problem, fdm)?.engine;
            let (engine_id, engine_label, accelerator) = match engine {
                dispatch::FdmEngine::CpuReference => ("fdm_cpu_reference", "CPU FDM", "cpu"),
                dispatch::FdmEngine::CpuNativeHpc => (
                    "fdm_cpu_native_hpc",
                    "CPU Native HPC FDM (AVX-512/MKL/MPI)",
                    "cpu",
                ),
                dispatch::FdmEngine::CudaFdm => ("fdm_cuda", "CUDA FDM", "cuda"),
            };
            Ok(RuntimeEngineInfo {
                backend_family: "fdm".to_string(),
                engine_id: engine_id.to_string(),
                engine_label: engine_label.to_string(),
                accelerator: accelerator.to_string(),
            })
        }
        BackendPlanIR::FdmMultilayer(_) => {
            let engine = dispatch::resolve_fdm_engine(problem)?;
            let (engine_id, engine_label, accelerator) = match engine {
                dispatch::FdmEngine::CpuReference => {
                    ("fdm_multilayer_cpu_reference", "CPU FDM Multilayer", "cpu")
                }
                dispatch::FdmEngine::CpuNativeHpc => (
                    "fdm_cpu_native_hpc",
                    "CPU Native HPC FDM Multilayer (AVX-512/MKL/MPI)",
                    "cpu",
                ),
                dispatch::FdmEngine::CudaFdm => {
                    ("fdm_multilayer_cuda", "CUDA FDM Multilayer", "cuda")
                }
            };
            Ok(RuntimeEngineInfo {
                backend_family: "fdm_multilayer".to_string(),
                engine_id: engine_id.to_string(),
                engine_label: engine_label.to_string(),
                accelerator: accelerator.to_string(),
            })
        }
        BackendPlanIR::Fem(fem) => {
            let engine =
                dispatch::resolve_fem_engine_for_plan_with_trail(problem, fem, false)?.engine;
            let (engine_id, engine_label, accelerator) = fem_runtime_engine_info(engine);
            Ok(RuntimeEngineInfo {
                backend_family: "fem".to_string(),
                engine_id: engine_id.to_string(),
                engine_label: engine_label.to_string(),
                accelerator: accelerator.to_string(),
            })
        }
        BackendPlanIR::FemEigen(fem) => {
            let execution = dispatch::resolve_planned_fem_eigen_execution(problem, plan, fem)?;
            let (engine_id, engine_label, accelerator) = fem_eigen_runtime_engine_info(execution);
            Ok(RuntimeEngineInfo {
                backend_family: "fem_eigen".to_string(),
                engine_id: engine_id.to_string(),
                engine_label: engine_label.to_string(),
                accelerator: accelerator.to_string(),
            })
        }
        BackendPlanIR::FemWaveguideOrbit(_) => {
            crate::solver_runtime::registry::resolve_fem_nonlinear_orbit_runtime(problem, None)?;
            Ok(RuntimeEngineInfo {
                backend_family: "fem_waveguide_orbit".into(),
                engine_id: dispatch::fem_engine_id(dispatch::FemEngine::CpuNative).into(),
                engine_label: "Native FEM CPU waveguide orbit".into(),
                accelerator: "cpu".into(),
            })
        }
        BackendPlanIR::FemFrequencyResponse(response) => {
            let use_gpu = resolve_fem_frequency_response_use_gpu(problem, response)?;
            let (engine_id, engine_label, accelerator) =
                fem_frequency_response_runtime_engine_info(use_gpu);
            Ok(RuntimeEngineInfo {
                backend_family: "fem_frequency_response".to_string(),
                engine_id: engine_id.to_string(),
                engine_label: engine_label.to_string(),
                accelerator: accelerator.to_string(),
            })
        }
        BackendPlanIR::FdmEigen(fdm_eigen) => {
            let engine = dispatch::resolve_fdm_eigen_engine(problem, fdm_eigen)?;
            let use_gpu = engine == dispatch::FdmEngine::CudaFdm;
            if fdm_eigen.elastodynamics.is_none() {
                return Ok(RuntimeEngineInfo {
                    backend_family: "fdm_eigen".into(),
                    engine_id: capabilities::RuntimeEngineId::FdmCpuReference.as_str().into(),
                    engine_label: "CPU FDM Bloch slab (Hermitian reference)".into(),
                    accelerator: "cpu".into(),
                });
            }
            Ok(RuntimeEngineInfo {
                backend_family: "fdm_eigen".to_string(),
                engine_id: if use_gpu {
                    "fdm_cuda"
                } else {
                    "fdm_cpu_native_hpc"
                }
                .to_string(),
                engine_label: if use_gpu {
                    "GPU FDM Virieux Floquet-Bloch (cuSOLVER)"
                } else {
                    "CPU FDM Virieux Floquet-Bloch (oneMKL LAPACK)"
                }
                .to_string(),
                accelerator: if use_gpu { "gpu" } else { "cpu" }.to_string(),
            })
        }
        BackendPlanIR::FdmFrequencyResponse(fdm_fr) => {
            let use_gpu =
                dispatch::resolve_fdm_spectral_use_gpu(problem, fdm_fr.fdm_base.precision)?;
            Ok(RuntimeEngineInfo {
                backend_family: "fdm_frequency_response".to_string(),
                engine_id: if use_gpu {
                    "fdm_cuda"
                } else {
                    "fdm_cpu_native_hpc"
                }
                .to_string(),
                engine_label: if use_gpu {
                    "GPU FDM 3D Harmonic Balance (cuDSS C64F)"
                } else {
                    "CPU FDM 3D Harmonic Balance (oneMKL PARDISO)"
                }
                .to_string(),
                accelerator: if use_gpu { "gpu" } else { "cpu" }.to_string(),
            })
        }
    }
}

fn fem_runtime_engine_info(
    engine: dispatch::FemEngine,
) -> (&'static str, &'static str, &'static str) {
    match engine {
        dispatch::FemEngine::CpuNative => (
            dispatch::fem_engine_id(engine),
            "CPU FEM (MFEM/libCEED/hypre)",
            "cpu",
        ),
        dispatch::FemEngine::NativeGpu => (dispatch::fem_engine_id(engine), "GPU FEM", "gpu"),
    }
}

fn fem_eigen_runtime_engine_info(
    execution: fem::eigen_execution_resolution::PlannedFemEigenExecution<'_>,
) -> (&'static str, &'static str, &'static str) {
    match execution.lane() {
        fem::eigen_execution_resolution::FemEigenExecutionLane::Cpu => (
            "fem_eigen_cpu_baseline",
            if execution.resolution().is_some() {
                "CPU FEM K0 Poisson-airbox Schur/SLEPc"
            } else {
                "CPU FEM Eigen Baseline"
            },
            "cpu",
        ),
        fem::eigen_execution_resolution::FemEigenExecutionLane::Gpu => (
            "fem_eigen_native_gpu",
            if execution.resolution().is_some() {
                "GPU FEM Modal Device Krylov"
            } else {
                "GPU FEM Eigen"
            },
            "gpu",
        ),
    }
}

fn fem_session_runtime_defaults(
    engine: dispatch::FemEngine,
) -> (&'static str, &'static str, &'static str) {
    match engine {
        dispatch::FemEngine::CpuNative => {
            ("fem-cpu-native", "fem_cpu_native", "../../bin/fullmag-bin")
        }
        dispatch::FemEngine::NativeGpu => ("fem-gpu", "fem_native_gpu", "bin/fullmag-fem-gpu-bin"),
    }
}

fn fem_eigen_session_runtime_defaults(
    execution: fem::eigen_execution_resolution::PlannedFemEigenExecution<'_>,
) -> (&'static str, &'static str, &'static str) {
    match execution.lane() {
        fem::eigen_execution_resolution::FemEigenExecutionLane::Cpu => (
            "fem-eigen-cpu-baseline",
            "fem_eigen_cpu_baseline",
            "../../bin/fullmag-bin",
        ),
        fem::eigen_execution_resolution::FemEigenExecutionLane::Gpu => (
            "fem-eigen-gpu",
            "fem_eigen_native_gpu",
            "bin/fullmag-fem-gpu-bin",
        ),
    }
}

pub fn resolve_runtime_capabilities(problem: &ProblemIR) -> Result<BackendCapabilities, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    resolve_planned_runtime_capabilities(problem, &plan)
}

fn fem_frequency_response_session_runtime_defaults(
    engine: dispatch::FemEngine,
) -> (&'static str, &'static str, &'static str) {
    match engine {
        #[cfg(feature = "fem-native")]
        dispatch::FemEngine::CpuNative => (
            "fem-frequency-response-production-cpu",
            "fem_frequency_response_production_cpu",
            if cfg!(feature = "fem-gpu") {
                "bin/fullmag-fem-gpu-bin"
            } else {
                "../../bin/fullmag-bin"
            },
        ),
        #[cfg(not(feature = "fem-native"))]
        dispatch::FemEngine::CpuNative => (
            "fem-frequency-response-validation",
            "fem_frequency_response_dense_validation",
            "../../bin/fullmag-bin",
        ),
        #[cfg(feature = "fem-gpu")]
        dispatch::FemEngine::NativeGpu => (
            "fem-frequency-response-production-gpu",
            "fem_frequency_response_production_gpu",
            "bin/fullmag-fem-gpu-bin",
        ),
        #[cfg(not(feature = "fem-gpu"))]
        dispatch::FemEngine::NativeGpu => (
            "fem-frequency-response-validation",
            "fem_frequency_response_dense_validation",
            "../../bin/fullmag-bin",
        ),
    }
}

fn fem_frequency_response_runtime_engine_info(
    use_gpu: bool,
) -> (&'static str, &'static str, &'static str) {
    #[cfg(feature = "fem-native")]
    {
        if use_gpu && cfg!(feature = "fem-gpu") {
            (
                "fem_frequency_response_production_gpu",
                "FEM Frequency Response Production GPU",
                "gpu",
            )
        } else {
            (
                "fem_frequency_response_production_cpu",
                "FEM Frequency Response Production CPU",
                "cpu",
            )
        }
    }
    #[cfg(not(feature = "fem-native"))]
    {
        let _ = use_gpu;
        (
            "fem_frequency_response_dense_validation",
            "FEM Frequency Response Dense Validation",
            "cpu",
        )
    }
}

fn fem_spectral_artifact_capabilities(profile: &str) -> BackendCapabilities {
    BackendCapabilities {
        engine_id: capabilities::RuntimeEngineId::FemCpuNative,
        capability_profile_version: profile.into(),
        supported_terms: Vec::new(),
        term_scopes: Default::default(),
        feature_capabilities: Default::default(),
        supported_demag_realizations: Vec::new(),
        preview_quantities: Vec::new(),
        snapshot_quantities: Vec::new(),
        scalar_outputs: Vec::new(),
        resolved_quantity_registry: None,
        approximate_operators: Vec::new(),
        supports_frequency_response: false,
        supports_coupled_magnetoelastic_quasistatic: false,
        supports_coupled_magnetoelastic_elastodynamic: false,
        supports_frequency_domain_elastodynamics: false,
        supports_coupled_eigenmodes: false,
        supports_lossy_fallback_override: false,
    }
}

pub fn resolve_planned_runtime_capabilities(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<BackendCapabilities, RunError> {
    require_supported_fem_topology(problem, plan)?;
    if matches!(problem.study, fullmag_ir::StudyIR::DispersiveNep { .. }) {
        dispersive_nep::checked_plan(problem, plan)?;
        // Dedicated spectra and mode fields do not implement generic modal
        // preview or the time-domain snapshot quantity providers.
        return Ok(fem_spectral_artifact_capabilities("fem_dispersive_nep.v1"));
    }
    match &plan.backend_plan {
        BackendPlanIR::AntennaFieldOnly(_)
        | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
        | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => Err(crate::field_only_plan_not_executable_as_llg()),
        BackendPlanIR::AntennaExternalLeadInspection(inspection) => {
            solver_runtime::registry::resolve_antenna_inspection_runtime(inspection, None)?;
            // V/J/H are published by the owned inspection resource, not by the
            // generic magnetic preview or accepted-step observation providers.
            Ok(BackendCapabilities {
                engine_id: capabilities::RuntimeEngineId::FemCpuNative,
                capability_profile_version: "antenna_external_lead_inspection.v1".into(),
                supported_terms: Vec::new(),
                term_scopes: Default::default(),
                feature_capabilities: Default::default(),
                supported_demag_realizations: Vec::new(),
                preview_quantities: Vec::new(),
                snapshot_quantities: Vec::new(),
                scalar_outputs: Vec::new(),
                resolved_quantity_registry: None,
                approximate_operators: Vec::new(),
                supports_frequency_response: false,
                supports_coupled_magnetoelastic_quasistatic: false,
                supports_coupled_magnetoelastic_elastodynamic: false,
                supports_frequency_domain_elastodynamics: false,
                supports_coupled_eigenmodes: false,
                supports_lossy_fallback_override: false,
            })
        }
        BackendPlanIR::Fdm(fdm) => {
            let engine = dispatch::resolve_fdm_engine_for_plan_with_trail(problem, fdm)?.engine;
            let mut capabilities = capabilities_for_fdm_engine_with_precision(
                engine,
                capabilities::FdmCapabilityProfile::SingleGrid,
                fdm.precision,
            );
            restrict_capabilities_to_plan_active_quantities(&mut capabilities, |quantities| {
                active_fdm_preview_quantities(engine, fdm, quantities)
            });
            Ok(capabilities)
        }
        BackendPlanIR::Fem(fem) => {
            let engine =
                dispatch::resolve_fem_engine_for_plan_with_trail(problem, fem, false)?.engine;
            let mut capabilities = capabilities_for_fem_engine(engine);
            restrict_capabilities_to_plan_active_quantities(&mut capabilities, |quantities| {
                active_fem_preview_quantities(engine, fem, quantities)
            });
            Ok(capabilities)
        }
        BackendPlanIR::FdmMultilayer(fdm) => {
            let engine = dispatch::resolve_fdm_engine_with_trail(problem)?.engine;
            let mut capabilities = capabilities_for_fdm_engine_with_precision(
                engine,
                capabilities::FdmCapabilityProfile::Multilayer,
                fdm.precision,
            );
            restrict_capabilities_to_plan_active_quantities(&mut capabilities, |quantities| {
                active_fdm_multilayer_preview_quantities(fdm, quantities)
            });
            Ok(capabilities)
        }
        BackendPlanIR::FemEigen(fem) => {
            let execution = dispatch::resolve_planned_fem_eigen_execution(problem, plan, fem)?;
            let engine = match execution.lane() {
                fem::eigen_execution_resolution::FemEigenExecutionLane::Cpu => {
                    dispatch::FemEngine::CpuNative
                }
                fem::eigen_execution_resolution::FemEigenExecutionLane::Gpu => {
                    dispatch::FemEngine::NativeGpu
                }
            };
            Ok(mark_study_quantity_registry_as_resolved_plan(
                capabilities_for_fem_eigen_engine(engine),
            ))
        }
        BackendPlanIR::FemWaveguideOrbit(_) => {
            Ok(fem_spectral_artifact_capabilities("fem_waveguide_orbit.v1"))
        }
        BackendPlanIR::FemFrequencyResponse(response) => {
            let engine = if resolve_fem_frequency_response_use_gpu(problem, response)? {
                dispatch::FemEngine::NativeGpu
            } else {
                dispatch::FemEngine::CpuNative
            };
            Ok(mark_study_quantity_registry_as_resolved_plan(
                capabilities_for_fem_frequency_response_validation_engine(engine),
            ))
        }
        BackendPlanIR::FdmEigen(fdm_eigen) => {
            let engine = dispatch::resolve_fdm_eigen_engine(problem, fdm_eigen)?;
            let use_gpu = engine == dispatch::FdmEngine::CudaFdm;
            if fdm_eigen.elastodynamics.is_none() {
                let mut capability = capabilities::capabilities_for_fdm_eigen_engine(
                    dispatch::FdmEngine::CpuReference,
                    fdm_eigen.fdm_base.precision,
                );
                capability.supports_coupled_eigenmodes = false;
                return Ok(mark_study_quantity_registry_as_resolved_plan(capability));
            }
            let engine = if use_gpu {
                dispatch::FdmEngine::CudaFdm
            } else {
                dispatch::FdmEngine::CpuNativeHpc
            };
            Ok(mark_study_quantity_registry_as_resolved_plan(
                capabilities::capabilities_for_fdm_eigen_engine(engine, fdm_eigen.fdm_base.precision),
            ))
        }
        BackendPlanIR::FdmFrequencyResponse(fdm_fr) => {
            let use_gpu =
                dispatch::resolve_fdm_spectral_use_gpu(problem, fdm_fr.fdm_base.precision)?;
            let engine = if use_gpu {
                dispatch::FdmEngine::CudaFdm
            } else {
                dispatch::FdmEngine::CpuNativeHpc
            };
            Ok(mark_study_quantity_registry_as_resolved_plan(
                capabilities::capabilities_for_fdm_frequency_response_engine(
                    engine,
                    fdm_fr.fdm_base.precision,
                ),
            ))
        }
    }
}

fn restrict_capabilities_to_plan_active_quantities(
    capabilities: &mut BackendCapabilities,
    filter: impl Fn(&[&str]) -> Vec<&'static str>,
) {
    let preview_quantities = capabilities
        .preview_quantities
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    capabilities.preview_quantities = filter(&preview_quantities)
        .into_iter()
        .map(str::to_string)
        .collect();

    let snapshot_quantities = capabilities
        .snapshot_quantities
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    capabilities.snapshot_quantities = filter(&snapshot_quantities)
        .into_iter()
        .map(str::to_string)
        .collect();

    let (lane, precision) = capabilities
        .resolved_quantity_registry
        .as_ref()
        .map(|registry| (registry.lane.clone(), registry.precision.clone()))
        .unwrap_or_else(|| {
            (
                capabilities.engine_id.as_str().to_string(),
                "unknown".to_string(),
            )
        });
    let active_field_quantities = filter(&fullmag_quantities::all_quantity_ids());
    let scalar_quantities = capabilities
        .scalar_outputs
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    capabilities.resolved_quantity_registry = Some(
        capabilities::ResolvedQuantityProviderRegistry::from_resolved_plan(
            lane,
            precision,
            active_field_quantities,
            scalar_quantities,
        ),
    );
}

pub fn resolve_session_runtime(problem: &ProblemIR) -> Result<ResolvedSessionRuntime, RunError> {
    resolve_session_runtime_with_registry_and_preview(problem, None, false)
}

pub fn resolve_session_runtime_for_preview(
    problem: &ProblemIR,
    field_every_n: u64,
) -> Result<ResolvedSessionRuntime, RunError> {
    resolve_session_runtime_with_registry_and_preview(problem, None, field_every_n != u64::MAX)
}

pub fn resolve_session_runtime_with_registry(
    problem: &ProblemIR,
    registry: Option<&RuntimeRegistry>,
) -> Result<ResolvedSessionRuntime, RunError> {
    resolve_session_runtime_with_registry_and_preview(problem, registry, false)
}

pub fn resolve_session_runtime_with_registry_and_preview(
    problem: &ProblemIR,
    registry: Option<&RuntimeRegistry>,
    preview_enabled: bool,
) -> Result<ResolvedSessionRuntime, RunError> {
    let plan = fullmag_plan::plan(problem)?;
    resolve_planned_session_runtime_with_registry_and_preview(
        problem,
        &plan,
        registry,
        preview_enabled,
    )
}

/// Resolve session runtime metadata against an already materialized plan.
///
/// The script-mode orchestrator commonly has a canonical `ExecutionPlanIR`
/// in hand.  Replanning a large mixed-P1 FEM mesh just to render the runtime
/// selection is both redundant and expensive on the Windows bind mount.
pub fn resolve_session_runtime_for_plan_and_preview(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    field_every_n: u64,
) -> Result<ResolvedSessionRuntime, RunError> {
    resolve_planned_session_runtime_with_registry_and_preview(
        problem,
        plan,
        None,
        field_every_n != u64::MAX,
    )
}

pub(crate) fn resolve_planned_session_runtime_with_registry_and_preview(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    registry: Option<&RuntimeRegistry>,
    preview_enabled: bool,
) -> Result<ResolvedSessionRuntime, RunError> {
    let resolved_cpu_threads = configured_cpu_threads(problem);
    let requested_cpu_threads = requested_cpu_threads(problem).map(|threads| threads as usize);
    let is_nep = matches!(problem.study, fullmag_ir::StudyIR::DispersiveNep { .. });
    let effective_requested_device = match &plan.backend_plan {
        BackendPlanIR::AntennaExternalLeadInspection(inspection) => {
            match inspection.requested_execution.device {
                fullmag_ir::ExecutionDevice::Auto => "auto".into(),
                fullmag_ir::ExecutionDevice::Cpu => "cpu".into(),
                fullmag_ir::ExecutionDevice::Gpu => "gpu".into(),
            }
        }
        BackendPlanIR::Fdm(_) | BackendPlanIR::FdmMultilayer(_) => {
            dispatch::requested_registry_device_for_fdm(problem)
        }
        BackendPlanIR::FdmEigen(fdm) if fdm.elastodynamics.is_none() => {
            dispatch::requested_registry_device_for_fdm(problem)
        }
        BackendPlanIR::FemEigen(fem) if !is_nep => {
            match fem::eigen_execution_resolution::resolve_planned_fem_eigen_execution(plan, fem)? {
                Some(execution) => match execution
                    .resolution()
                    .expect("planned FEM eigen execution owns a resolution")
                    .requested_device
                {
                    fullmag_ir::ExecutionDevice::Auto => "auto".to_string(),
                    fullmag_ir::ExecutionDevice::Cpu => "cpu".to_string(),
                    fullmag_ir::ExecutionDevice::Gpu => "gpu".to_string(),
                },
                None => dispatch::effective_fem_device_request(problem),
            }
        }
        _ => dispatch::effective_fem_device_request(problem),
    };
    let requested_mode = match problem.validation_profile.execution_mode {
        fullmag_ir::ExecutionMode::Strict => "strict".to_string(),
        fullmag_ir::ExecutionMode::Extended => "extended".to_string(),
        fullmag_ir::ExecutionMode::Hybrid => "hybrid".to_string(),
    };
    let dispatch_resolution = dispatch::resolve_with_registry_for_plan(
        problem,
        plan,
        registry,
        explicit_selection_from_problem(problem),
        preview_enabled,
    )?;

    match (&plan.backend_plan, dispatch_resolution.engine) {
        (
            backend @ (BackendPlanIR::Fdm(_) | BackendPlanIR::FdmEigen(_)),
            dispatch::DispatchEngine::Fdm(engine),
        ) if !matches!(backend, BackendPlanIR::FdmEigen(eigen) if eigen.elastodynamics.is_some()) => {
            let (default_family, engine_id, default_worker) = match engine {
                dispatch::FdmEngine::CpuReference => (
                    "cpu-reference",
                    "fdm_cpu_reference",
                    "../../bin/fullmag-bin",
                ),
                dispatch::FdmEngine::CpuNativeHpc => (
                    "cpu-native-hpc",
                    "fdm_cpu_native_hpc",
                    "../../bin/fullmag-bin",
                ),
                dispatch::FdmEngine::CudaFdm => {
                    ("fdm-cuda", "fdm_cuda", "bin/fullmag-fdm-cuda-bin")
                }
            };
            Ok(ResolvedSessionRuntime {
                requested_device: effective_requested_device,
                requested_cpu_threads,
                resolved_cpu_threads,
                resolved_backend: dispatch_resolution.resolved_backend,
                resolved_device: dispatch_resolution.resolved_device,
                resolved_precision: dispatch_resolution.resolved_precision,
                resolved_mode: requested_mode,
                resolved_runtime_family: Some(
                    dispatch_resolution
                        .runtime_family
                        .unwrap_or_else(|| default_family.to_string()),
                ),
                resolved_engine_id: Some(engine_id.to_string()),
                resolved_worker: Some(
                    dispatch_resolution
                        .worker
                        .unwrap_or_else(|| default_worker.to_string()),
                ),
                resolved_fallback: dispatch_resolution.fallback,
                fem_crossover_decision: None,
            })
        }
        (BackendPlanIR::FdmMultilayer(_), dispatch::DispatchEngine::Fdm(engine)) => {
            let (default_family, engine_id, default_worker) = match engine {
                dispatch::FdmEngine::CpuReference => (
                    "cpu-reference",
                    "fdm_multilayer_cpu_reference",
                    "../../bin/fullmag-bin",
                ),
                dispatch::FdmEngine::CpuNativeHpc => (
                    "cpu-native-hpc",
                    "fdm_cpu_native_hpc",
                    "../../bin/fullmag-bin",
                ),
                dispatch::FdmEngine::CudaFdm => (
                    "fdm-cuda",
                    "fdm_multilayer_cuda",
                    "bin/fullmag-fdm-cuda-bin",
                ),
            };
            Ok(ResolvedSessionRuntime {
                requested_device: effective_requested_device,
                requested_cpu_threads,
                resolved_cpu_threads,
                resolved_backend: dispatch_resolution.resolved_backend,
                resolved_device: dispatch_resolution.resolved_device,
                resolved_precision: dispatch_resolution.resolved_precision,
                resolved_mode: requested_mode,
                resolved_runtime_family: Some(
                    dispatch_resolution
                        .runtime_family
                        .unwrap_or_else(|| default_family.to_string()),
                ),
                resolved_engine_id: Some(engine_id.to_string()),
                resolved_worker: Some(
                    dispatch_resolution
                        .worker
                        .unwrap_or_else(|| default_worker.to_string()),
                ),
                resolved_fallback: dispatch_resolution.fallback,
                fem_crossover_decision: None,
            })
        }
        (backend, dispatch::DispatchEngine::Fem(engine))
            if is_nep
                || matches!(
                    backend,
                    BackendPlanIR::Fem(_)
                        | BackendPlanIR::FemWaveguideOrbit(_)
                        | BackendPlanIR::AntennaExternalLeadInspection(_)
                ) =>
        {
            let (default_family, engine_id, default_worker) = fem_session_runtime_defaults(engine);
            Ok(ResolvedSessionRuntime {
                requested_device: effective_requested_device,
                requested_cpu_threads,
                resolved_cpu_threads,
                resolved_backend: dispatch_resolution.resolved_backend,
                resolved_device: dispatch_resolution.resolved_device,
                resolved_precision: dispatch_resolution.resolved_precision,
                resolved_mode: requested_mode,
                resolved_runtime_family: Some(
                    dispatch_resolution
                        .runtime_family
                        .unwrap_or_else(|| default_family.to_string()),
                ),
                resolved_engine_id: Some(engine_id.to_string()),
                resolved_worker: Some(
                    dispatch_resolution
                        .worker
                        .unwrap_or_else(|| default_worker.to_string()),
                ),
                resolved_fallback: dispatch_resolution.fallback,
                fem_crossover_decision: dispatch_resolution.fem_crossover_decision,
            })
        }
        (BackendPlanIR::FemEigen(fem), dispatch::DispatchEngine::Fem(engine)) => {
            let execution = dispatch::resolve_planned_fem_eigen_execution(problem, plan, fem)?;
            let expected_engine = match execution.lane() {
                fem::eigen_execution_resolution::FemEigenExecutionLane::Cpu => {
                    dispatch::FemEngine::CpuNative
                }
                fem::eigen_execution_resolution::FemEigenExecutionLane::Gpu => {
                    dispatch::FemEngine::NativeGpu
                }
            };
            if engine != expected_engine {
                return Err(RunError {
                    message: format!(
                        "planned_fem_eigen_session_engine_mismatch: planned={} registry={}",
                        execution.engine_id(),
                        dispatch::fem_eigen_engine_id(engine)
                    ),
                });
            }
            let (default_family, engine_id, default_worker) =
                fem_eigen_session_runtime_defaults(execution);
            Ok(ResolvedSessionRuntime {
                requested_device: effective_requested_device,
                requested_cpu_threads,
                resolved_cpu_threads,
                resolved_backend: dispatch_resolution.resolved_backend,
                resolved_device: dispatch_resolution.resolved_device,
                resolved_precision: dispatch_resolution.resolved_precision,
                resolved_mode: requested_mode,
                resolved_runtime_family: Some(
                    dispatch_resolution
                        .runtime_family
                        .unwrap_or_else(|| default_family.to_string()),
                ),
                resolved_engine_id: Some(engine_id.to_string()),
                resolved_worker: Some(
                    dispatch_resolution
                        .worker
                        .unwrap_or_else(|| default_worker.to_string()),
                ),
                resolved_fallback: dispatch_resolution.fallback,
                fem_crossover_decision: None,
            })
        }
        (BackendPlanIR::FemFrequencyResponse(_), dispatch::DispatchEngine::Fem(engine)) => {
            let (default_family, engine_id, default_worker) =
                fem_frequency_response_session_runtime_defaults(engine);
            Ok(ResolvedSessionRuntime {
                requested_device: effective_requested_device,
                requested_cpu_threads,
                resolved_cpu_threads,
                resolved_backend: dispatch_resolution.resolved_backend,
                resolved_device: dispatch_resolution.resolved_device,
                resolved_precision: dispatch_resolution.resolved_precision,
                resolved_mode: requested_mode,
                resolved_runtime_family: Some(
                    dispatch_resolution
                        .runtime_family
                        .unwrap_or_else(|| default_family.to_string()),
                ),
                resolved_engine_id: Some(engine_id.to_string()),
                resolved_worker: Some(
                    dispatch_resolution
                        .worker
                        .unwrap_or_else(|| default_worker.to_string()),
                ),
                resolved_fallback: dispatch_resolution.fallback,
                fem_crossover_decision: None,
            })
        }
        _ => Err(RunError {
            message:
                "runtime registry resolved an engine family incompatible with the planned backend"
                    .to_string(),
        }),
    }
}

pub(crate) fn requested_cpu_threads(problem: &ProblemIR) -> Option<u32> {
    if let Ok(Some(resources)) = fullmag_ir::ComputeResourcesIR::from_problem(problem) {
        return resources.cpu.threads.count();
    }
    problem
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(Value::as_object)
        .and_then(|selection| selection.get("cpu_threads"))
        .and_then(Value::as_u64)
        .and_then(|threads| u32::try_from(threads).ok())
}

pub(crate) fn configured_cpu_threads(problem: &ProblemIR) -> usize {
    configured_cpu_threads_with_auto_resolution(problem, external_auto_resolved_cpu_threads())
}

fn configured_control_pool_threads(problem: &ProblemIR, plan: &ExecutionPlanIR) -> usize {
    let native_fem_lane = matches!(
        &plan.backend_plan,
        BackendPlanIR::Fem(_)
            | BackendPlanIR::FemEigen(_)
            | BackendPlanIR::FemFrequencyResponse(_)
            | BackendPlanIR::FemWaveguideOrbit(_)
    );
    let configured_threads = configured_cpu_threads(problem);
    let native_threads = native_fem_lane
        .then(|| configured_native_fem_threads(problem, configured_threads));
    effective_control_pool_threads(configured_threads, native_threads)
}

fn configured_native_fem_threads(problem: &ProblemIR, fallback: usize) -> usize {
    let requested = fullmag_ir::ComputeResourcesIR::from_problem(problem)
        .ok()
        .flatten()
        .and_then(|resources| resources.cpu.native_threads.count())
        .map(|threads| threads as usize);
    requested
        .or_else(|| positive_environment_thread_count("FULLMAG_NATIVE_THREADS_AUTO_RESOLVED"))
        .or_else(|| positive_environment_thread_count("OMP_NUM_THREADS"))
        .or_else(|| positive_environment_thread_count("FULLMAG_CPU_THREADS"))
        .unwrap_or_else(|| fallback.max(1))
}

fn positive_environment_thread_count(name: &str) -> Option<usize> {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|threads| *threads > 0)
}

fn effective_control_pool_threads(
    configured_threads: usize,
    native_threads: Option<usize>,
) -> usize {
    // Native FEM shares its CPU allocation with OpenMP. A multi-thread OpenMP
    // team owns the lane; a single-thread native path can leave Rayon capacity
    // available for host-side work without multiplying active pools.
    if native_threads.is_some_and(|threads| threads > 1) {
        1
    } else {
        configured_threads.max(1)
    }
}

fn configured_cpu_threads_with_auto_resolution(
    problem: &ProblemIR,
    external_auto_resolved: Option<usize>,
) -> usize {
    if let Ok(Some(resources)) = fullmag_ir::ComputeResourcesIR::from_problem(problem) {
        return resources.cpu.threads.count().map_or_else(
            || resolve_auto_cpu_threads(default_cpu_threads(), external_auto_resolved),
            |threads| threads as usize,
        );
    }
    // 1. Explicit per-problem setting from runtime_metadata
    if let Some(threads) = requested_cpu_threads(problem).map(|threads| threads as usize) {
        return threads;
    }
    // 2. Environment variable override
    if let Some(threads) = env_cpu_threads() {
        return threads;
    }
    // 3. Default: all available cores
    default_cpu_threads()
}

const DEFAULT_AUTO_CPU_THREAD_CAP: usize = 16;

fn resolve_auto_cpu_threads(host_threads: usize, external_resolved: Option<usize>) -> usize {
    external_resolved
        .unwrap_or(DEFAULT_AUTO_CPU_THREAD_CAP)
        .min(host_threads.max(1))
}

/// Read thread count from `FULLMAG_CPU_THREADS` (or `RAYON_NUM_THREADS` as fallback).
///
/// The Windows Docker FEM lane exposes `FULLMAG_CPU_THREADS=auto` by default.
/// Treating the literal value as an invalid integer would silently fall back to
/// all host cores and oversubscribe the Rust control-plane pool before native
/// FEM can apply its mesh-aware OpenMP cap. Keep the early pool conservative;
/// the native backend still resolves its final OpenMP count from mesh size.
fn env_cpu_threads() -> Option<usize> {
    let fullmag_value = std::env::var("FULLMAG_CPU_THREADS").ok();
    if fullmag_value
        .as_deref()
        .is_some_and(|value| value.eq_ignore_ascii_case("auto"))
    {
        return Some(resolve_auto_cpu_threads(
            default_cpu_threads(),
            external_auto_resolved_cpu_threads(),
        ));
    }
    fullmag_value
        .or_else(|| std::env::var("RAYON_NUM_THREADS").ok())
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&threads| threads >= 1)
}

fn external_auto_resolved_cpu_threads() -> Option<usize> {
    std::env::var("FULLMAG_CPU_THREADS_AUTO_RESOLVED")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&threads| threads >= 1)
}

fn default_cpu_threads() -> usize {
    std::thread::available_parallelism()
        .map(|parallelism| parallelism.get())
        .unwrap_or(1)
}

fn with_cpu_parallelism<T>(
    cpu_threads: usize,
    f: impl FnOnce() -> Result<T, RunError> + Send,
) -> Result<T, RunError>
where
    T: Send,
{
    #[cfg(test)]
    let f = frequency_response::lifecycle_test_oscillator::inherit_on_worker(f);
    use std::sync::Mutex;
    static CACHED_POOL: Mutex<Option<(usize, rayon::ThreadPool)>> = Mutex::new(None);

    let mut guard = CACHED_POOL.lock().unwrap();
    let pool = match guard.as_ref() {
        Some((cached_threads, _)) if *cached_threads == cpu_threads => {
            // Reuse existing pool with matching thread count
            let (_, pool) = guard.as_ref().unwrap();
            return pool.install(f);
        }
        _ => {
            // Build a new pool (first call or thread count changed).
            // Match fullmag-cli's 16 MiB stack size so native FEM C++/SLEPc
            // calls never overflow a 2 MiB default Rayon worker stack.
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(cpu_threads)
                .stack_size(16 * 1024 * 1024)
                .build()
                .map_err(|error| RunError {
                    message: format!("failed to configure CPU thread pool: {error}"),
                })?;
            *guard = Some((cpu_threads, pool));
            let (_, pool) = guard.as_ref().unwrap();
            pool.install(f)
        }
    };
    pool
}

/// Execute a reference FDM plan without artifact writing.
pub fn run_reference_fdm(
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
) -> Result<RunResult, RunError> {
    Ok(cpu_reference::execute_reference_fdm(plan, until_seconds, outputs, None, None)?.result)
}

/// Execute the narrow Rust FEM reference plan without artifact writing.
///
/// This entry point is intentionally explicit about the reference lane.  It
/// is used by cross-discretization and regression probes; production FEM
/// qualification continues to use the managed MFEM/libCEED backend.
pub fn run_reference_fem(
    plan: &FemPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
) -> Result<RunResult, RunError> {
    Ok(fem_baseline::execute_reference_fem(plan, until_seconds, outputs, None, None)?.result)
}

/// Continue the non-frozen CPU-double M3 solver state from a complete V1 payload.
/// The caller supplies the unchanged original FDM plan and execution endpoint.
/// This restores solver state, not the committed output prefix or output cursors,
/// and does not qualify public checkpoint ExactResume admission.
pub fn resume_reference_fdm_from_coupled_checkpoint(
    plan: &FdmPlanIR,
    checkpoint: serde_json::Value,
    until_seconds: f64,
    outputs: &[OutputIR],
) -> Result<RunResult, RunError> {
    Ok(
        cpu_reference::execute_reference_fdm_with_coupled_checkpoint(
            plan,
            until_seconds,
            outputs,
            None,
            None,
            Some(checkpoint),
        )?
        .result,
    )
}

/// Resume the fixed-step CPU-double ABM3 reference runtime from its complete,
/// versioned solver checkpoint. The checkpoint must match the exact FDM plan;
/// incompatible schemas, timestep policies, or plan identities fail closed.
pub fn resume_reference_fdm_from_abm3_checkpoint(
    plan: &FdmPlanIR,
    checkpoint: serde_json::Value,
    until_seconds: f64,
    outputs: &[OutputIR],
) -> Result<RunResult, RunError> {
    Ok(
        cpu_reference::execute_reference_fdm_with_coupled_checkpoint(
            plan,
            until_seconds,
            outputs,
            None,
            None,
            Some(checkpoint),
        )?
        .result,
    )
}

/// Resume the CPU-double FDM reference lane from a durable Frozen Spins
/// checkpoint. The resolved mask/reference are restored verbatim; the
/// authored selector is not evaluated during restart.
pub fn resume_reference_fdm_from_frozen_spins_checkpoint(
    plan: &FdmPlanIR,
    checkpoint: serde_json::Value,
    until_seconds: f64,
    outputs: &[OutputIR],
) -> Result<RunResult, RunError> {
    Ok(
        cpu_reference::execute_reference_fdm_with_coupled_checkpoint(
            plan,
            until_seconds,
            outputs,
            None,
            None,
            Some(checkpoint),
        )?
        .result,
    )
}

/// Numerical evidence from limited non-frozen CPU-double M3 V1 continuation.
/// This is not qualification of checkpoint/output ExactResume.
#[derive(serde::Serialize)]
pub struct CoupledM3ResumeEvidence {
    status: RunStatus,
    total_steps: usize,
    final_time: Option<f64>,
    final_magnetization: Vec<[f64; 3]>,
    accepted_transport: Box<serde_json::value::RawValue>,
    coupled_checkpoint: Box<serde_json::value::RawValue>,
}

/// Continue complete M3 V1 solver state with the unchanged original FDM plan
/// and execution endpoint, returning its final accepted numerical artifacts.
/// Committed output prefixes/cursors and public ExactResume remain unsupported.
pub fn resume_reference_fdm_from_coupled_checkpoint_evidence(
    plan: &FdmPlanIR,
    checkpoint: serde_json::Value,
    until_seconds: f64,
    outputs: &[OutputIR],
) -> Result<CoupledM3ResumeEvidence, RunError> {
    let executed = cpu_reference::execute_reference_fdm_with_coupled_checkpoint(
        plan,
        until_seconds,
        outputs,
        None,
        None,
        Some(checkpoint),
    )?;
    let artifact = |path: &str| -> Result<Box<serde_json::value::RawValue>, RunError> {
        let bytes = &executed
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == path)
            .ok_or_else(|| RunError {
                message: format!("resumed coupled M3 execution did not emit {path}"),
            })?
            .bytes;
        let raw = String::from_utf8(bytes.clone()).map_err(|error| RunError {
            message: format!("reading resumed coupled M3 artifact {path}: {error}"),
        })?;
        serde_json::value::RawValue::from_string(raw).map_err(|error| RunError {
            message: format!("validating resumed coupled M3 artifact {path}: {error}"),
        })
    };
    Ok(CoupledM3ResumeEvidence {
        status: executed.result.status,
        total_steps: executed.result.steps.len(),
        final_time: executed.result.steps.last().map(|step| step.time),
        final_magnetization: executed.result.final_magnetization,
        accepted_transport: artifact("transport/spin_transport_accepted.json")?,
        coupled_checkpoint: artifact("transport/coupled_checkpoint.json")?,
    })
}

pub fn run_reference_multilayer_fdm(
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
) -> Result<RunResult, RunError> {
    if !plan.relaxation.as_ref().is_some_and(|control|
        control.algorithm == fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb)
    {
        fdm::reject_adaptive_multilayer_plan(plan)?;
    }
    Ok(multilayer_reference::execute_reference_fdm_multilayer(
        plan,
        until_seconds,
        outputs,
        None,
        None,
    )?
    .result)
}

/// Resume the fixed-step CPU-double multilayer ABM3 reference runtime from a
/// durable solver checkpoint.  The checkpoint binds the complete multilayer
/// plan, layer layout, ABM3 RHS history and (when enabled) Frozen Spins
/// reference/mask identity; any mismatch fails closed before state mutation.
pub fn resume_reference_multilayer_fdm_from_abm3_checkpoint(
    plan: &FdmMultilayerPlanIR,
    checkpoint: serde_json::Value,
    until_seconds: f64,
    outputs: &[OutputIR],
) -> Result<RunResult, RunError> {
    fdm::reject_adaptive_multilayer_plan(plan)?;
    Ok(
        multilayer_reference::execute_reference_fdm_multilayer_with_checkpoint(
            plan,
            until_seconds,
            outputs,
            None,
            None,
            Some(checkpoint),
        )?
        .result,
    )
}

/// Run a FEM eigenmode analysis on the CPU FEM baseline engine.
///
/// Returns a [`types::FemEigenRunResult`] with the solver status and all artifact
/// files produced during the solve. Path k-sampling is routed through the
/// public CPU path orchestrator so callers receive the same V2 dispersion
/// artifacts as the main dispatcher.
pub fn run_reference_fem_eigen(
    plan: &fullmag_ir::FemEigenPlanIR,
    outputs: &[OutputIR],
) -> Result<types::FemEigenRunResult, RunError> {
    if let Some(certificate) = plan
        .mesh_build_report
        .as_ref()
        .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
    {
        validate_mixed_v3_certificate_on_mesh(
            &plan.mesh,
            certificate,
            "fem_eigen_mixed_v3_certificate",
        )?;
    } else {
        require_tetrahedral_fem_plan_mesh(
            &plan.mesh,
            plan.mesh_build_report.as_ref(),
            "fem_eigen_reference",
        )?;
    }
    let executed = dispatch::execute_fem_eigen(
        fem::eigen_execution_resolution::PlannedFemEigenExecution::legacy(
            fem::eigen_execution_resolution::FemEigenExecutionLane::Cpu,
        ),
        plan,
        outputs,
    )?;
    Ok(types::FemEigenRunResult {
        status: executed.result.status,
        artifacts: executed
            .auxiliary_artifacts
            .into_iter()
            .map(|a| (a.relative_path, a.bytes))
            .collect(),
    })
}

/// Hidden process-worker entry point used by the adaptive independent-k pool.
/// The CLI wrapper keeps the request/response protocol file based so startup
/// diagnostics cannot be mistaken for solver output.
pub fn run_eigen_k_worker_request_file(
    request_path: &std::path::Path,
) -> Result<(), RunError> {
    fem::eigen_k_worker::run_request_file(request_path)
}

#[cfg(test)]
mod fem_live_control_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_initial_snapshot_requires_a_due_time_evolution_and_excludes_probes() {
        let mut problem = ProblemIR::bootstrap_example();
        assert!(initial_texture_snapshot_for_study(&problem, true).unwrap());
        assert!(!initial_texture_snapshot_for_study(&problem, false).unwrap());

        let sampling = problem.study.sampling().clone();
        problem.study = fullmag_ir::StudyIR::FieldOnly { sampling };
        assert!(!initial_texture_snapshot_for_study(&problem, true).unwrap());

        problem = ProblemIR::bootstrap_example();
        *problem.study.sampling_mut() = fullmag_ir::SamplingIR {
            outputs: vec![], table_autosave: None, stage_autosave: None,
        };
        problem.problem_meta.runtime_metadata.insert(
            fullmag_ir::STATIC_FIELD_PROBE_KEY.into(),
            serde_json::json!({"quantity": "H_eff"}),
        );
        assert!(!initial_texture_snapshot_for_study(&problem, true).unwrap());
    }

    fn fdm_bloch_slab_path_problem(dz: f64, k: f64) -> serde_json::Value {
        let [dx, dy] = [200e-9_f64, 20e-9];
        let mut encoded = serde_json::to_value(ProblemIR::bootstrap_example()).unwrap();
        encoded["backend_policy"]["discretization_hints"]["fdm"]["cell"] =
            serde_json::json!([dx, dy, dz]);
        encoded["backend_policy"]["discretization_hints"]["fdm"]["default_cell"] =
            serde_json::json!([dx, dy, dz]);
        encoded["problem_meta"]["runtime_metadata"]["runtime_selection"] =
            serde_json::json!({"device": "cpu", "precision": "double"});
        encoded["magnets"][0]["initial_magnetization"] =
            serde_json::json!({"kind": "uniform", "value": [0.0, 0.0, 1.0]});
        encoded["pbc"] = serde_json::json!({
            "axes": ["periodic", "periodic", "open"],
            "demag": "open"
        });
        encoded["energy_terms"] = serde_json::json!([
            {"kind": "exchange"},
            {"kind": "demag"},
            {"kind": "zeeman", "B": [0.0, 0.0, 2.0]}
        ]);
        encoded["study"] = serde_json::json!({
            "kind": "eigenmodes",
            "dynamics": {"kind": "llg", "gyromagnetic_ratio": 221100.0, "integrator": "heun"},
            "operator": {"kind": "full_2x2", "include_demag": true},
            "count": 1,
            "target": {"kind": "lowest"},
            "equilibrium": {"kind": "provided"},
            "k_sampling": {
                "kind": "path",
                "points": [
                    {"label": "-k", "k_vector": [-k, 0.0, 0.0]},
                    {"label": "gamma", "k_vector": [0.0, 0.0, 0.0]},
                    {"label": "+k", "k_vector": [k, 0.0, 0.0]}
                ],
                "samples_per_segment": [1, 1],
                "closed": false
            },
            "normalization": "unit_l2",
            "damping_policy": "ignore",
            "spin_wave_bc": "floquet",
            "magnetostatic_bc": "open",
            "sampling": {"outputs": [
                {"kind": "eigen_spectrum", "quantity": "eigenfrequency", "scope": "per_sample"}
            ]}
        });
        encoded
    }

    #[test]
    fn fdm_bloch_slab_runs_signed_path_and_publishes_kittel_spectrum() {
        let [dx, dz] = [200e-9_f64, 6e-9];
        let k = 1e7_f64;
        let problem: ProblemIR = serde_json::from_value(fdm_bloch_slab_path_problem(dz, k)).unwrap();
        let plan = fullmag_plan::plan(&problem).expect("plan FDM Bloch slab");
        let runtime = resolve_session_runtime_for_plan_and_preview(&problem, &plan, u64::MAX)
            .expect("resolve the magnetic FDM eigen session");
        assert_eq!(runtime.requested_device, "cpu");
        assert_eq!(runtime.resolved_device, "cpu");
        assert_eq!(runtime.resolved_engine_id.as_deref(), Some("fdm_cpu_reference"));
        assert!(runtime.resolved_fallback.is_none());
        let engine = resolve_planned_runtime_engine(&problem, &plan).expect("resolve eigen engine");
        assert_eq!(engine.engine_id, "fdm_cpu_reference");

        let output_dir =
            std::env::temp_dir().join(format!("fullmag-fdm-bloch-slab-{}", uuid::Uuid::new_v4()));
        let result = run_problem(&problem, 0.0, &output_dir);
        let spectrum = std::fs::read(output_dir.join("eigen/spectrum.v2.json"));
        if output_dir.exists() {
            std::fs::remove_dir_all(output_dir).expect("remove this test's artifact directory");
        }
        assert_eq!(
            result.expect("FDM Bloch slab runs").status,
            RunStatus::Completed
        );
        let spectrum: serde_json::Value =
            serde_json::from_slice(&spectrum.expect("spectrum was published")).unwrap();
        assert_eq!(spectrum["backend_engine_id"], "fdm_cpu_reference");
        assert_eq!(spectrum["solver_model"], "fdm_bloch_slab_hermitian");
        assert_eq!(spectrum["used_gpu"], false);
        let samples = spectrum["samples"].as_array().expect("signed path samples");
        assert_eq!(samples.len(), 3);

        let mu0 = 4e-7 * std::f64::consts::PI;
        let ms = 800e3;
        let exchange = 2.0 * 13e-12 / (mu0 * ms);
        for (sample, signed_k) in samples.iter().zip([-k, 0.0, k]) {
            assert_eq!(sample["k_rad_per_m"][0].as_f64(), Some(signed_k));
            let x = signed_k.abs() * dz;
            let transverse_demag = if x == 0.0 {
                0.0
            } else {
                ms * (1.0 + (-x).exp_m1() / x)
            };
            let field =
                2.0 / mu0 - ms + exchange * 4.0 * ((signed_k * dx * 0.5).sin() / dx).powi(2);
            let expected = 221100.0 * (field * (field + transverse_demag)).sqrt();
            let mode = &sample["modes"][0];
            let frequency = mode["omega_re_rad_s"].as_f64().expect("angular frequency");
            assert!((frequency / expected - 1.0).abs() < 1e-10);
            assert!(mode["frequency_error_bound_rad_per_s"].as_f64().unwrap() < 1e-9 * expected);
        }
    }

    #[test]
    fn fdm_bloch_slab_rejects_an_explicit_native_hpc_request() {
        let mut encoded = fdm_bloch_slab_path_problem(6.0e-9, 1.0e7);
        encoded["problem_meta"]["runtime_metadata"]["runtime_selection"]["realization"] =
            serde_json::json!("fdm_cpu_native_hpc");
        let problem: ProblemIR = serde_json::from_value(encoded).unwrap();
        let plan = fullmag_plan::plan(&problem).expect("plan the CPU shape and physics");
        let output_dir =
            std::env::temp_dir().join(format!("fullmag-fdm-bloch-engine-{}", uuid::Uuid::new_v4()));
        let execution_error = run_planned_problem(&problem, &plan, 0.0, &output_dir);
        let published_spectrum = output_dir.join("eigen/spectrum.v2.json").exists();
        if output_dir.exists() {
            std::fs::remove_dir_all(&output_dir).expect("remove this test's artifact directory");
        }
        assert!(!published_spectrum);
        let diagnostic = "require fdm_cpu_reference, resolved fdm_cpu_native_hpc";
        assert!(execution_error.unwrap_err().message.contains(diagnostic));
        assert!(
            resolve_session_runtime_for_plan_and_preview(&problem, &plan, u64::MAX)
                .unwrap_err()
                .message
                .contains(diagnostic)
        );
        assert!(resolve_planned_runtime_engine(&problem, &plan)
            .unwrap_err()
            .message
            .contains(diagnostic));
        assert!(resolve_planned_runtime_capabilities(&problem, &plan)
            .unwrap_err()
            .message
            .contains(diagnostic));
    }

    #[test]
    fn fdm_bloch_slab_publishes_the_first_nonuniform_thickness_mode() {
        let dz = 1.0e-9_f64;
        let cells = 100;
        let mu0 = 4.0e-7 * std::f64::consts::PI;
        let ms = 140.0e3;
        let exchange = 3.7e-12;
        let mut encoded = fdm_bloch_slab_path_problem(dz, 1.0e7);
        encoded["geometry"]["entries"][0]["size"][2] = serde_json::json!(f64::from(cells) * dz);
        encoded["materials"][0]["saturation_magnetisation"] = serde_json::json!(ms);
        encoded["materials"][0]["exchange_stiffness"] = serde_json::json!(exchange);
        encoded["energy_terms"][2]["B"][2] = serde_json::json!(0.5);
        encoded["study"]["count"] = serde_json::json!(2);
        encoded["study"]["k_sampling"] =
            serde_json::json!({"kind": "single", "k_vector": [0.0, 0.0, 0.0]});
        let problem: ProblemIR = serde_json::from_value(encoded).unwrap();
        let mut plan = fullmag_plan::plan(&problem).expect("plan a 100-cell film");
        let BackendPlanIR::FdmEigen(eigen) = &mut plan.backend_plan else {
            panic!("expected magnetic FDM eigen plan");
        };
        assert_eq!(eigen.fdm_base.grid.cells, [1, 1, cells as u32]);
        // Place the film at a world offset that broke geometric neighbor detection.
        eigen.fdm_base.origin_m[2] = -50.0e-9;
        let output_dir =
            std::env::temp_dir().join(format!("fullmag-fdm-bloch-pssw-{}", uuid::Uuid::new_v4()));
        let run = run_planned_problem(&problem, &plan, 0.0, &output_dir);
        let spectrum = std::fs::read(output_dir.join("eigen/spectrum.v2.json"));
        if output_dir.exists() {
            std::fs::remove_dir_all(&output_dir).expect("remove this test's artifact directory");
        }
        assert_eq!(
            run.expect("run FDM thickness modes").status,
            RunStatus::Completed,
        );
        let spectrum: serde_json::Value =
            serde_json::from_slice(&spectrum.expect("spectrum was published")).unwrap();
        let gamma_sample = &spectrum["samples"][0];
        assert_eq!(
            gamma_sample["k_rad_per_m"],
            serde_json::json!([0.0, 0.0, 0.0]),
        );
        let modes = gamma_sample["modes"].as_array().unwrap();
        assert_eq!(modes.len(), 2);
        for (index, mode) in modes.iter().enumerate() {
            let angle = std::f64::consts::PI * index as f64 / (2.0 * f64::from(cells));
            let eigenvalue = 4.0 * (angle.sin() / dz).powi(2);
            let field = 0.5 / mu0 - ms + 2.0 * exchange / (mu0 * ms) * eigenvalue;
            let expected = 221100.0 * field;
            let actual = mode["omega_re_rad_s"].as_f64().unwrap();
            assert!(
                (actual / expected - 1.0).abs() < 1.0e-9,
                "mode {index}: {actual} rad/s vs {expected}",
            );
        }
    }

    #[test]
    fn fdm_multilayer_interrupt_publishes_accepted_update_before_stop() {
        let interrupt_requested = std::sync::atomic::AtomicBool::new(true);
        let mut published_updates = Vec::new();
        let mut on_step = |update| {
            published_updates.push(update);
            StepAction::Pause
        };

        let action = live_step_action_with_interrupt(
            17_u8,
            &mut on_step,
            Some(&interrupt_requested),
        );

        assert_eq!(published_updates, vec![17_u8]);
        assert_eq!(action, StepAction::Stop);

        let mut on_step = |_| StepAction::Pause;
        assert_eq!(
            live_step_action_with_interrupt(23_u8, &mut on_step, None),
            StepAction::Pause,
        );
    }

    #[test]
    fn eigen_progress_keeps_residual_separate_from_physical_field() {
        let update = fem_eigen_progress_update(
            fem_eigen::FemEigenProgress {
                phase: "solving_native_frequency_window_base",
                solver_kind: "slepc_multi_shift_invert_production_cpu_dense",
                residual: Some(2.5e-7),
                ..Default::default()
            },
            None,
        );
        let progress = match update
            .stats
            .solver_progress
            .as_ref()
            .expect("typed progress channel")
        {
            fullmag_quantities::SolverProgress::FemEigen { metrics } => metrics,
        };
        assert_eq!(update.stats.kind, fullmag_quantities::StepDataKind::SolverProgress);
        assert!(update.stats.per_object_scalars.is_empty());
        assert_eq!(progress["residual"], 2.5e-7);
        assert_eq!(
            progress["solver_kind:slepc_multi_shift_invert_production_cpu_dense"],
            1.0
        );
        assert_eq!(
            progress["phase_kind:solving_native_frequency_window_base"],
            1.0
        );
        assert_eq!(update.stats.max_h_eff, 0.0);
        assert!(!update.scalar_row_due);

        let v2 = update.to_v2();
        assert!(v2.validate().is_ok());
        assert_eq!(v2.diagnostics.kind, fullmag_quantities::StepDataKind::SolverProgress);
        assert_eq!(v2.scalars.kind, fullmag_quantities::StepDataKind::SolverProgress);
        assert!(v2.diagnostics.solver_progress.is_some());
        assert!(v2.scalars.per_object_scalars.is_empty());
        assert_eq!(v2.scalars.scalar_value("max_h_eff"), None);
    }

    #[test]
    fn eigen_progress_keeps_ksp_norm_diagnostic_and_separate_from_eps_and_subwindow() {
        let update = fem_eigen_progress_update(
            fem_eigen::FemEigenProgress {
                phase: "solving_native_frequency_window_base",
                iteration: Some(17),
                max_iterations: Some(300),
                current_subwindow: Some(23),
                total_subwindows: Some(50),
                linear_solve: Some(crate::fem::eigen_progress::FemEigenLinearProgress {
                    linear_iteration: 12,
                    max_linear_iterations: Some(256),
                    linear_residual_norm: Some(4.5e-8),
                    linear_solver_role: "poisson",
                    linear_ksp_type: Some("gmres"),
                }),
                ..Default::default()
            },
            None,
        );
        let progress = match update
            .stats
            .solver_progress
            .as_ref()
            .expect("typed progress channel")
        {
            fullmag_quantities::SolverProgress::FemEigen { metrics } => metrics,
        };
        assert_eq!(update.stats.kind, fullmag_quantities::StepDataKind::SolverProgress);
        assert!(update.stats.per_object_scalars.is_empty());

        assert_eq!(progress["iteration"], 17.0);
        assert_eq!(progress["max_iterations"], 300.0);
        assert_eq!(progress["current_subwindow"], 23.0);
        assert_eq!(progress["total_subwindows"], 50.0);
        assert_eq!(progress["linear_iteration"], 12.0);
        assert_eq!(progress["linear_residual_norm"], 4.5e-8);
        assert_eq!(progress["linear_solver_role:poisson"], 1.0);
        assert_eq!(progress["linear_ksp_type:gmres"], 1.0);
        assert_eq!(progress["max_linear_iterations"], 256.0);
        assert_eq!(progress["residual_source:ksp_norm"], 1.0);
        assert!(!progress.contains_key("residual"));
        assert_eq!(update.stats.max_h_eff, 0.0);
        assert!(!update.scalar_row_due);
    }

    use fullmag_ir::{
        CurrentModuleIR, CurrentTransportModelIR, ExchangeBoundaryCondition, ExecutionPrecision,
        FdmMaterialIR, GridDimensions, IntegratorChoice, MeshIR,
    };
    #[cfg(feature = "cuda")]
    use fullmag_ir::{FdmGridAssetIR, GeometryAssetsIR, GeometryEntryIR};
    use serde_json::json;
    use std::fs;
    #[cfg(not(feature = "fem-gpu"))]
    use std::sync::atomic::AtomicBool;
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::solver_runtime::selection::{
        FemSelectionEnvGuard, FEM_SELECTION_ENV_LOCK as ENV_LOCK,
    };

    fn relaxation_study(
        algorithm: fullmag_ir::RelaxationAlgorithmIR,
    ) -> fullmag_ir::StudyIR {
        let problem = fullmag_ir::ProblemIR::bootstrap_example();
        fullmag_ir::StudyIR::Relaxation {
            algorithm,
            dynamics: None,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1.0e-4),
                energy_tolerance_j: None,
                max_steps: Some(10),
                max_relaxation_time_s: None,
            },
            sampling: problem.study.sampling().clone(),
            mechanics: None,
        }
    }

    #[test]
    fn mixed_v2_relaxation_policy_accepts_each_canonical_bounded_algorithm() {
        for algorithm in [
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            fullmag_ir::RelaxationAlgorithmIR::NonlinearCg,
            fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
        ] {
            let study = relaxation_study(algorithm);
            assert!(
                mixed_v2_relaxation_matches_plan(&study, Some(algorithm)),
                "canonical bounded algorithm must match the resolved FEM relaxation"
            );
        }
    }

    #[test]
    fn mixed_v2_relaxation_policy_rejects_mismatch_tpi_and_time_evolution() {
        let study = relaxation_study(fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb);
        assert!(!mixed_v2_relaxation_matches_plan(
            &study,
            Some(fullmag_ir::RelaxationAlgorithmIR::NonlinearCg)
        ));
        assert!(!mixed_v2_relaxation_matches_plan(&study, None));

        let tpi = relaxation_study(fullmag_ir::RelaxationAlgorithmIR::TangentPlaneImplicit);
        assert!(!mixed_v2_relaxation_matches_plan(
            &tpi,
            Some(fullmag_ir::RelaxationAlgorithmIR::TangentPlaneImplicit)
        ));

        let bootstrap = fullmag_ir::ProblemIR::bootstrap_example();
        let time_evolution = fullmag_ir::StudyIR::TimeEvolution {
            dynamics: fullmag_ir::DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "rk45".to_string(),
                fixed_timestep: Some(1.0e-18),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: bootstrap.study.sampling().clone(),
            mechanics: None,
        };
        assert!(!mixed_v2_relaxation_matches_plan(
            &time_evolution,
            Some(fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb)
        ));
    }

    #[test]
    fn antenna_inspection_cannot_enter_magnetic_run_before_artifact_writes() {
        let source = include_str!("lib.rs");
        for function in [
            "fn run_planned_problem_with_artifact_context(",
            "fn run_planned_problem_with_callback_artifact_context(",
            "fn run_planned_problem_with_live_preview_artifact_context(",
        ] {
            let body = source.split(function).nth(1).expect("runner entrypoint");
            let before_pipeline = body
                .split("let mut artifact_pipeline")
                .next()
                .expect("entrypoint body");
            assert!(
                before_pipeline.contains("require_magnetic_execution_plan(plan)?;"),
                "{function} must refuse antenna plans before creating artifacts"
            );
        }
        let guard = source
            .split("fn require_magnetic_execution_plan(")
            .nth(1)
            .expect("magnetic plan guard")
            .split("fn run_planned_problem_with_artifact_context(")
            .next()
            .unwrap();
        assert!(guard.contains("BackendPlanIR::AntennaExternalLeadInspection(_)"));
        assert!(guard.contains("return Err(antenna_plan_requires_dedicated_inspection());"));
    }

    #[test]
    fn antenna_inspection_does_not_advertise_generic_magnetic_quantity_providers() {
        let source = include_str!("lib.rs");
        let capabilities = source
            .split("pub fn resolve_planned_runtime_capabilities(")
            .nth(1)
            .expect("capability resolver")
            .split("BackendPlanIR::Fdm(fdm)")
            .next()
            .unwrap();
        assert!(capabilities.contains("BackendPlanIR::AntennaExternalLeadInspection(inspection)"));
        for field in [
            "supported_terms: Vec::new()",
            "supported_demag_realizations: Vec::new()",
            "preview_quantities: Vec::new()",
            "snapshot_quantities: Vec::new()",
            "scalar_outputs: Vec::new()",
            "resolved_quantity_registry: None",
        ] {
            assert!(
                capabilities.contains(field),
                "missing nonmagnetic contract: {field}"
            );
        }
    }

    #[test]
    fn managed_fdm_gpu_override_is_the_effective_request_without_erasing_authored_cpu_intent() {
        let _guard = ENV_LOCK.lock().expect("lock FDM execution environment");
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            json!({"device": "cpu", "source": "problem_ir"}),
        );

        unsafe {
            std::env::set_var("FULLMAG_FDM_EXECUTION", "gpu");
        }
        let effective = dispatch::requested_registry_device_for_fdm(&problem);
        unsafe {
            std::env::remove_var("FULLMAG_FDM_EXECUTION");
        }

        assert_eq!(
            problem.problem_meta.runtime_metadata["runtime_selection"]["device"],
            "cpu"
        );
        assert_eq!(effective, "gpu");
    }

    #[test]
    fn scoped_fdm_state_copies_the_predecessor_outside_the_authored_region() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.object_regions.push(serde_json::from_value(serde_json::json!({
            "region_id": "strip:changed", "owner_object": "strip", "name": "changed",
            "shape": {"kind": "box", "size": [80e-9, 20e-9, 6e-9], "center": [0.0, 0.0, 0.0]},
            "texture_override": {"initial_magnetization": {"kind": "uniform", "value": [0.0, 1.0, 0.0]}},
        })).unwrap());
        let plan = fullmag_plan::plan(&problem).expect("region texture plans on FDM");
        let layout = study_magnetization_layout_for_plan(&plan).unwrap();
        let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else { panic!("expected FDM") };
        let source_m = [0.0, 0.0, -1.0];
        let predecessor = vec![source_m; fdm.initial_magnetization.len()];
        let scope = fullmag_ir::RegionRefIR {
            object_id: "strip".into(), region_id: Some("strip:changed".into()),
        };

        let bound = materialize_study_magnetization_input_with_overlay(
            &plan, &layout, &predecessor, Some((&problem, &[scope.clone()])),
        ).unwrap();
        let BackendPlanIR::Fdm(bound) = bound.backend_plan else { panic!("expected FDM") };
        assert!(fdm.region_mask.contains(&0));
        assert!(fdm.region_mask.contains(&1));
        for (&region, &value) in fdm.region_mask.iter().zip(&bound.initial_magnetization) {
            assert_eq!(value, if region == 1 { [0.0, 1.0, 0.0] } else { source_m });
        }

        let mut foreign_layout = layout;
        foreign_layout["grid_fingerprint"] = serde_json::json!("foreign");
        assert!(materialize_study_magnetization_input_with_overlay(
            &plan, &foreign_layout, &predecessor, Some((&problem, &[scope])),
        ).is_err());
    }

    #[test]
    fn resolved_fdm_capabilities_advertise_only_plan_active_field_quantities() {
        let problem = ProblemIR::bootstrap_example();
        let plan = fullmag_plan::plan(&problem).expect("bootstrap FDM plan should resolve");
        let capabilities = resolve_planned_runtime_capabilities(&problem, &plan)
            .expect("bootstrap FDM capabilities should resolve");

        assert!(capabilities.preview_quantities.iter().any(|id| id == "m"));
        assert!(capabilities
            .preview_quantities
            .iter()
            .any(|id| id == "H_ex"));
        assert!(!capabilities
            .preview_quantities
            .iter()
            .any(|id| id == "H_ext"));
        assert!(!capabilities
            .preview_quantities
            .iter()
            .any(|id| id == "H_demag"));

        let mut zeeman_problem = problem;
        zeeman_problem
            .energy_terms
            .push(fullmag_ir::EnergyTermIR::Zeeman {
                b: [0.0, 0.0, 1.0e-3],
            });
        let zeeman_plan =
            fullmag_plan::plan(&zeeman_problem).expect("FDM plan with Zeeman field should resolve");
        let zeeman_capabilities =
            resolve_planned_runtime_capabilities(&zeeman_problem, &zeeman_plan)
                .expect("FDM Zeeman capabilities should resolve");

        assert!(zeeman_capabilities
            .preview_quantities
            .iter()
            .any(|id| id == "H_ext"));
    }

    #[test]
    fn fdm_auto_integrator_provenance_round_trips_for_cpu_and_cuda_execution_records() {
        let mut problem = ProblemIR::bootstrap_example();
        let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut problem.study else {
            panic!("bootstrap problem must be a time-evolution study");
        };
        *dynamics.integrator_mut() = "auto".to_string();
        let plan = fullmag_plan::plan(&problem).expect("auto integrator should plan");

        for engine in ["cpu_reference", "cuda_fdm"] {
            let mut provenance = ExecutionProvenance {
                execution_engine: engine.to_string(),
                precision: "double".to_string(),
                ..Default::default()
            };
            attach_plan_integrator_resolution_to_provenance(&mut provenance, &plan);
            let round_trip: ExecutionProvenance = serde_json::from_str(
                &serde_json::to_string(&provenance).expect("provenance serializes"),
            )
            .expect("provenance deserializes");
            assert_eq!(round_trip.requested_integrator.as_deref(), Some("auto"));
            assert_eq!(round_trip.resolved_integrator.as_deref(), Some("rk45"));
        }
    }

    #[test]
    fn runner_requires_typed_physics_graph_provenance_for_graph_bearing_plans() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.physics_graph = Some(json!({
            "schema_version": "physics_graph.v1",
            "scene_revision": 7,
            "modules": [{
                "id": "current:film",
                "kind": "current_transport",
                "applies_to": [{"kind": "object", "object_id": "film"}],
                "solve_domain": [{"object_id": "film"}],
                "depends_on": [],
                "activation": "active",
                "authored_state": "authored",
                "capability": "semantic_only",
                "source_path": "/current_modules/0",
                "family_payload": {}
            }],
            "edges": []
        }));
        let mut plan = fullmag_plan::plan(&problem).expect("graph-bearing plan");
        assert!(require_physics_graph_runtime_provenance(&problem, &plan).is_ok());
        plan.provenance.physics_graph = None;
        let error = require_physics_graph_runtime_provenance(&problem, &plan)
            .expect_err("runner must reject a graph plan without typed provenance");
        assert!(error.message.contains("physics_graph runtime provenance"));

        let mut plan = fullmag_plan::plan(&problem).expect("graph-bearing plan");
        plan.provenance
            .physics_graph
            .as_mut()
            .expect("typed graph provenance")
            .graph_sha256 = "0".repeat(64);
        let error = require_physics_graph_runtime_provenance(&problem, &plan)
            .expect_err("runner must reject a stale graph digest");
        assert!(error.message.contains("graph_sha256"));
    }

    fn resolved_auto_sampling_problem() -> (ProblemIR, fullmag_ir::ExecutionPlanIR) {
        let mut problem = ProblemIR::bootstrap_example();
        problem
            .problem_meta
            .runtime_metadata
            .insert("active_stage_id".into(), json!("excite"));
        problem.problem_meta.runtime_metadata.insert(
            "study_pipeline".into(),
            json!({
                "version": "study_pipeline.v1",
                "nodes": [{"id": "excite", "enabled": true}]
            }),
        );
        let sample_period_s = 1.0 / 13.0e9;
        problem.study.sampling_mut().table_autosave = Some(fullmag_ir::TableAutosaveIR {
            kind: "table_autosave".into(),
            table_id: "default".into(),
            sample_period_s: None,
            sample_period_policy: Some(fullmag_ir::SamplingPeriodPolicyIR::AutoSincCutoff {
                nyquist_guard_factor: fullmag_ir::AUTO_SINC_NYQUIST_GUARD_FACTOR,
            }),
            resolved_sample_period_s: Some(sample_period_s),
            every_steps: None,
            quantities: vec!["t".into(), "my".into()],
            expressions: Vec::new(),
        });
        problem.study.sampling_mut().outputs = vec![OutputIR::FieldResolvedAuto {
            name: "m".into(),
            every_seconds: sample_period_s,
            requested_policy: fullmag_ir::SamplingPeriodPolicyIR::AutoSincCutoff {
                nyquist_guard_factor: fullmag_ir::AUTO_SINC_NYQUIST_GUARD_FACTOR,
            },
        }];
        problem.field_drives = vec![fullmag_ir::RegionalFieldDriveIR {
            id: "k0-sinc-antenna".into(),
            name: "K0 sinc antenna".into(),
            kind: fullmag_ir::FieldDriveKindIR::Regional,
            enabled: true,
            target: fullmag_ir::FieldTargetIR::Global {},
            amplitude_b_t: 1.0e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: fullmag_ir::FieldSpatialProfileIR::Uniform {},
            waveform: fullmag_ir::TimeDependenceIR::SincPulse {
                cutoff_hz: 5.0e9,
                t0: 50.0e-12,
                amplitude: 1.0,
            },
            time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
            activation: fullmag_ir::DriveActivationIR::StageIds {
                stage_ids: vec!["excite".into()],
            },
            migration: None,
        }];
        let resolution = fullmag_plan::SamplingResolutionIR {
            schema_version: fullmag_plan::SAMPLING_RESOLUTION_SCHEMA_VERSION.to_string(),
            requested_policy: fullmag_ir::SamplingPeriodPolicyIR::AutoSincCutoff {
                nyquist_guard_factor: fullmag_ir::AUTO_SINC_NYQUIST_GUARD_FACTOR,
            },
            sample_period_s,
            maximum_cutoff_hz: 5.0e9,
            nyquist_guard_factor: fullmag_ir::AUTO_SINC_NYQUIST_GUARD_FACTOR,
            target_nyquist_hz: 6.5e9,
            sampling_frequency_hz: 13.0e9,
            source_drive_ids: vec!["k0-sinc-antenna".into()],
            target_stage_id: "excite".into(),
        };
        problem.problem_meta.runtime_metadata.insert(
            "sampling_resolution".into(),
            serde_json::to_value(resolution).expect("resolution should serialize"),
        );
        let plan = fullmag_plan::plan(&problem).expect("resolved automatic sampling should plan");
        (problem, plan)
    }

    #[test]
    fn runtime_sampling_accepts_canonical_resolution_and_explicit_legacy() {
        let (problem, plan) = resolved_auto_sampling_problem();
        require_resolved_runtime_sampling(&problem, &plan)
            .expect("canonical automatic resolution should dispatch");

        let explicit = ProblemIR::bootstrap_example();
        let explicit_plan =
            fullmag_plan::plan(&explicit).expect("explicit legacy problem should plan");
        require_resolved_runtime_sampling(&explicit, &explicit_plan)
            .expect("explicit legacy sampling should not require automatic provenance");
    }

    #[test]
    fn runtime_sampling_rejects_missing_or_invalid_automatic_provenance() {
        let (problem, plan) = resolved_auto_sampling_problem();

        let mut missing = problem.clone();
        missing
            .problem_meta
            .runtime_metadata
            .remove("sampling_resolution");
        assert!(require_resolved_runtime_sampling(&missing, &plan)
            .expect_err("resolved automatic table without provenance must fail")
            .message
            .contains("sampling_resolution"));

        let invalid_cases = [
            ("schema_version", json!("sampling_resolution.v0")),
            ("sample_period_s", json!(1.0e-12)),
            ("maximum_cutoff_hz", json!(0.0)),
            ("nyquist_guard_factor", json!(1.2)),
            ("target_nyquist_hz", json!(6.4e9)),
            ("sampling_frequency_hz", json!(12.0e9)),
            ("source_drive_ids", json!([])),
            ("target_stage_id", json!("other")),
        ];
        for (field, invalid_value) in invalid_cases {
            let mut invalid = problem.clone();
            invalid
                .problem_meta
                .runtime_metadata
                .get_mut("sampling_resolution")
                .and_then(serde_json::Value::as_object_mut)
                .expect("resolution metadata should be an object")
                .insert(field.to_string(), invalid_value);
            let error = require_resolved_runtime_sampling(&invalid, &plan)
                .expect_err("malformed automatic sampling provenance must fail");
            assert!(
                error.message.contains(field),
                "expected {field} in validation error, got {}",
                error.message
            );
        }
    }

    #[test]
    fn runtime_sampling_rejects_output_only_auto_without_provenance_or_with_wrong_cadence() {
        let (mut problem, plan) = resolved_auto_sampling_problem();
        problem.study.sampling_mut().table_autosave = None;
        problem
            .problem_meta
            .runtime_metadata
            .remove("sampling_resolution");
        let error = require_resolved_runtime_sampling(&problem, &plan)
            .expect_err("output-only resolved auto must retain provenance");
        assert!(error.message.contains("sampling_resolution"));

        let (mut problem, mut plan_with_wrong_cadence) = resolved_auto_sampling_problem();
        problem.study.sampling_mut().table_autosave = None;
        let OutputIR::FieldResolvedAuto { every_seconds, .. } =
            &mut plan_with_wrong_cadence.output_plan.outputs[0]
        else {
            panic!("planner must preserve the resolved-auto marker");
        };
        *every_seconds *= 2.0;
        let error = require_resolved_runtime_sampling(&problem, &plan_with_wrong_cadence)
            .expect_err("every resolved-auto output cadence must match provenance");
        assert!(error.message.contains("output cadence"));
    }

    #[test]
    fn runtime_sampling_rejects_forged_missing_extra_and_stale_sinc_sources() {
        for source_ids in [
            Vec::<String>::new(),
            vec!["forged".into()],
            vec!["k0-sinc-antenna".into(), "extra".into()],
        ] {
            let (mut problem, plan) = resolved_auto_sampling_problem();
            problem
                .problem_meta
                .runtime_metadata
                .get_mut("sampling_resolution")
                .and_then(serde_json::Value::as_object_mut)
                .expect("sampling resolution metadata")
                .insert("source_drive_ids".into(), json!(source_ids));
            let error = require_resolved_runtime_sampling(&problem, &plan)
                .expect_err("source IDs must exactly match active sinc drives");
            assert!(error.message.contains("source_drive_ids"));
        }

        let (mut stale, plan) = resolved_auto_sampling_problem();
        let fullmag_ir::TimeDependenceIR::SincPulse { cutoff_hz, .. } =
            &mut stale.field_drives[0].waveform
        else {
            panic!("fixture drive must be sinc");
        };
        *cutoff_hz = 4.0e9;
        let error = require_resolved_runtime_sampling(&stale, &plan)
            .expect_err("stale cutoff provenance must be rejected");
        assert!(error.message.contains("maximum_cutoff_hz"));

        let (mut inactive, plan) = resolved_auto_sampling_problem();
        inactive.field_drives[0].enabled = false;
        let error = require_resolved_runtime_sampling(&inactive, &plan)
            .expect_err("a disabled provenance source must be rejected");
        assert!(error.message.contains("active sinc source"));
    }

    #[test]
    fn every_public_planned_execution_path_calls_the_runtime_sampling_guard() {
        let lib_source = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs"))
            .expect("read lib.rs");
        assert_eq!(
            lib_source
                .split("#[cfg(test)]\nmod tests")
                .next()
                .expect("lib.rs should contain production code")
                .matches("require_resolved_runtime_sampling(problem, plan)?;")
                .count(),
            9,
            "all nine public planned runner entry points must fail closed before dispatch"
        );
        let interactive_source = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/interactive/runtime.rs"
        ))
        .expect("read interactive runtime");
        assert!(
            interactive_source
                .contains("crate::require_resolved_runtime_sampling(problem, plan)?;"),
            "direct InteractiveRuntime::execute_planned_streaming calls must fail closed"
        );
    }

    #[test]
    fn interactive_streaming_promotes_table_autosave_to_runtime_scalar_schedule() {
        let lib_source = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs"))
            .expect("read lib.rs");
        let production = lib_source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("lib.rs should contain production code");
        assert_eq!(
            production
                .matches(
                    "let runtime_outputs = runtime_outputs_with_table_autosave(problem, &plan);"
                )
                .count(),
            2,
            "interactive FDM and FEM streaming must promote table autosave to a scalar runtime schedule"
        );
        let interactive_runtime_source = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/interactive/runtime.rs"
        ))
        .expect("read unified interactive runtime");
        assert!(
            interactive_runtime_source.contains(
                "let runtime_outputs = crate::runtime_outputs_with_table_autosave(problem, plan);"
            ) && interactive_runtime_source.contains("let mut runtime_plan = plan.clone();")
                && interactive_runtime_source
                    .contains("runtime_plan.output_plan.outputs = runtime_outputs;"),
            "unified interactive streaming must promote table autosave before backend dispatch"
        );
    }

    fn fem_frequency_response_validation_problem(
        frequencies_hz: Vec<f64>,
    ) -> fullmag_ir::ProblemIR {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        problem.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: None,
            fem: Some(fullmag_ir::FemHintsIR {
                p2_formulation: None,
                geometry_order: None,
                gpu_bb_preconditioner: None,
                order: 1,
                hmax: 2e-9,
                mesh: Some("meshes/unit_tet.msh".to_string()),
                demag_solver_policy: None,
            }),
            hybrid: None,
        });
        problem.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: Vec::new(),
            fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
                geometry_name: "strip".to_string(),
                mesh_source: Some("meshes/unit_tet.msh".to_string()),
                mesh: Some(fullmag_ir::MeshIR {
                    quadratic_geometry: None,
                    mesh_name: "strip".to_string(),
                    nodes: vec![
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0],
                        [0.0, 0.0, 1.0],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                    element_markers: vec![1],
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                    boundary_markers: vec![1],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
            }],
            fem_domain_mesh_asset: None,
        });
        problem.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        problem.study = fullmag_ir::StudyIR::FrequencyResponse {
            dynamics: problem.study.dynamics().clone(),
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
                include_demag: false,
            },
            equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
            k_sampling: Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            }),
            normalization: fullmag_ir::FrequencyResponseNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Include,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
            excitation: fullmag_ir::FrequencyExcitationIR {
                field_au_per_m: [0.0, 0.0, 1.0],
                phase_rad: 0.0,
                spatial_profile: None,
            },
            frequencies_hz: fullmag_ir::FrequencySweepIR {
                values_hz: frequencies_hz,
            },
            solver_policy: None,
            sampling: fullmag_ir::SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![fullmag_ir::OutputIR::FrequencyResponseOutput {
                    observable: fullmag_ir::FrequencyResponseOutputIR::SusceptibilityTensor,
                }],
            },
            include_mechanics: false,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
        };
        problem
    }

    fn fem_frequency_response_air_support_problem() -> fullmag_ir::ProblemIR {
        let mut problem = fem_frequency_response_validation_problem(vec![1.0e9]);
        problem.air_box_policy = Some(fullmag_ir::AirBoxPolicyIR {
            boundary_marker: Some(99),
            ..Default::default()
        });
        problem.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: Vec::new(),
            fem_mesh_assets: Vec::new(),
            fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    quadratic_geometry: None,
                    mesh_name: "frequency-response-air-support".into(),
                    nodes: vec![
                        [0.0, 0.0, 0.0],
                        [1.0e-9, 0.0, 0.0],
                        [0.0, 1.0e-9, 0.0],
                        [0.0, 0.0, 1.0e-9],
                        [-2.0e-9, -2.0e-9, -2.0e-9],
                        [2.0e-9, -2.0e-9, -2.0e-9],
                        [-2.0e-9, 2.0e-9, -2.0e-9],
                        [-2.0e-9, -2.0e-9, 2.0e-9],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![
                        [0, 1, 2, 3],
                        [4, 5, 6, 7],
                    ]),
                    element_markers: vec![1, 0],
                    // Typed MFEM boundaries cover every one-owner face, including air.
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
                        [1, 2, 3], [0, 3, 2], [0, 1, 3], [0, 2, 1],
                        [5, 6, 7], [4, 7, 6], [4, 5, 7], [4, 6, 5],
                    ]),
                    boundary_markers: vec![1, 1, 1, 1, 99, 99, 99, 99],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
                region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "strip".into(),
                    marker: 1,
                }],
                object_region_markers: Vec::new(),
                build_report: None,
            }),
        });
        problem
    }

    pub(crate) fn fem_frequency_response_plan_and_input_layout(
    ) -> (fullmag_ir::ExecutionPlanIR, serde_json::Value) {
        let plan = fullmag_plan::plan(&fem_frequency_response_air_support_problem())
            .expect("provided FEM frequency-response fixture should plan");
        let layout = study_magnetization_layout_for_plan(&plan)
            .expect("FMR M0 must have a canonical FEM H1/P1 input layout");
        (plan, layout)
    }

    fn unit_fem_frequency_response_m0(layout: &serde_json::Value) -> Vec<[f64; 3]> {
        layout["field_semantics"]["active_node_mask"]
            .as_array()
            .expect("canonical FEM support mask")
            .iter()
            .enumerate()
            .map(|(index, active)| {
                if !active.as_bool().expect("boolean support") {
                    return [0.0; 3];
                }
                match index % 4 {
                    0 => [1.0 + 2.0e-9, 0.0, 0.0],
                    1 => [0.0, 1.0 - 2.0e-9, 0.0],
                    2 => [0.0, 0.0, 1.0],
                    _ => [-1.0, 0.0, 0.0],
                }
            })
            .collect()
    }

    #[test]
    fn fem_frequency_response_materializes_exact_canonical_m0_without_changing_output_layout() {
        let problem = fem_frequency_response_air_support_problem();
        let plan = fullmag_plan::plan(&problem)
            .expect("provided FEM frequency-response fixture should plan");
        let original_plan = plan.clone();
        let BackendPlanIR::FemFrequencyResponse(response) = &plan.backend_plan else {
            panic!("fixture must resolve to a FEM frequency-response plan");
        };
        let node_count = response.mesh.nodes.len();
        assert_eq!(response.equilibrium_magnetization.len(), node_count);

        let input_layout = study_magnetization_layout_for_plan(&plan)
            .expect("FMR M0 must have a canonical FEM H1/P1 input layout");
        assert_eq!(input_layout["backend"], "fem");
        assert_eq!(input_layout["n_nodes"].as_u64(), Some(node_count as u64));
        assert_eq!(
            input_layout["field_semantics"]["active_node_mask"],
            json!([true, true, true, true, false, false, false, false])
        );
        let mut time_domain_problem = problem.clone();
        let mut dynamics = time_domain_problem.study.dynamics().clone();
        let fullmag_ir::DynamicsIR::Llg { fixed_timestep, .. } = &mut dynamics else {
            panic!("time-domain fixture should carry LLG dynamics");
        };
        *fixed_timestep = Some(1.0e-16);
        let mut sampling = time_domain_problem.study.sampling().clone();
        sampling.outputs.clear();
        time_domain_problem.study = fullmag_ir::StudyIR::TimeEvolution { dynamics, sampling, mechanics: None };
        let time_domain_plan = fullmag_plan::plan(&time_domain_problem)
            .expect("matching time-domain FEM fixture should plan");
        assert_eq!(
            input_layout,
            study_magnetization_layout_for_plan(&time_domain_plan)
                .expect("time-domain FEM M layout")
        );
        let output_layout = artifacts::field_layout(&plan);
        assert_eq!(output_layout["backend"], "fem_frequency_response");
        assert_ne!(input_layout, output_layout);

        let active_mask = input_layout["field_semantics"]["active_node_mask"]
            .as_array()
            .expect("canonical FEM support mask");
        let values = active_mask
            .iter()
            .enumerate()
            .map(|(index, active)| {
                if active.as_bool().expect("boolean support") {
                    match index % 4 {
                        0 => [1.0 + 2.0e-9, 0.0, 0.0],
                        1 => [0.0, 1.0 - 2.0e-9, 0.0],
                        2 => [0.0, 0.0, 1.0],
                        _ => [-1.0, 0.0, 0.0],
                    }
                } else {
                    [0.0; 3]
                }
            })
            .collect::<Vec<_>>();
        let materialized = materialize_study_magnetization_input(&plan, &input_layout, &values)
            .expect("valid provided M0 binds to the accepted FR equilibrium input");
        assert_eq!(plan, original_plan, "input plan must remain immutable");
        let BackendPlanIR::FemFrequencyResponse(materialized_response) = &materialized.backend_plan
        else {
            panic!("materialization must preserve the FR plan variant");
        };
        for (actual, expected) in materialized_response
            .equilibrium_magnetization
            .iter()
            .flatten()
            .zip(values.iter().flatten())
        {
            assert_eq!(actual.to_bits(), expected.to_bits());
        }

        let mut same_count_other_mesh = input_layout.clone();
        same_count_other_mesh["topology_fingerprint"] = json!(format!("sha256:{}", "f".repeat(64)));
        assert_eq!(same_count_other_mesh["n_nodes"], node_count);
        assert!(materialize_study_magnetization_input(&plan, &same_count_other_mesh, &values)
            .is_err());

        let mut nonzero_air = values.clone();
        nonzero_air[4] = [0.0, 0.0, 1.0];
        assert!(materialize_study_magnetization_input(&plan, &input_layout, &nonzero_air)
            .is_err());

        let mut wrong_support = input_layout.clone();
        wrong_support["field_semantics"]["active_node_mask"][4] = json!(true);
        assert!(materialize_study_magnetization_input(&plan, &wrong_support, &values).is_err());

        assert!(materialize_study_magnetization_input(
            &plan,
            &input_layout,
            &values[..values.len() - 1],
        )
        .is_err());

        let mut unsupported_p3 = plan.clone();
        let BackendPlanIR::FemFrequencyResponse(response) = &mut unsupported_p3.backend_plan else {
            unreachable!("fixture must retain the FR plan variant");
        };
        response.fe_order = 3;
        assert!(study_magnetization_layout_for_plan(&unsupported_p3).is_err());

        let mut unmaterialized_artifact = plan.clone();
        let BackendPlanIR::FemFrequencyResponse(response) = &mut unmaterialized_artifact.backend_plan
        else {
            unreachable!("fixture must retain the FR plan variant");
        };
        response.equilibrium = fullmag_ir::EquilibriumSourceIR::Artifact {
            path: "equilibrium/unloaded.json".into(),
        };
        assert!(study_magnetization_layout_for_plan(&unmaterialized_artifact).is_err());
    }

    #[cfg(any(feature = "fem-native", feature = "fem-gpu"))]
    #[test]
    fn curved_rf_handoff_rejects_moved_support_with_the_same_dof_map() {
        for order in [1, 2] {
            let (mut plan, linear) = fem_frequency_response_plan_and_input_layout();
            let BackendPlanIR::FemFrequencyResponse(response) = &mut plan.backend_plan else {
                unreachable!();
            };
            response.fe_order = order;
            response.enable_demag = true;
            response.operator.include_demag = true;
            response.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
            response.external_field = Some([0.1, 0., 0.]);
            let mesh = &mut response.mesh;
            let mut edges = Vec::new();
            for cell in mesh.require_tet4_elements().unwrap() {
                for (i, j) in fullmag_ir::MeshIR::TET4_EDGE_VERTICES {
                    edges.push([cell[i].min(cell[j]), cell[i].max(cell[j])]);
                }
            }
            edges.sort_unstable();
            edges.dedup();
            let mut points_m: Vec<_> = edges.iter().map(|&[a, b]| {
                std::array::from_fn(|j| 0.5 * (mesh.nodes[a as usize][j] + mesh.nodes[b as usize][j]))
            }).collect();
            points_m[0][0] += 1e-11;
            mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR { edges, points_m });
            let mut values = unit_fem_frequency_response_m0(&linear);
            if order == 2 {
                let space = p2_magnetization_space(mesh).unwrap();
                // Use a non-interpolated edge coefficient for an actual handoff.
                values = space.expand_initial(&[[1., 0., 0.]; 8]).unwrap();
                values[space.edge_dofs[0][0] as usize] = [0., 1., 0.];
            }
            response.equilibrium_magnetization.clone_from(&values);
            let source = study_magnetization_layout_for_plan(&plan).unwrap();
            let accepted = materialize_study_magnetization_input(&plan, &source, &values).unwrap();
            let BackendPlanIR::FemFrequencyResponse(accepted) = accepted.backend_plan else {
                unreachable!();
            };
            assert_eq!(accepted.equilibrium_magnetization, values);
            let BackendPlanIR::FemFrequencyResponse(response) = &mut plan.backend_plan else {
                unreachable!();
            };
            response.mesh.quadratic_geometry.as_mut().unwrap().points_m[0][0] += 1e-11;
            let moved = study_magnetization_layout_for_plan(&plan).unwrap();
            assert_eq!(source["n_nodes"], moved["n_nodes"]);
            assert_eq!(source["p2_magnetization"], moved["p2_magnetization"]);
            assert_ne!(source["topology_fingerprint"], moved["topology_fingerprint"]);
            assert!(materialize_study_magnetization_input(&plan, &source, &values).is_err());
        }
    }

    #[cfg(any(feature = "fem-native", feature = "fem-gpu"))]
    #[test]
    fn p2_magnetization_handoff_preserves_edge_coefficients_and_rejects_incompatible_maps() {
        let mut problem = fem_frequency_response_air_support_problem();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(), json!({"device":"cpu","precision":"double"}),
        );
        problem.backend_policy.discretization_hints.as_mut().unwrap().fem.as_mut().unwrap().order = 2;
        problem.magnets[0].initial_magnetization =
            Some(fullmag_ir::InitialMagnetizationIR::Uniform { value: [1., 0., 0.] });
        let plan = fullmag_plan::plan(&problem).unwrap();
        let BackendPlanIR::FemFrequencyResponse(response) = &plan.backend_plan else {
            unreachable!();
        };
        problem.study = fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            dynamics: None,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1e-4), energy_tolerance_j: None,
                max_steps: Some(100), max_relaxation_time_s: None,
            },
            sampling: fullmag_ir::SamplingIR {
                outputs: vec![], table_autosave: None, stage_autosave: None,
            },
            mechanics: None,
        };
        let static_plan = fullmag_plan::plan(&problem).unwrap();
        let space = p2_magnetization_space(&response.mesh).unwrap();
        let mut values = space.expand_initial(&vec![[1., 0., 0.]; 8]).unwrap();
        let edge = space.edge_dofs[0][0] as usize;
        values[edge] = [0., 1., 0.];
        let layout = study_magnetization_layout_for_plan(&plan).unwrap();
        assert_eq!(layout["n_nodes"], 20);
        assert_eq!(layout["geometry_node_count"], 8);
        assert!(layout.get("field_semantics").is_none());
        assert_eq!(study_magnetization_layout_for_plan(&static_plan).unwrap(), layout);
        let output = artifacts::field_layout(&plan);
        assert_eq!(output["backend"], "fem_frequency_response");
        assert_eq!(output["p2_magnetization"], layout["p2_magnetization"]);
        assert_eq!(output["n_magnetic_nodes"], 10);
        let restart = materialize_study_magnetization_input(&static_plan, &layout, &values).unwrap();
        let BackendPlanIR::Fem(restart) = restart.backend_plan else { unreachable!() };
        assert_eq!(restart.initial_magnetization, values);
        let flattened = values.iter().flatten().copied().collect::<Vec<_>>();
        let identity = PreparedStateIdentity {
            run_id: "r".into(), task_id: "t".into(), step_id: "s".into(),
            preparation_id: "prep".into(), plan_fingerprint: "plan".into(),
            magnetization_values_sha256: crate::types::live_preview_values_sha256(&flattened),
        };
        let prepared = materialize_prepared_observables(&PreparedMaterializationRequest {
            plan: &static_plan, problem: &problem, identity: &identity,
            lane: AcceptedMaterializationLane::FemCpu, values: &values, layout: &layout,
            requested_quantity_ids: &[fullmag_quantities::QuantityId::HEx],
        }).unwrap();
        assert_eq!(prepared.fields[0].values.len(), 3 * values.len());
        assert_eq!(prepared.fields[0].layout, layout);
        let materialized = materialize_study_magnetization_input(&plan, &layout, &values).unwrap();
        let BackendPlanIR::FemFrequencyResponse(response) = materialized.backend_plan else {
            unreachable!();
        };
        assert_eq!(response.equilibrium_magnetization, values);
        assert!(materialize_study_magnetization_input(&plan, &layout, &values[..8]).is_err());
        let mut invalid = layout.clone();
        invalid["p2_magnetization"]["map_sha256"] = json!("wrong");
        assert!(materialize_study_magnetization_input(&plan, &invalid, &values).is_err());
        values[space.edge_dofs[1][0] as usize] = [1., 0., 0.];
        assert!(materialize_study_magnetization_input(&plan, &layout, &values).is_err());
    }

    #[test]
    fn fem_frequency_response_rejects_zero_m0_on_magnetic_support() {
        let (plan, layout) = fem_frequency_response_plan_and_input_layout();
        let mut values = unit_fem_frequency_response_m0(&layout);
        values[0] = [0.0; 3];
        assert!(materialize_study_magnetization_input(&plan, &layout, &values).is_err());
    }

    #[test]
    fn fem_frequency_response_rejects_tiny_m0_below_native_compaction_threshold() {
        let (plan, layout) = fem_frequency_response_plan_and_input_layout();
        let mut values = unit_fem_frequency_response_m0(&layout);
        values[1] = [1.0e-13, 0.0, 0.0];
        assert!(materialize_study_magnetization_input(&plan, &layout, &values).is_err());
    }

    #[test]
    fn fem_frequency_response_rejects_nonunit_m0_outside_native_preflight_tolerance() {
        let (plan, layout) = fem_frequency_response_plan_and_input_layout();
        let mut values = unit_fem_frequency_response_m0(&layout);
        values[2] = [0.5, 0.0, 0.0];
        assert!(materialize_study_magnetization_input(&plan, &layout, &values).is_err());
    }

    fn topology_guard_frequency_plan_mut(
        plan: &mut fullmag_ir::ExecutionPlanIR,
    ) -> &mut fullmag_ir::FemFrequencyResponsePlanIR {
        let BackendPlanIR::FemFrequencyResponse(fem) = &mut plan.backend_plan else {
            panic!("topology guard fixture must produce a FEM frequency-response plan");
        };
        fem
    }

    fn certified_mixed_topology_guard_fixture(
    ) -> (fullmag_ir::ProblemIR, fullmag_ir::ExecutionPlanIR) {
        let mut problem = fem_frequency_response_validation_problem(vec![1.0e9]);
        problem
            .problem_meta
            .runtime_metadata
            .insert("runtime_selection".to_string(), json!({"device": "cpu"}));
        let mut plan = fullmag_plan::plan(&problem)
            .expect("tetrahedral FEM frequency-response fixture should plan");
        let golden: serde_json::Value = serde_json::from_str(include_str!(
            "../../fullmag-ir/tests/fixtures/mixed_layer_topology_certificate_v1_python_golden.json"
        ))
        .expect("mixed topology golden fixture should be valid JSON");
        let mesh: fullmag_ir::MeshIR = serde_json::from_value(golden["mesh"].clone())
            .expect("mixed topology golden mesh should deserialize");
        let certificate: fullmag_ir::MixedLayerTopologyCertificateV1IR =
            serde_json::from_value(golden["certificate"].clone())
                .expect("mixed topology golden certificate should deserialize");
        let fingerprint = mesh.topology_fingerprint_v6();
        assert_eq!(certificate.topology_fingerprint, fingerprint);
        fullmag_ir::validate_mixed_layer_topology_certificate_against_mesh(&mesh, &certificate)
            .expect("mixed topology golden certificate should bind to its mesh");

        let fem = topology_guard_frequency_plan_mut(&mut plan);
        let mut report: fullmag_ir::FemSharedDomainBuildReportIR = serde_json::from_value(json!({
            "build_mode": "shared_domain",
            "fallbacks_triggered": [],
            "degraded": false,
            "mixed_layer_topology_certificate": certificate,
        }))
        .expect("minimal shared-domain report should deserialize");
        report.mixed_topology_provenance = Some(fullmag_ir::FemMixedTopologyProvenanceIR {
            requested_topology: fullmag_ir::FemMeshTopologyFamilyIR::MixedP1,
            resolved_topology: fullmag_ir::FemMeshTopologyFamilyIR::MixedP1,
            accepted_certificate_fingerprint: fingerprint,
            requested_device: fullmag_ir::ExecutionDevice::Cpu,
            precision: fem.precision,
            capability_status: fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented,
        });
        fem.mesh = mesh;
        fem.mesh_build_report = Some(report);
        (problem, plan)
    }

    fn certified_mixed_relaxation_guard_fixture_for_layers_and_device(
        layer_count: u32,
        requested_device: fullmag_ir::ExecutionDevice,
    ) -> (fullmag_ir::ProblemIR, fullmag_ir::ExecutionPlanIR) {
        let device = match requested_device {
            fullmag_ir::ExecutionDevice::Cpu => "cpu",
            fullmag_ir::ExecutionDevice::Gpu => "gpu",
            _ => panic!("mixed runtime fixture requires explicit CPU or GPU"),
        };
        let mut problem = fem_session_runtime_problem();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            json!({"device": device, "precision": "double"}),
        );
        let mut plan =
            fullmag_plan::plan(&problem).expect("tetrahedral FEM runtime fixture should plan");
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Demag {
                realization: fullmag_ir::RequestedFemDemagIR::PoissonRobin,
            },
        ];
        problem.study = fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            dynamics: None,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1.0e-4),
                energy_tolerance_j: None,
                max_steps: Some(16),
                max_relaxation_time_s: None,
            },
            sampling: problem.study.sampling().clone(),
            mechanics: None,
        };
        let golden: serde_json::Value = serde_json::from_str(match layer_count {
            1 => include_str!(
                "../../fullmag-ir/tests/fixtures/mixed_layer_topology_certificate_v1_python_golden.json"
            ),
            2 => include_str!(
                "../../fullmag-ir/tests/fixtures/mixed_layer_topology_certificate_v1_layers_2_python_golden.json"
            ),
            3 => include_str!(
                "../../fullmag-ir/tests/fixtures/mixed_layer_topology_certificate_v1_layers_3_python_golden.json"
            ),
            4 => include_str!(
                "../../fullmag-ir/tests/fixtures/mixed_layer_topology_certificate_v1_layers_4_python_golden.json"
            ),
            _ => panic!("mixed runtime fixture exists only for layer counts 1 through 4"),
        })
        .expect("mixed topology golden fixture should be valid JSON");
        let mesh: fullmag_ir::MeshIR = serde_json::from_value(golden["mesh"].clone())
            .expect("mixed topology golden mesh should deserialize");
        let certificate: fullmag_ir::MixedLayerTopologyCertificateV1IR =
            serde_json::from_value(golden["certificate"].clone())
                .expect("mixed topology golden certificate should deserialize");
        let fingerprint = mesh
            .mixed_topology_fingerprint_for_version(&certificate.topology_fingerprint_version)
            .expect("mixed topology fingerprint version must be supported");
        let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
            panic!("relaxation topology guard fixture must produce a FEM plan");
        };
        fem.enable_demag = true;
        fem.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
        fem.relaxation = Some(fullmag_ir::RelaxationControlIR {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1.0e-4),
                energy_tolerance_j: None,
                max_steps: Some(16),
                max_relaxation_time_s: None,
            },
        });
        fem.mfem_device_string = Some(device.to_string());
        fem.mesh = mesh;
        fem.initial_magnetization = vec![[1.0, 0.0, 0.0]; fem.mesh.nodes.len()];
        let mut report: fullmag_ir::FemSharedDomainBuildReportIR = serde_json::from_value(json!({
            "build_mode": "shared_domain",
            "fallbacks_triggered": [],
            "degraded": false,
            "mixed_layer_topology_certificate": certificate,
        }))
        .expect("minimal shared-domain report should deserialize");
        report.mixed_topology_provenance = Some(fullmag_ir::FemMixedTopologyProvenanceIR {
            requested_topology: fullmag_ir::FemMeshTopologyFamilyIR::MixedP1,
            resolved_topology: fullmag_ir::FemMeshTopologyFamilyIR::MixedP1,
            accepted_certificate_fingerprint: fingerprint,
            requested_device,
            precision: fem.precision,
            capability_status: fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented,
        });
        fem.mesh_build_report = Some(report);
        (problem, plan)
    }

    fn certified_mixed_cpu_relaxation_guard_fixture_for_layers(
        layer_count: u32,
    ) -> (fullmag_ir::ProblemIR, fullmag_ir::ExecutionPlanIR) {
        certified_mixed_relaxation_guard_fixture_for_layers_and_device(
            layer_count,
            fullmag_ir::ExecutionDevice::Cpu,
        )
    }

    fn certified_mixed_cpu_relaxation_guard_fixture(
    ) -> (fullmag_ir::ProblemIR, fullmag_ir::ExecutionPlanIR) {
        certified_mixed_cpu_relaxation_guard_fixture_for_layers(1)
    }

    #[test]
    fn standalone_fem_producer_identity_is_allocated_before_execution_and_preserves_caller() {
        let (problem, plan) = certified_mixed_cpu_relaxation_guard_fixture();
        let first = bind_fem_execution_stage_identity(&problem, &plan).expect("first execution");
        let second = bind_fem_execution_stage_identity(&problem, &plan).expect("second execution");
        let first_id = fem::eigen_equilibrium_contract::FemRelaxationProducerStageIdentity::from_problem(first.as_ref())
            .expect("bound producer identity");
        let second_id = fem::eigen_equilibrium_contract::FemRelaxationProducerStageIdentity::from_problem(second.as_ref())
            .expect("second producer identity");
        assert_ne!(first_id.run_id, second_id.run_id);
        assert_eq!(first_id.stage_id, "stage-001");
        assert_eq!(first_id.stage_kind, "relaxation");
        assert!(!problem.problem_meta.runtime_metadata.contains_key("producer_run_id"));
        let preserved = bind_fem_execution_stage_identity(first.as_ref(), &plan).expect("explicit identity");
        assert!(matches!(preserved, std::borrow::Cow::Borrowed(_)));
        assert_eq!(
            fem::eigen_equilibrium_contract::FemRelaxationProducerStageIdentity::from_problem(preserved.as_ref()),
            Some(first_id),
        );
    }

    #[test]
    fn standalone_fem_producer_identity_rejects_partial_or_invalid_caller_metadata() {
        let (problem, plan) = certified_mixed_cpu_relaxation_guard_fixture();
        for invalid in [
            json!({"producer_run_id": "source-run"}),
            json!({"producer_run_id": "source-run", "producer_stage_id": "stage-001", "producer_stage_kind": null}),
            json!({"producer_run_id": " ", "producer_stage_id": "stage-001", "producer_stage_kind": "relaxation"}),
        ] {
            let mut candidate = problem.clone();
            for (key, value) in invalid.as_object().expect("metadata object") {
                candidate.problem_meta.runtime_metadata.insert(key.clone(), value.clone());
            }
            let error = bind_fem_execution_stage_identity(&candidate, &plan).expect_err("invalid producer metadata");
            assert_eq!(error.message, "fem_producer_stage_identity_incomplete_or_invalid");
        }
        let fdm_problem = ProblemIR::bootstrap_example();
        let fdm_plan = fullmag_plan::plan(&fdm_problem).expect("FDM plan");
        assert!(matches!(
            bind_fem_execution_stage_identity(&fdm_problem, &fdm_plan).expect("unrelated lane"),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    fn topology_guard_error(
        problem: &fullmag_ir::ProblemIR,
        plan: &fullmag_ir::ExecutionPlanIR,
    ) -> String {
        require_supported_fem_topology(problem, plan)
            .expect_err("fixture must be rejected before FEM backend startup")
            .message
    }

    #[test]
    fn fem_topology_guard_rejects_mixed_metadata_on_tetrahedral_plan() {
        let (problem, mixed_plan) = certified_mixed_topology_guard_fixture();
        let mixed_report = match &mixed_plan.backend_plan {
            BackendPlanIR::FemFrequencyResponse(fem) => fem
                .mesh_build_report
                .clone()
                .expect("mixed fixture should carry a build report"),
            _ => unreachable!(),
        };
        let mut tetrahedral_plan = fullmag_plan::plan(&problem)
            .expect("tetrahedral FEM frequency-response fixture should plan");
        topology_guard_frequency_plan_mut(&mut tetrahedral_plan).mesh_build_report =
            Some(mixed_report);

        assert_eq!(
            topology_guard_error(&problem, &tetrahedral_plan),
            "fem_mixed_p1_runtime_metadata_without_mixed_topology: mixed certificate/provenance cannot be attached to a tetrahedral plan"
        );
    }

    #[test]
    fn fem_topology_guard_requires_report_certificate_and_provenance() {
        let (problem, mut missing_report) = certified_mixed_topology_guard_fixture();
        topology_guard_frequency_plan_mut(&mut missing_report).mesh_build_report = None;
        assert_eq!(
            topology_guard_error(&problem, &missing_report),
            "fem_mixed_p1_runtime_certificate_required: shared-domain build report is missing; fallback=none"
        );

        let (_, mut missing_certificate) = certified_mixed_topology_guard_fixture();
        topology_guard_frequency_plan_mut(&mut missing_certificate)
            .mesh_build_report
            .as_mut()
            .expect("mixed fixture should carry a build report")
            .mixed_layer_topology_certificate = None;
        assert_eq!(
            topology_guard_error(&problem, &missing_certificate),
            "fem_mixed_p1_runtime_certificate_required: accepted topology certificate is missing; fallback=none"
        );

        let (_, mut missing_provenance) = certified_mixed_topology_guard_fixture();
        topology_guard_frequency_plan_mut(&mut missing_provenance)
            .mesh_build_report
            .as_mut()
            .expect("mixed fixture should carry a build report")
            .mixed_topology_provenance = None;
        assert_eq!(
            topology_guard_error(&problem, &missing_provenance),
            "fem_mixed_p1_runtime_provenance_required: accepted certificate identity is not bound to the plan; fallback=none"
        );
    }

    #[test]
    fn fem_topology_guard_rejects_valid_certificate_when_build_report_is_degraded() {
        for case in ["report_fallback", "degraded"] {
            let (problem, mut plan) = certified_mixed_cpu_relaxation_guard_fixture();
            let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
                unreachable!()
            };
            let report = fem
                .mesh_build_report
                .as_mut()
                .expect("mixed fixture must carry a build report");
            match case {
                "report_fallback" => {
                    report.fallbacks_triggered =
                        Some(vec!["mesh_size_field_simplified".to_string()]);
                }
                "degraded" => report.degraded = true,
                _ => unreachable!(),
            }
            let certificate = report
                .mixed_layer_topology_certificate
                .as_ref()
                .expect("mixed fixture must retain a valid certificate");
            fullmag_ir::validate_mixed_layer_topology_certificate_against_mesh(
                &fem.mesh,
                certificate,
            )
            .expect("the regression must isolate enclosing build-report state");

            let error = require_supported_fem_topology(&problem, &plan)
                .expect_err("runner must reject a degraded mixed build report");
            assert!(
                error
                    .message
                    .contains("fem_mixed_p1_runtime_build_report_rejected"),
                "case={case}: {}",
                error.message
            );
        }
    }

    #[test]
    fn fem_topology_guard_rejects_stale_certificate_and_provenance_bindings() {
        let (problem, mut stale_certificate) = certified_mixed_topology_guard_fixture();
        topology_guard_frequency_plan_mut(&mut stale_certificate)
            .mesh_build_report
            .as_mut()
            .expect("mixed fixture should carry a build report")
            .mixed_layer_topology_certificate
            .as_mut()
            .expect("mixed fixture should carry a certificate")
            .topology_fingerprint = "0".repeat(64);
        let certificate_error = topology_guard_error(&problem, &stale_certificate);
        assert!(
            certificate_error.starts_with(
                "fem_mixed_p1_runtime_certificate_stale: certificate=0000000000000000000000000000000000000000000000000000000000000000 mesh="
            ),
            "{certificate_error}"
        );
        assert!(certificate_error.ends_with("; fallback=none"));

        let (_, mut stale_fingerprint) = certified_mixed_topology_guard_fixture();
        topology_guard_frequency_plan_mut(&mut stale_fingerprint)
            .mesh_build_report
            .as_mut()
            .expect("mixed fixture should carry a build report")
            .mixed_topology_provenance
            .as_mut()
            .expect("mixed fixture should carry provenance")
            .accepted_certificate_fingerprint = "0".repeat(64);
        assert_eq!(
            topology_guard_error(&problem, &stale_fingerprint),
            "fem_mixed_p1_runtime_provenance_stale: plan provenance does not match the exact mesh fingerprint/topology/precision; fallback=none"
        );

        let (_, mut stale_precision) = certified_mixed_topology_guard_fixture();
        topology_guard_frequency_plan_mut(&mut stale_precision)
            .mesh_build_report
            .as_mut()
            .expect("mixed fixture should carry a build report")
            .mixed_topology_provenance
            .as_mut()
            .expect("mixed fixture should carry provenance")
            .precision = fullmag_ir::ExecutionPrecision::Single;
        assert_eq!(
            topology_guard_error(&problem, &stale_precision),
            "fem_mixed_p1_runtime_provenance_stale: plan provenance does not match the exact mesh fingerprint/topology/precision; fallback=none"
        );

        let (_, mut stale_device) = certified_mixed_topology_guard_fixture();
        topology_guard_frequency_plan_mut(&mut stale_device)
            .mesh_build_report
            .as_mut()
            .expect("mixed fixture should carry a build report")
            .mixed_topology_provenance
            .as_mut()
            .expect("mixed fixture should carry provenance")
            .requested_device = fullmag_ir::ExecutionDevice::Gpu;
        assert_eq!(
            topology_guard_error(&problem, &stale_device),
            "fem_mixed_p1_runtime_provenance_stale: authored/managed device metadata does not match plan-bound effective device; fallback=none"
        );

        for status in [
            fullmag_ir::FemMixedTopologyCapabilityStatusIR::Unsupported,
            fullmag_ir::FemMixedTopologyCapabilityStatusIR::SourceVisible,
            fullmag_ir::FemMixedTopologyCapabilityStatusIR::ProductionExecutable,
            fullmag_ir::FemMixedTopologyCapabilityStatusIR::Validated,
        ] {
            let (_, mut promoted) = certified_mixed_topology_guard_fixture();
            topology_guard_frequency_plan_mut(&mut promoted)
                .mesh_build_report
                .as_mut()
                .expect("mixed fixture should carry a build report")
                .mixed_topology_provenance
                .as_mut()
                .expect("mixed fixture should carry provenance")
                .capability_status = status;
            assert_eq!(
                topology_guard_error(&problem, &promoted),
                "fem_mixed_p1_runtime_provenance_stale: capability status must be implemented until managed public runtime proof exists; fallback=none"
            );
        }
    }

    #[test]
    fn fem_topology_guard_rejects_hex8_as_unsupported_typed_topology() {
        let (problem, mut plan) = certified_mixed_topology_guard_fixture();
        topology_guard_frequency_plan_mut(&mut plan)
            .mesh
            .cells
            .types = vec![fullmag_ir::FemCellTypeIR::Hex8];

        assert_eq!(
            topology_guard_error(&problem, &plan),
            "fem_typed_topology_unsupported_before_backend: cells=[Hex8]; facets=[Tri3, Quad4]; study=fem_frequency_response; fallback=none"
        );
    }

    #[test]
    fn fem_topology_guard_rejects_empty_typed_topology() {
        let (problem, mut plan) = certified_mixed_topology_guard_fixture();
        let fem = topology_guard_frequency_plan_mut(&mut plan);
        fem.mesh.cells.types.clear();
        fem.mesh.facets.types.clear();

        let error = topology_guard_error(&problem, &plan);
        assert!(
            error.starts_with("fem_typed_topology_unsupported_before_backend:"),
            "{error}"
        );
    }

    #[test]
    fn fem_topology_guard_fully_bound_mixed_frequency_plan_reaches_scope_rejection() {
        let (problem, plan) = certified_mixed_topology_guard_fixture();

        let expected = "fem_mixed_p1_runtime_scope_rejected: study=fem_frequency_response; requested_device=cpu; precision=Double; required=explicit_cpu_or_gpu+strict+double+P1+exchange+poisson_robin_or_dirichlet+relaxation_PG_BB_NCG_LLG_overdamped_or_time_evolution_heun_rk4_rk23_rk45+regional_field_drive_supported_by_time_evolution; failed_predicates=[fem_relaxation_plan_missing,demag_count_not_one,study_not_relaxation_or_time_evolution]; fallback=none";
        let actual = topology_guard_error(&problem, &plan);
        assert_eq!(actual, expected);
        for false_plan_predicate in [
            "fem_fe_order_not_p1",
            "fem_precision_not_double",
            "fem_exchange_disabled",
            "fem_demag_disabled",
            "fem_demag_realization_not_poisson_robin_or_dirichlet",
            "fem_relaxation_algorithm_unsupported",
        ] {
            assert!(
                !actual.contains(false_plan_predicate),
                "unexpected {false_plan_predicate}: {actual}"
            );
        }
        assert_eq!(
            resolve_planned_runtime_engine(&problem, &plan)
                .expect_err("engine resolution must reject mixed topology")
                .message,
            expected
        );
        assert_eq!(
            resolve_planned_runtime_capabilities(&problem, &plan)
                .expect_err("capability resolution must reject mixed topology")
                .message,
            expected
        );
        assert_eq!(
            create_planned_interactive_runtime(&problem, &plan, None)
                .err()
                .expect("interactive startup must reject mixed topology")
                .message,
            expected
        );

        let mut stale_problem = problem.clone();
        stale_problem.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Single;
        assert_eq!(
            topology_guard_error(&stale_problem, &plan),
            "fem_mixed_p1_runtime_provenance_stale: plan provenance does not match the exact mesh fingerprint/topology/precision; fallback=none"
        );
    }

    #[test]
    fn fem_topology_guard_accepts_bound_cpu_and_gpu_exact_layer_matrix() {
        for requested_device in [
            fullmag_ir::ExecutionDevice::Cpu,
            fullmag_ir::ExecutionDevice::Gpu,
        ] {
            for layer_count in [1, 2, 3] {
                let (problem, plan) =
                    certified_mixed_relaxation_guard_fixture_for_layers_and_device(
                        layer_count,
                        requested_device,
                    );
                let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
                    panic!("mixed relaxation fixture must produce a FEM plan");
                };
                let certificate = fem
                    .mesh_build_report
                    .as_ref()
                    .and_then(|report| report.mixed_layer_topology_certificate.as_ref())
                    .expect("multi-layer runtime fixture must carry a certificate");
                assert_eq!(certificate.requested_layer_count, layer_count);
                assert_eq!(certificate.realized_layer_count, layer_count);
                assert_eq!(
                    fem.mesh
                        .cells
                        .types
                        .iter()
                        .filter(|family| **family == fullmag_ir::FemCellTypeIR::Prism6)
                        .count(),
                    2 * layer_count as usize,
                    "fixture must exercise genuinely stacked magnetic prisms",
                );
                require_supported_fem_topology(&problem, &plan).unwrap_or_else(|error| {
                    panic!(
                        "bound {requested_device:?} exact layer {layer_count} mixed P1 relaxation must cross the guard: {error:?}"
                    )
                });
            }
        }
    }

    #[test]
    fn fem_topology_guard_accepts_nodal_and_cubic_anisotropy_on_cpu_and_gpu() {
        for requested_device in [
            fullmag_ir::ExecutionDevice::Cpu,
            fullmag_ir::ExecutionDevice::Gpu,
        ] {
            let (mut problem, mut plan) =
                certified_mixed_relaxation_guard_fixture_for_layers_and_device(1, requested_device);
            let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
                panic!("mixed relaxation fixture must produce a FEM plan");
            };
            let node_count = fem.mesh.nodes.len();
            problem.materials[0].uniaxial_anisotropy = Some(1.0e5);
            problem.materials[0].uniaxial_anisotropy_k2 = Some(2.0e4);
            problem.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);
            problem.materials[0].ku_field = Some(vec![1.0e5; node_count]);
            problem.materials[0].ku2_field = Some(vec![2.0e4; node_count]);
            problem.materials[0].cubic_anisotropy_kc1 = Some(3.0e4);
            problem.materials[0].cubic_anisotropy_kc2 = Some(4.0e3);
            problem.materials[0].cubic_anisotropy_kc3 = Some(5.0e2);
            problem.materials[0].cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
            problem.materials[0].cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]);
            problem.materials[0].kc1_field = Some(vec![3.0e4; node_count]);
            problem.materials[0].kc2_field = Some(vec![4.0e3; node_count]);
            problem.materials[0].kc3_field = Some(vec![5.0e2; node_count]);
            fem.material = problem.materials[0].clone();
            fem.anisotropy_axis_field = Some(vec![[0.0, 0.0, 1.0]; node_count]);

            require_supported_fem_topology(&problem, &plan).unwrap_or_else(|error| {
                panic!(
                    "mixed P1 {requested_device:?} nodal/cubic anisotropy must cross the runner guard: {error:?}"
                )
            });
        }
    }

    #[test]
    fn fem_topology_guard_accepts_cpu_and_gpu_dmi_on_mixed_p1() {
        for requested_device in [
            fullmag_ir::ExecutionDevice::Cpu,
            fullmag_ir::ExecutionDevice::Gpu,
        ] {
            let (mut problem, mut plan) =
                certified_mixed_relaxation_guard_fixture_for_layers_and_device(1, requested_device);
            problem.energy_terms.extend([
                fullmag_ir::EnergyTermIR::InterfacialDmi {
                    d: 2.0e-3,
                    interface_normal: None,
                    interface_normal_field: None,
                },
                fullmag_ir::EnergyTermIR::RotatedInterfacialDmi {
                    d: 1.5e-3,
                    object_ids: None,
                },
                fullmag_ir::EnergyTermIR::BulkDmi { d: 2.0e-3 },
            ]);
            let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
                panic!("mixed relaxation fixture must produce a FEM plan");
            };
            fem.interfacial_dmi = Some(2.0e-3);
            fem.rotated_interfacial_dmi = Some(1.5e-3);
            fem.bulk_dmi = Some(2.0e-3);
            require_supported_fem_topology(&problem, &plan).unwrap_or_else(|error| {
                panic!("mixed P1 {requested_device:?} DMI must cross the runner guard: {error:?}")
            });
        }
    }

    fn certified_pure_prism_relaxation_guard_fixture_for_layers_and_device(
        layer_count: u32,
        requested_device: fullmag_ir::ExecutionDevice,
    ) -> (fullmag_ir::ProblemIR, fullmag_ir::ExecutionPlanIR) {
        let device = match requested_device {
            fullmag_ir::ExecutionDevice::Cpu => "cpu",
            fullmag_ir::ExecutionDevice::Gpu => "gpu",
            _ => panic!("pure prism runtime fixture requires explicit CPU or GPU"),
        };
        let mut problem = fem_session_runtime_problem();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            json!({"device": device, "precision": "double"}),
        );
        let mut plan =
            fullmag_plan::plan(&problem).expect("tetrahedral FEM runtime fixture should plan");
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Demag {
                realization: fullmag_ir::RequestedFemDemagIR::PoissonRobin,
            },
        ];
        problem.study = fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            dynamics: None,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1.0e-4),
                energy_tolerance_j: None,
                max_steps: Some(16),
                max_relaxation_time_s: None,
            },
            sampling: problem.study.sampling().clone(),
            mechanics: None,
        };

        let base_xy = [
            [-1.0_f64, -1.0],
            [1.0, -1.0],
            [1.0, 1.0],
            [-1.0, 1.0],
            [-2.0, -2.0],
            [2.0, -2.0],
            [2.0, 2.0],
            [-2.0, 2.0],
        ];
        let mut z_planes = Vec::with_capacity(layer_count as usize + 3);
        z_planes.push(-2.0_f64);
        let mut magnetic_planes = Vec::with_capacity(layer_count as usize + 1);
        for k in 0..=layer_count {
            let z = -1.0 + 2.0 * (k as f64) / (layer_count as f64);
            magnetic_planes.push(z);
            z_planes.push(z);
        }
        z_planes.push(2.0_f64);

        let mut nodes = Vec::with_capacity(z_planes.len() * 8);
        for &z in &z_planes {
            for xy in &base_xy {
                nodes.push([xy[0], xy[1], z]);
            }
        }
        let inner_tris: [[u32; 3]; 2] = [[0, 1, 2], [0, 2, 3]];
        let outer_tris: [[u32; 3]; 8] = [
            [4, 5, 1],
            [4, 1, 0],
            [5, 6, 2],
            [5, 2, 1],
            [6, 7, 3],
            [6, 3, 2],
            [7, 4, 0],
            [7, 0, 3],
        ];
        let mut cell_types = Vec::new();
        let mut cell_offsets = vec![0u32];
        let mut cell_nodes = Vec::new();
        let mut cell_parts = Vec::new();
        let mut element_markers = Vec::new();
        let total_layers = layer_count as usize + 2;
        for layer in 0..total_layers {
            let lo = (layer * 8) as u32;
            let hi = ((layer + 1) * 8) as u32;
            let is_mag = layer >= 1 && layer <= layer_count as usize;
            for [a, b, c] in inner_tris {
                cell_types.push(fullmag_ir::FemCellTypeIR::Prism6);
                cell_nodes.extend([lo + a, lo + b, lo + c, hi + a, hi + b, hi + c]);
                cell_offsets.push(cell_nodes.len() as u32);
                cell_parts.push(if is_mag {
                    fullmag_ir::FemCellMeshPartIR::Magnetic
                } else {
                    fullmag_ir::FemCellMeshPartIR::FarAir
                });
                element_markers.push(if is_mag { 1 } else { 0 });
            }
            for [a, b, c] in outer_tris {
                cell_types.push(fullmag_ir::FemCellTypeIR::Prism6);
                cell_nodes.extend([lo + a, lo + b, lo + c, hi + a, hi + b, hi + c]);
                cell_offsets.push(cell_nodes.len() as u32);
                cell_parts.push(fullmag_ir::FemCellMeshPartIR::FarAir);
                element_markers.push(0);
            }
        }
        let mut facet_types = Vec::new();
        let mut facet_roles = Vec::new();
        let mut facet_offsets = vec![0u32];
        let mut facet_nodes = Vec::new();
        let mut boundary_markers = Vec::new();
        let mut push_facet = |role: fullmag_ir::FemFacetRoleIR, marker: u32, nodes: &[u32]| {
            facet_types.push(if nodes.len() == 3 {
                fullmag_ir::FemFacetTypeIR::Tri3
            } else {
                fullmag_ir::FemFacetTypeIR::Quad4
            });
            facet_roles.push(role);
            facet_nodes.extend_from_slice(nodes);
            facet_offsets.push(facet_nodes.len() as u32);
            boundary_markers.push(marker);
        };
        let top_off = (total_layers * 8) as u32;
        for [a, b, c] in inner_tris.iter().chain(outer_tris.iter()).copied() {
            push_facet(fullmag_ir::FemFacetRoleIR::Exterior, 3, &[a, c, b]);
            push_facet(
                fullmag_ir::FemFacetRoleIR::Exterior,
                3,
                &[top_off + a, top_off + b, top_off + c],
            );
        }
        for layer in 0..total_layers {
            let lo = (layer * 8) as u32;
            let hi = ((layer + 1) * 8) as u32;
            for [a, b] in [[4u32, 5], [5, 6], [6, 7], [7, 4]] {
                push_facet(
                    fullmag_ir::FemFacetRoleIR::Exterior,
                    3,
                    &[lo + a, lo + b, hi + b, hi + a],
                );
            }
        }
        let mag_bot_off = 8u32;
        let mag_top_off = ((layer_count as usize + 1) * 8) as u32;
        for [a, b, c] in inner_tris {
            push_facet(
                fullmag_ir::FemFacetRoleIR::MaterialInterface,
                2,
                &[mag_bot_off + a, mag_bot_off + b, mag_bot_off + c],
            );
            push_facet(
                fullmag_ir::FemFacetRoleIR::MaterialInterface,
                2,
                &[mag_top_off + a, mag_top_off + b, mag_top_off + c],
            );
        }
        for layer in 1..=layer_count as usize {
            let lo = (layer * 8) as u32;
            let hi = ((layer + 1) * 8) as u32;
            for [a, b] in [[0u32, 1], [1, 2], [2, 3], [3, 0]] {
                push_facet(
                    fullmag_ir::FemFacetRoleIR::MaterialInterface,
                    2,
                    &[lo + a, lo + b, hi + b, hi + a],
                );
            }
        }
        let cell_count = cell_types.len();
        let facet_count = facet_types.len();
        let mesh = fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: format!("pure-prism-runner-l{layer_count}"),
            nodes,
            cells: fullmag_ir::FemConnectivityIR {
                types: cell_types,
                offsets: cell_offsets,
                nodes: cell_nodes,
                global_ordinals: (0..cell_count as u64).collect(),
                mesh_parts: cell_parts,
            },
            element_markers,
            facets: fullmag_ir::FemFacetConnectivityIR {
                types: facet_types,
                roles: facet_roles,
                offsets: facet_offsets,
                nodes: facet_nodes,
                global_ordinals: (0..facet_count as u64).collect(),
            },
            boundary_markers,
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        let fingerprint = mesh
            .mixed_topology_fingerprint_v3()
            .expect("pure prism v3 fingerprint");
        let mag_cells = 2u64 * u64::from(layer_count);
        let air_cells = 20u64 + 8u64 * u64::from(layer_count);
        let jac_min = 1.0_f64.min(2.0 / f64::from(layer_count));
        let scaled_min = 1.0 / 10.0_f64.sqrt();
        let certificate = fullmag_ir::PurePrismTopologyCertificateV1IR {
            schema_version: "pure_prism_topology_certificate.v1".to_string(),
            certificate_status: "accepted".to_string(),
            requested_sweep_direction: "z".to_string(),
            resolved_sweep_direction: "z".to_string(),
            requested_layer_count: layer_count,
            realized_layer_count: layer_count,
            lower_air_layer_count: 1,
            upper_air_layer_count: 1,
            magnetic_plane_coordinates_m: magnetic_planes,
            plane_tolerance_m: 2.0e-8,
            interface_marker: 2,
            outer_boundary_marker: 3,
            magnetic_bounds_min_m: [-1.0, -1.0, -1.0],
            magnetic_bounds_max_m: [1.0, 1.0, 1.0],
            airbox_bounds_min_m: [-2.0, -2.0, -2.0],
            airbox_bounds_max_m: [2.0, 2.0, 2.0],
            magnetic_bounds_relative_error: 0.0,
            airbox_bounds_relative_error: 0.0,
            cell_family_counts_by_marker: std::collections::BTreeMap::from([
                (
                    "0".to_string(),
                    std::collections::BTreeMap::from([("prism6".to_string(), air_cells)]),
                ),
                (
                    "1".to_string(),
                    std::collections::BTreeMap::from([("prism6".to_string(), mag_cells)]),
                ),
            ]),
            cell_family_counts_by_part: std::collections::BTreeMap::from([
                (
                    "far_air".to_string(),
                    std::collections::BTreeMap::from([("prism6".to_string(), air_cells)]),
                ),
                (
                    "magnetic".to_string(),
                    std::collections::BTreeMap::from([("prism6".to_string(), mag_cells)]),
                ),
            ]),
            facet_family_counts_by_role_marker: std::collections::BTreeMap::from([
                (
                    "exterior:3".to_string(),
                    std::collections::BTreeMap::from([
                        ("quad4".to_string(), 4u64 * (u64::from(layer_count) + 2)),
                        ("tri3".to_string(), 20u64),
                    ]),
                ),
                (
                    "material_interface:2".to_string(),
                    std::collections::BTreeMap::from([
                        ("quad4".to_string(), 4u64 * u64::from(layer_count)),
                        ("tri3".to_string(), 4u64),
                    ]),
                ),
            ]),
            jacobian_minima_m3_by_family: std::collections::BTreeMap::from([(
                "prism6".to_string(),
                jac_min,
            )]),
            quality_metric: "mixed_topology_scaled_jacobian.v1".to_string(),
            scaled_jacobian_minima_by_family: std::collections::BTreeMap::from([(
                "prism6".to_string(),
                scaled_min,
            )]),
            scaled_jacobian_p05_by_family: std::collections::BTreeMap::from([(
                "prism6".to_string(),
                scaled_min,
            )]),
            magnetic_volume_m3: 8.0,
            expected_magnetic_volume_m3: 8.0,
            magnetic_relative_volume_error: 0.0,
            air_volume_m3: 56.0,
            shared_domain_volume_m3: 64.0,
            expected_shared_domain_volume_m3: 64.0,
            shared_domain_relative_volume_error: 0.0,
            marker_coverage_complete: true,
            nonconforming_face_count: 0,
            orphan_face_count: 0,
            nonmanifold_face_count: 0,
            coincident_interface_face_count: 0,
            topology_fingerprint_version: "v3".to_string(),
            topology_fingerprint: fingerprint.clone(),
            gmsh_version: "4.15.2".to_string(),
            strategy: "pure_prism_extruded_shared_domain".to_string(),
            effective_gmsh_thread_count: 1,
            deterministic_inputs: serde_json::from_value(json!({
                "algorithm_2d": 6,
                "element_order": 1,
                "gmsh_version": "4.15.2",
                "random_factor": 0.0,
                "thread_count": 1,
                "extrusion_stages": 3,
                "lateral_grading": "math_eval_distance_linear",
                "airbox_growth_rate": 1.9,
                "scaled_jacobian_p05_min": 0.1
            }))
            .unwrap(),
            fallbacks_triggered: Vec::new(),
        };
        let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
            panic!("pure prism runtime fixture must produce a FEM plan");
        };
        fem.enable_demag = true;
        fem.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
        fem.relaxation = Some(fullmag_ir::RelaxationControlIR {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1.0e-4),
                energy_tolerance_j: None,
                max_steps: Some(16),
                max_relaxation_time_s: None,
            },
        });
        fem.mfem_device_string = Some(device.to_string());
        fem.mesh = mesh;
        fem.initial_magnetization = vec![[1.0, 0.0, 0.0]; fem.mesh.nodes.len()];
        let mut report: fullmag_ir::FemSharedDomainBuildReportIR = serde_json::from_value(json!({
            "build_mode": "pure_prism_extruded_shared_domain",
            "fallbacks_triggered": [],
            "degraded": false,
            "pure_prism_topology_certificate": certificate,
        }))
        .expect("pure prism shared-domain report should deserialize");
        report.mixed_topology_provenance = Some(fullmag_ir::FemMixedTopologyProvenanceIR {
            requested_topology: fullmag_ir::FemMeshTopologyFamilyIR::PurePrismP2,
            resolved_topology: fullmag_ir::FemMeshTopologyFamilyIR::PurePrismP2,
            accepted_certificate_fingerprint: fingerprint,
            requested_device,
            precision: fem.precision,
            capability_status: fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented,
        });
        fem.mesh_build_report = Some(report);
        (problem, plan)
    }

    #[test]
    fn fem_topology_guard_accepts_pure_prism_p2_cpu_and_gpu_with_dmi_and_arbitrary_layers() {
        for requested_device in [
            fullmag_ir::ExecutionDevice::Cpu,
            fullmag_ir::ExecutionDevice::Gpu,
        ] {
            for layer_count in [1u32, 4u32] {
                let (mut problem, mut plan) =
                    certified_pure_prism_relaxation_guard_fixture_for_layers_and_device(
                        layer_count,
                        requested_device,
                    );
                problem.energy_terms.extend([
                    fullmag_ir::EnergyTermIR::InterfacialDmi {
                        d: 2.0e-3,
                        interface_normal: None,
                        interface_normal_field: None,
                    },
                    fullmag_ir::EnergyTermIR::RotatedInterfacialDmi {
                    d: 1.5e-3,
                    object_ids: None,
                },
                    fullmag_ir::EnergyTermIR::BulkDmi { d: 3.0e-3 },
                ]);
                let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
                    panic!("pure prism fixture must produce a FEM plan");
                };
                fem.interfacial_dmi = Some(2.0e-3);
                fem.rotated_interfacial_dmi = Some(1.5e-3);
                fem.bulk_dmi = Some(3.0e-3);
                require_supported_fem_topology(&problem, &plan).unwrap_or_else(|error| {
                    panic!(
                        "pure_prism_p2 {requested_device:?} L={layer_count} with DMI must pass runner guard: {error:?}"
                    )
                });
            }
        }
    }

    #[test]
    fn fem_topology_guard_rejects_pure_prism_p2_unqualified_or_stale_fail_closed() {
        // Stale v3 fingerprint must fail closed.
        let (problem, mut stale_plan) =
            certified_pure_prism_relaxation_guard_fixture_for_layers_and_device(
                2,
                fullmag_ir::ExecutionDevice::Gpu,
            );
        if let BackendPlanIR::Fem(fem) = &mut stale_plan.backend_plan {
            fem.mesh_build_report
                .as_mut()
                .unwrap()
                .pure_prism_topology_certificate
                .as_mut()
                .unwrap()
                .topology_fingerprint = format!("sha256:{}", "0".repeat(64));
        }
        let stale_err = topology_guard_error(&problem, &stale_plan);
        assert!(
            stale_err.contains("fem_pure_prism_p2_runtime_certificate_stale"),
            "{stale_err}"
        );
        assert!(stale_err.contains("fallback=none"), "{stale_err}");

        // Zhang-Li STT must fail closed on pure_prism_p2.
        let (mut stt_problem, stt_plan) =
            certified_pure_prism_relaxation_guard_fixture_for_layers_and_device(
                2,
                fullmag_ir::ExecutionDevice::Gpu,
            );
        stt_problem.current_density = Some([1.0e11, 0.0, 0.0]);
        stt_problem.stt_degree = Some(0.5);
        let stt_err = topology_guard_error(&stt_problem, &stt_plan);
        assert!(
            stt_err.contains("fem_pure_prism_p2_runtime_scope_rejected"),
            "{stt_err}"
        );
        assert!(stt_err.contains("current_density_present"), "{stt_err}");
        assert!(stt_err.contains("fallback=none"), "{stt_err}");

        // Mutual exclusivity: V1 + pure_prism on same report must fail closed.
        let (_, v1_plan) = certified_mixed_cpu_relaxation_guard_fixture();
        let v1_cert = match &v1_plan.backend_plan {
            BackendPlanIR::Fem(fem) => fem
                .mesh_build_report
                .as_ref()
                .and_then(|report| report.mixed_layer_topology_certificate.clone())
                .unwrap(),
            _ => unreachable!(),
        };
        let (comb_problem, mut comb_plan) =
            certified_pure_prism_relaxation_guard_fixture_for_layers_and_device(
                2,
                fullmag_ir::ExecutionDevice::Gpu,
            );
        if let BackendPlanIR::Fem(fem) = &mut comb_plan.backend_plan {
            fem.mesh_build_report
                .as_mut()
                .unwrap()
                .mixed_layer_topology_certificate = Some(v1_cert);
        }
        let comb_err = topology_guard_error(&comb_problem, &comb_plan);
        assert!(
            comb_err.contains("cannot be carried together"),
            "{comb_err}"
        );
        assert!(comb_err.contains("fallback=none"), "{comb_err}");
    }
    #[test]
    fn fem_topology_guard_rejects_correctly_bound_exact_four_layer_cpu_and_gpu() {
        for requested_device in [
            fullmag_ir::ExecutionDevice::Cpu,
            fullmag_ir::ExecutionDevice::Gpu,
        ] {
            let (problem, plan) =
                certified_mixed_relaxation_guard_fixture_for_layers_and_device(4, requested_device);
            let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
                panic!("mixed relaxation fixture must produce a FEM plan");
            };
            let certificate = fem
                .mesh_build_report
                .as_ref()
                .and_then(|report| report.mixed_layer_topology_certificate.as_ref())
                .expect("L=4 rejection fixture must carry a certificate");
            fullmag_ir::validate_mixed_layer_topology_certificate_against_mesh(
                &fem.mesh,
                certificate,
            )
            .expect("L=4 rejection fixture must be correctly certificate-bound");
            let expected = topology_guard_error(&problem, &plan);
            assert!(expected.contains("fem_mixed_p1_runtime_scope_rejected"));
            assert!(expected.contains("fallback=none"));
            assert_eq!(
                resolve_planned_runtime_engine(&problem, &plan)
                    .expect_err("L=4 must reject before backend engine resolution")
                    .message,
                expected,
            );
        }
    }

    #[test]
    fn fem_topology_guard_bound_strict_double_scope_rejects_unbound_or_unsupported_scope() {
        let (problem, plan) = certified_mixed_cpu_relaxation_guard_fixture();
        require_supported_fem_topology(&problem, &plan)
            .expect("bound CPU-double mixed P1 relaxation must cross the runner guard");

        let mut v3_plan = plan.clone();
        let BackendPlanIR::Fem(v3_fem) = &mut v3_plan.backend_plan else {
            unreachable!()
        };
        let v3_fingerprint = v3_fem.mesh.mixed_topology_fingerprint_v3().unwrap();
        let v3_report = v3_fem
            .mesh_build_report
            .as_mut()
            .expect("mixed fixture must carry a build report");
        let v3_certificate = v3_report
            .mixed_layer_topology_certificate
            .as_mut()
            .expect("mixed fixture must carry a certificate");
        v3_certificate.topology_fingerprint_version = "v3".to_string();
        v3_certificate.topology_fingerprint = v3_fingerprint.clone();
        v3_report
            .mixed_topology_provenance
            .as_mut()
            .expect("mixed fixture must carry provenance")
            .accepted_certificate_fingerprint = v3_fingerprint;
        require_supported_fem_topology(&problem, &v3_plan)
            .expect("bound v3 CPU-double mixed P1 relaxation must cross the runner guard");

        for case in [
            "device_provenance_mismatch",
            "single",
            "extended",
            "unsupported_time_integrator",
            "unsupported_status",
        ] {
            let mut rejected_problem = problem.clone();
            let mut rejected_plan = plan.clone();
            match case {
                "device_provenance_mismatch" => {
                    rejected_problem.problem_meta.runtime_metadata.insert(
                        "runtime_selection".to_string(),
                        json!({"device": "gpu", "precision": "double"}),
                    );
                }
                "single" => {
                    rejected_problem.backend_policy.execution_precision =
                        fullmag_ir::ExecutionPrecision::Single;
                }
                "extended" => {
                    rejected_problem.validation_profile.execution_mode =
                        fullmag_ir::ExecutionMode::Extended;
                }
                "unsupported_time_integrator" => {
                    let bootstrap = fullmag_ir::ProblemIR::bootstrap_example();
                    rejected_problem.study = bootstrap.study;
                    let BackendPlanIR::Fem(fem) = &mut rejected_plan.backend_plan else {
                        unreachable!()
                    };
                    fem.relaxation = None;
                    fem.integrator = Some(IntegratorChoice::Abm3);
                }
                "unsupported_status" => {
                    let BackendPlanIR::Fem(fem) = &mut rejected_plan.backend_plan else {
                        unreachable!()
                    };
                    fem.mesh_build_report
                        .as_mut()
                        .and_then(|report| report.mixed_topology_provenance.as_mut())
                        .expect("fixture carries mixed provenance")
                        .capability_status =
                        fullmag_ir::FemMixedTopologyCapabilityStatusIR::Unsupported;
                }
                _ => unreachable!(),
            }
            let error = require_supported_fem_topology(&rejected_problem, &rejected_plan)
                .expect_err("runner must fail closed outside the qualified mixed P1 tuple");
            if case == "device_provenance_mismatch" {
                assert_eq!(
                    error.message,
                    "fem_mixed_p1_runtime_provenance_stale: authored/managed device metadata does not match plan-bound effective device; fallback=none"
                );
            }
            if case == "unsupported_time_integrator" {
                assert!(
                    error
                        .message
                        .contains("study_time_evolution_integrator_unsupported"),
                    "case={case}: {}",
                    error.message
                );
            }
            assert!(
                error
                    .message
                    .contains("fem_mixed_p1_runtime_scope_rejected")
                    || error
                        .message
                        .contains("fem_mixed_p1_runtime_provenance_stale"),
                "case={case}: {}",
                error.message
            );
            assert!(
                error.message.contains("fallback=none"),
                "case={case}: {}",
                error.message
            );
        }
    }

    #[test]
    fn fem_topology_guard_accepts_auto_demag_resolved_to_poisson_robin() {
        let (mut problem, plan) = certified_mixed_cpu_relaxation_guard_fixture();
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Demag {
                realization: fullmag_ir::RequestedFemDemagIR::Auto,
            },
        ];

        require_supported_fem_topology(&problem, &plan).expect(
            "default demag=Auto must cross the mixed-P1 guard when the plan resolves Poisson Robin",
        );
    }

    #[test]
    fn fem_topology_guard_rejects_auto_demag_with_non_poisson_resolved_plan() {
        let (mut problem, mut plan) = certified_mixed_cpu_relaxation_guard_fixture();
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Demag {
                realization: fullmag_ir::RequestedFemDemagIR::Auto,
            },
        ];
        let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
            unreachable!()
        };
        fem.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler);

        let error = topology_guard_error(&problem, &plan);
        assert!(
            error.contains("fem_demag_realization_not_poisson_robin_or_dirichlet"),
            "{error}"
        );
        assert!(
            error.contains("demag_realization_not_poisson_robin_or_dirichlet"),
            "{error}"
        );
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn certified_mixed_cpu_planned_runtime_resolves_native_engine() {
        let _env_guard = ENV_LOCK.lock().expect("lock FEM execution environment");
        unsafe {
            std::env::remove_var("FULLMAG_FEM_EXECUTION");
        }
        let (problem, plan) = certified_mixed_cpu_relaxation_guard_fixture();

        let engine = resolve_planned_runtime_engine(&problem, &plan)
            .expect("certified mixed-P1 CPU plan should resolve a runtime engine");

        assert_eq!(engine.backend_family, "fem");
        assert_eq!(engine.engine_id, "fem_cpu_native");
        assert_eq!(engine.accelerator, "cpu");
    }

    #[test]
    fn fem_topology_guard_accepts_bound_gpu_double_relaxation_scope() {
        let (mut problem, mut plan) = certified_mixed_cpu_relaxation_guard_fixture();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            json!({"device": "gpu", "precision": "double"}),
        );
        let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
            unreachable!()
        };
        fem.mesh_build_report
            .as_mut()
            .and_then(|report| report.mixed_topology_provenance.as_mut())
            .expect("mixed fixture carries provenance")
            .requested_device = fullmag_ir::ExecutionDevice::Gpu;

        require_supported_fem_topology(&problem, &plan)
            .expect("bound GPU-double mixed P1 relaxation must cross the startup guard");
    }

    #[test]
    fn fem_topology_guard_accepts_bound_mixed_p1_time_evolution_with_regional_drive() {
        let (mut problem, mut plan) = certified_mixed_cpu_relaxation_guard_fixture();
        let sampling = problem.study.sampling().clone();
        problem.study = fullmag_ir::StudyIR::TimeEvolution {
            dynamics: fullmag_ir::DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "rk45".to_string(),
                fixed_timestep: None,
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling,
            mechanics: None,
        };
        let drive = fullmag_ir::RegionalFieldDriveIR {
            id: "pulse".to_string(),
            name: "Pulse".to_string(),
            kind: fullmag_ir::FieldDriveKindIR::Regional,
            enabled: true,
            target: fullmag_ir::FieldTargetIR::Global {},
            amplitude_b_t: 1.0e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: fullmag_ir::FieldSpatialProfileIR::Uniform {},
            waveform: fullmag_ir::TimeDependenceIR::SincPulse {
                cutoff_hz: 10.0e9,
                t0: 2.0e-9,
                amplitude: 1.0,
            },
            time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
            activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {},
            migration: None,
        };
        problem.field_drives = vec![drive.clone()];
        let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
            unreachable!()
        };
        fem.relaxation = None;
        fem.integrator = Some(IntegratorChoice::Rk45);
        fem.fixed_timestep = None;
        fem.field_drives = vec![drive];

        require_supported_fem_topology(&problem, &plan).expect(
            "bound mixed P1 time evolution with a regional drive must cross the startup guard",
        );
    }

    #[test]
    fn fem_topology_guard_keeps_bound_gpu_when_environment_changes_to_cpu_after_planning() {
        let _env_guard = ENV_LOCK.lock().expect("lock FEM execution environment");
        let (mut problem, mut plan) = certified_mixed_cpu_relaxation_guard_fixture();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            json!({"device": "gpu", "precision": "double"}),
        );
        let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
            unreachable!()
        };
        fem.mesh_build_report
            .as_mut()
            .and_then(|report| report.mixed_topology_provenance.as_mut())
            .expect("mixed fixture carries provenance")
            .requested_device = fullmag_ir::ExecutionDevice::Gpu;

        unsafe {
            std::env::set_var("FULLMAG_FEM_EXECUTION", "cpu");
        }
        let result = require_supported_fem_topology(&problem, &plan);
        unsafe {
            std::env::remove_var("FULLMAG_FEM_EXECUTION");
        }

        result.expect(
            "a live environment change must not redirect or invalidate a GPU-bound execution plan",
        );
    }

    #[test]
    fn fem_topology_guard_rejects_gpu_mixed_p1_with_unsupported_physics() {
        let (mut problem, mut plan) = certified_mixed_cpu_relaxation_guard_fixture();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            json!({"device": "gpu", "precision": "double"}),
        );
        problem.current_density = Some([1.0e11, 0.0, 0.0]);
        problem.stt_degree = Some(0.5);
        let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
            unreachable!()
        };
        fem.mesh_build_report
            .as_mut()
            .and_then(|report| report.mixed_topology_provenance.as_mut())
            .expect("mixed fixture carries provenance")
            .requested_device = fullmag_ir::ExecutionDevice::Gpu;

        let error = require_supported_fem_topology(&problem, &plan)
            .expect_err("unsupported GPU physics must reject before backend allocation");
        assert!(error
            .message
            .contains("fem_mixed_p1_runtime_scope_rejected"));
        assert!(error.message.contains("requested_device=gpu"));
        assert!(error.message.contains("current_density_present"));
        assert!(error.message.contains("fallback=none"));
    }

    #[test]
    fn fem_topology_guard_rejects_managed_override_changed_after_planning() {
        let (mut problem, plan) = certified_mixed_cpu_relaxation_guard_fixture();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            json!({"device": "auto", "precision": "double"}),
        );
        problem.problem_meta.runtime_metadata.insert(
            "runtime_device_override".to_string(),
            json!({"device": "cpu", "source": "managed_launcher"}),
        );

        require_supported_fem_topology(&problem, &plan)
            .expect("effective managed CPU request must cross the mixed topology guard");

        problem.problem_meta.runtime_metadata.insert(
            "runtime_device_override".to_string(),
            json!({"device": "gpu", "source": "managed_launcher"}),
        );
        let error = require_supported_fem_topology(&problem, &plan)
            .expect_err("changing a managed override after planning must reject as stale");
        assert_eq!(
            error.message,
            "fem_mixed_p1_runtime_provenance_stale: authored/managed device metadata does not match plan-bound effective device; fallback=none"
        );
    }

    #[test]
    fn fem_topology_guard_allows_tetrahedral_plan_at_capability_boundary() {
        let _env = FemSelectionEnvGuard::pin(&[]);
        let problem = fem_frequency_response_validation_problem(vec![1.0e9]);
        let mut plan = fullmag_plan::plan(&problem)
            .expect("tetrahedral FEM frequency-response fixture should plan");

        require_supported_fem_topology(&problem, &plan)
            .expect("tetrahedral plan must remain compatible");
        resolve_planned_runtime_capabilities(&problem, &plan)
            .expect("tetrahedral plan must cross the capability boundary");

        let fem = topology_guard_frequency_plan_mut(&mut plan);
        fem.mesh.facets = fullmag_ir::FemFacetConnectivityIR::empty();
        require_supported_fem_topology(&problem, &plan)
            .expect("legacy tetrahedral plan without explicit facets must remain compatible");
    }

    #[cfg(not(feature = "fem-native"))]
    fn assert_frequency_response_rejects_without_dense_artifacts(
        problem: &fullmag_ir::ProblemIR,
        plan: &fullmag_ir::ExecutionPlanIR,
        output_dir_slug: &str,
        expected_reason: &str,
    ) {
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-{output_dir_slug}-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        let err = run_planned_problem(problem, plan, 0.0, &output_dir)
            .expect_err("unsupported frequency response must not fall back to dense validation");

        assert!(err.message.contains(expected_reason), "{}", err.message);
        assert!(
            err.message
                .to_lowercase()
                .contains("dense validation fallback is disabled"),
            "{}",
            err.message
        );
        assert!(
            !output_dir
                .join("response/magnetic_response_sweep.v1.json")
                .exists(),
            "unsupported response must not write dense validation sweep artifacts"
        );
        let _ = fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn fem_relaxation_entrypoints_route_through_fem_relax_module() {
        let source = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs"))
            .expect("read lib.rs");
        let route_count = source
            .matches("fem::relax::execute_fem_relax_in_mode(")
            .count()
            + source
                .matches("fem::relax::execute_fem_relax_with_context_in_mode(")
                .count();
        assert!(
            route_count >= 3,
            "run entrypoints should route FEM relaxation through fem::relax::execute_fem_relax, found {route_count}"
        );
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn public_fem_dispatch_streams_transport_quantity_artifacts() {
        let _guard = ENV_LOCK.lock().expect("environment mutex");
        unsafe {
            std::env::set_var("FULLMAG_FEM_EXECUTION", "cpu");
        }
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        let mut fem = dispatch::test_tiny_fem_plan();
        let resolved = native_fem::test_resolved_steady_transport_plan();
        let descriptor = resolved.fem_cpu_double.as_ref().expect("FEM descriptor");
        fem.current_modules = vec![fullmag_ir::CurrentModuleIR::CurrentTransport {
            name: resolved.current_source_id.clone(),
            model: fullmag_ir::CurrentTransportModelIR::OhmicPoisson,
            current_density: None,
            solve_region: None,
            conductivity_s_per_m: None,
            coupling: fullmag_ir::TransportCouplingIR::OneWay,
            time_envelope: None,
            definition: Some(descriptor.charge_definition.clone()),
        }];
        fem.spin_transport_plans = vec![resolved];
        let plan = fullmag_ir::ExecutionPlanIR {
            common: fullmag_ir::CommonPlanMeta {
                ir_version: problem.ir_version.clone(),
                requested_backend: fullmag_ir::BackendTarget::Fem,
                resolved_backend: fullmag_ir::BackendTarget::Fem,
                execution_mode: fullmag_ir::ExecutionMode::Strict,
                material_field_plans: Vec::new(),
            },
            backend_plan: fullmag_ir::BackendPlanIR::Fem(fem),
            output_plan: fullmag_ir::OutputPlanIR {
                outputs: vec![
                    fullmag_ir::OutputIR::Field {
                        name: "V_electric".into(),
                        every_seconds: 1.0,
                    },
                    fullmag_ir::OutputIR::Field {
                        name: "J_charge".into(),
                        every_seconds: 1.0,
                    },
                    fullmag_ir::OutputIR::Field {
                        name: "spin_current_tensor".into(),
                        every_seconds: 1.0,
                    },
                ],
            },
            provenance: fullmag_ir::ProvenancePlanIR::default(),
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-public-fem-transport-{}-{unique}",
            std::process::id()
        ));

        let result = run_planned_problem(&problem, &plan, 1.0e-13, &output_dir)
            .expect("public FEM dispatch should persist transport fields");
        unsafe {
            std::env::remove_var("FULLMAG_FEM_EXECUTION");
        }
        assert_eq!(result.status, RunStatus::Completed);
        for (quantity, components, unit) in [
            ("V_electric", 1, "V"),
            ("J_charge", 3, "A/m^2"),
            ("spin_potential", 3, "V"),
            ("spin_current_tensor", 9, "A/m^2"),
            ("torque_stt", 3, "1/s"),
        ] {
            let payload: serde_json::Value = serde_json::from_slice(
                &fs::read(
                    output_dir
                        .join("fields")
                        .join(quantity)
                        .join("step_000000.json"),
                )
                .unwrap_or_else(|error| panic!("missing {quantity} artifact: {error}")),
            )
            .expect("transport artifact JSON");
            assert_eq!(payload["component_count"], components, "{quantity}");
            assert_eq!(payload["unit"], unit, "{quantity}");
        }
        fs::remove_dir_all(output_dir).expect("remove public transport artifact fixture");
    }

    #[test]
    fn interactive_runtime_hysteresis_entrypoint_routes_through_hysteresis_runner() {
        let source = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/interactive/runtime.rs"
        ))
        .expect("read interactive runtime");
        assert!(
            source.contains("StudyIR::Hysteresis")
                && source.contains("run_planned_hysteresis_with_live_preview"),
            "unified InteractiveRuntime must route hysteresis through the hysteresis runner so per-point fields and settle algorithms are injected"
        );
    }

    #[test]
    fn every_hysteresis_early_return_routes_through_exact_provenance_finalizer() {
        let runner = include_str!("lib.rs");
        for entrypoint in [
            "pub fn run_planned_problem(",
            "pub fn run_planned_problem_with_hysteresis_stage_id(",
            "pub fn run_planned_problem_with_callback_and_fem_mesh_identity(",
            "pub fn run_planned_problem_with_callback_and_hysteresis_stage_id(",
            "pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_fem_mesh_identity_and_autosave_root(",
            "pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id_and_fem_mesh_identity_and_autosave_root(",
        ] {
            let body = runner
                .split(entrypoint)
                .nth(1)
                .and_then(|tail| tail.split("\npub fn ").next())
                .unwrap_or_else(|| panic!("missing hysteresis entrypoint {entrypoint}"));
            assert!(
                body.contains("hysteresis::run_planned_hysteresis")
                    || body.contains(
                        "run_planned_problem_with_callback_and_fem_mesh_identity_and_relax_handoff(",
                    )
                    || body.contains("run_planned_problem_with_artifact_context(")
                    || body.contains("run_planned_problem_with_live_preview_artifact_context("),
                "{entrypoint} bypasses the shared hysteresis owner"
            );
        }

        let interactive = include_str!("interactive/runtime.rs");
        let interactive_body = interactive
            .split("pub fn execute_planned_streaming(")
            .nth(1)
            .and_then(|tail| tail.split("let mut artifact_pipeline").next())
            .expect("persistent interactive hysteresis branch");
        assert!(interactive_body.contains("run_planned_hysteresis_with_live_preview"));

        let hysteresis = include_str!("hysteresis.rs");
        assert!(
            hysteresis.contains("finalize_hysteresis_execution_provenance("),
            "the shared hysteresis owner must validate and merge exact runtime observations before writing provenance"
        );
    }

    #[test]
    fn every_direct_minimizer_owner_observes_energy_evaluation() {
        for (path, accepted_boundary) in [
            (
                "fdm/cpu/reference.rs",
                "record_direct_minimizer_terminal_stats(final_stats, &mut steps, &mut artifacts)?;",
            ),
            (
                "fdm/gpu/cuda/direct_minimizer.rs",
                "self.artifacts.record_scalar(stats)?;",
            ),
            (
                "fem/relax/direct_minimizer.rs",
                "let artifact_metrics = artifacts.record_scalar(&accepted_stats)?;",
            ),
        ] {
            let source = fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src")
                    .join(path),
            )
            .unwrap_or_else(|error| panic!("read {path}: {error}"));
            let boundary = source
                .find(accepted_boundary)
                .unwrap_or_else(|| panic!("missing accepted minimizer boundary in {path}"));
            let observation = source[..boundary]
                .rfind("artifacts.observe_energy_evaluation();")
                .unwrap_or_else(|| panic!("{path} does not observe accepted energy evaluation"));
            assert!(
                boundary - observation < 2_500,
                "{path} observation is not owned by the accepted minimizer boundary"
            );
        }

        // A correctly instrumented helper is insufficient if any CUDA loop bypasses it.
        let cuda = include_str!("fdm/gpu/cuda/direct_minimizer.rs");
        for entry in [
            "fn execute_resident_projected_gradient_bb(",
            "fn execute_resident_nonlinear_cg(",
            "fn execute_direct_minimizer(",
        ] {
            let (_, tail) = cuda
                .split_once(entry)
                .unwrap_or_else(|| panic!("missing CUDA minimizer {entry}"));
            let (body, _) = tail
                .split_once("\n}")
                .unwrap_or_else(|| panic!("unterminated CUDA minimizer {entry}"));
            assert_eq!(
                body.matches("outputs.record_accepted_state(").count(),
                1,
                "{entry} must route each accepted evaluation through the shared recorder"
            );
        }
    }

    #[test]
    fn fem_steady_transport_observation_is_independent_of_artifact_writer() {
        let source = include_str!("dispatch.rs");
        let bundle_body = source
            .split("if let Some(mut bundle) = transport_bundle {")
            .nth(1)
            .expect("FEM steady-transport bundle owner");
        let before_writer = bundle_body
            .split("if let Some(writer) = transport_artifact_writer {")
            .next()
            .expect("FEM steady-transport writer branch");
        assert!(
            before_writer.contains("observe_steady_transport"),
            "successful FEM steady transport must publish exact observation before the optional writer branch"
        );

        let hysteresis = include_str!("hysteresis.rs");
        let settle_owner = hysteresis
            .split("fn execute_settle_step_at_field(")
            .nth(1)
            .and_then(|tail| tail.split("fn resolved_settle_timestep(").next())
            .expect("hysteresis settle-step owner");
        assert!(
            settle_owner.contains("PhysicsGraphExecutionContext::from_problem_and_backend_plan")
                && settle_owner
                    .contains("None,\n                Some(&physics_execution_context),"),
            "FEM hysteresis must pass exact execution context even when no artifact writer exists"
        );
    }

    #[test]
    fn run_planned_problem_passes_exact_context_to_basic_fem_execution() {
        let source = include_str!("lib.rs");
        let body = source
            .split("pub fn run_planned_problem(")
            .nth(1)
            .and_then(|tail| {
                tail.split("\npub fn run_planned_problem_with_hysteresis_stage_id(")
                    .next()
            })
            .expect("run_planned_problem body");
        assert!(
            body.contains("PhysicsGraphExecutionContext::from_problem_and_plan")
                && body.contains("execute_fem_relax_with_context_in_mode(")
                && body.contains("execute_fem_with_context_in_mode(")
                && body.matches("Some(&physics_execution_context)").count() >= 2,
            "basic public FEM execution must pass exact context through both relaxation and non-relaxation wrappers"
        );
    }

    #[test]
    fn capability_matrix_records_native_fem_relaxation_realization() {
        let matrix = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/specs/capability-matrix-v0.md"
        ))
        .expect("read capability matrix");

        let row = |feature: &str| -> &str {
            matrix
                .lines()
                .find(|line| line.starts_with(&format!("| `{feature}`")))
                .unwrap_or_else(|| panic!("missing capability matrix row for {feature}"))
        };

        let pgbb = row("Relaxation(projected_gradient_bb)");
        assert!(pgbb.contains("FEM CPU/GPU development executable"), "{pgbb}");
        assert!(pgbb.contains("**planned**"), "{pgbb}");
        assert!(pgbb.contains("**unvalidated**"), "{pgbb}");
        assert!(
            pgbb.contains("No exact source-bound managed receipt exists"),
            "{pgbb}"
        );
        assert!(pgbb.contains("not production-qualified"), "{pgbb}");
        assert!(pgbb.contains("mu0 Ms V"), "{pgbb}");
        assert!(pgbb.contains("m/A"), "{pgbb}");
        assert!(pgbb.contains("owns no RK"), "{pgbb}");
        assert!(!pgbb.contains("fullmag_fem_backend_relax_step"), "{pgbb}");
        assert!(
            !pgbb.contains("fem_gpu_relaxation_algorithm_cpu_only"),
            "{pgbb}"
        );
        assert!(!pgbb.contains("GPU forced unsupported"), "{pgbb}");
        assert!(
            !pgbb.contains("bootstrap") && !pgbb.contains("semantic-only"),
            "{pgbb}"
        );

        let ncg = row("Relaxation(nonlinear_cg)");
        assert!(ncg.contains("FEM CPU/GPU development executable"), "{ncg}");
        assert!(ncg.contains("**planned**"), "{ncg}");
        assert!(ncg.contains("**unvalidated**"), "{ncg}");
        assert!(
            ncg.contains("No exact source-bound managed receipt exists"),
            "{ncg}"
        );
        assert!(ncg.contains("not production-qualified"), "{ncg}");
        assert!(ncg.contains("same physical energy metric"), "{ncg}");
        assert!(ncg.contains("m/A"), "{ncg}");
        assert!(ncg.contains("owns no RK"), "{ncg}");
        assert!(!ncg.contains("fullmag_fem_backend_relax_step"), "{ncg}");
        assert!(
            !ncg.contains("fem_gpu_relaxation_algorithm_cpu_only"),
            "{ncg}"
        );
        assert!(!ncg.contains("GPU forced unsupported"), "{ncg}");
        assert!(
            !ncg.contains("bootstrap") && !ncg.contains("semantic-only"),
            "{ncg}"
        );

        let tpi = row("Relaxation(tangent_plane_implicit)");
        assert!(
            tpi.contains("CPU/MFEM development-only in extended mode; forced GPU unsupported"),
            "{tpi}"
        );
        assert!(tpi.contains("**planned**"), "{tpi}");
        assert!(tpi.contains("**unvalidated**"), "{tpi}");
        assert!(tpi.contains("Strict mode rejects TPI"), "{tpi}");
        assert!(tpi.contains("Forced GPU rejects"), "{tpi}");
        assert!(tpi.contains("no hidden GPU-to-CPU fallback"), "{tpi}");
        assert!(!tpi.contains("FEM GPU/libCEED"), "{tpi}");
    }

    #[test]
    fn fem_relaxation_vector_math_is_owned_by_relax_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("fn tangent_gradient_from_field("),
            "dispatch.rs must not own FEM direct-minimizer tangent-gradient math"
        );
        assert!(
            !dispatch.contains("fn project_tangent("),
            "dispatch.rs must not own FEM direct-minimizer tangent projection"
        );
        assert!(
            !dispatch.contains("fn max_torque_from_field("),
            "dispatch.rs must not own FEM direct-minimizer torque math"
        );
        assert!(
            !dispatch.contains("use crate::fem::relax::vector_math"),
            "dispatch.rs must not route shared FDM/FEM direct-minimizer math through the FEM module"
        );

        let vector_math = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/vector_math.rs"
        ))
        .expect("read relaxation/vector_math.rs");
        for symbol in [
            "pub(crate) fn tangent_gradient_from_field(",
            "pub(crate) fn project_tangent(",
            "pub(crate) fn max_torque_from_field(",
        ] {
            assert!(
                vector_math.contains(symbol),
                "relaxation/vector_math.rs must own {symbol}"
            );
        }
    }

    #[test]
    fn relaxation_top_level_is_facade_for_focused_modules() {
        let top_level =
            fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/relaxation.rs"))
                .expect("read relaxation.rs");
        assert!(
            top_level.contains("pub(crate) mod convergence;"),
            "relaxation.rs should expose convergence/stop criteria through a focused module"
        );
        assert!(
            top_level.contains("pub(crate) mod provenance;"),
            "relaxation.rs should expose energy-minimizer provenance through a focused module"
        );
        assert!(
            !top_level.contains("pub(crate) fn execute_projected_gradient_bb("),
            "relaxation.rs must not own projected-gradient BB implementation"
        );
        assert!(
            !top_level.contains("pub(crate) fn execute_nonlinear_cg("),
            "relaxation.rs must not own nonlinear-CG implementation"
        );
        assert!(
            !top_level.contains("pub(crate) fn apply_energy_minimizer_provenance("),
            "relaxation.rs must not own energy-minimizer provenance mapping"
        );

        for path in [
            "/src/relaxation/convergence.rs",
            "/src/relaxation/provenance.rs",
            "/src/relaxation/direct_minimizer.rs",
        ] {
            let full_path = format!("{}{}", env!("CARGO_MANIFEST_DIR"), path);
            assert!(
                std::path::Path::new(&full_path).exists(),
                "{path} must exist as a focused relaxation module"
            );
        }
    }

    #[test]
    fn direct_minimizer_algorithm_policy_is_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("let direct_minimization_relax = plan.relaxation.as_ref().filter"),
            "dispatch.rs must not own direct-minimizer algorithm classification"
        );
        assert!(
            !dispatch.contains("let lambda_min: f64 = 1e-15;"),
            "dispatch.rs must not own shared direct-minimizer step-size constants"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        for symbol in [
            "pub(crate) fn direct_minimizer_control(",
            "pub(crate) fn initial_search_direction(",
            "pub(crate) const DEFAULT_STEP_SIZE",
            "pub(crate) const MIN_STEP_SIZE",
            "pub(crate) const MAX_STEP_SIZE",
        ] {
            assert!(
                module.contains(symbol),
                "relaxation/direct_minimizer.rs must own {symbol}"
            );
        }
    }

    #[test]
    fn direct_minimizer_state_update_math_is_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("let scale_factor = 1e-6;"),
            "dispatch.rs must not own Barzilai-Borwein direct-minimizer scaling policy"
        );
        assert!(
            !dispatch.contains("NONLINEAR_CG_RESTART_INTERVAL"),
            "dispatch.rs must not own nonlinear-CG restart policy"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        for symbol in [
            "pub(crate) fn projected_gradient_step_size_update(",
            "pub(crate) fn nonlinear_cg_initial_step_size(",
            "pub(crate) fn nonlinear_cg_next_direction(",
        ] {
            assert!(
                module.contains(symbol),
                "relaxation/direct_minimizer.rs must own {symbol}"
            );
        }
    }

    #[test]
    fn direct_minimizer_step_metrics_are_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("accepted_stats.max_dm_dt = 0.0"),
            "dispatch.rs must not stamp direct-minimizer dm/dt metrics in backend branches"
        );
        assert!(
            !dispatch.contains("accepted_stats.max_h_eff = h_eff"),
            "dispatch.rs must not duplicate direct-minimizer effective-field metrics"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        assert!(
            module.contains("pub(crate) fn apply_direct_minimizer_step_metrics("),
            "relaxation/direct_minimizer.rs must own direct-minimizer StepStats metric stamping"
        );
    }

    #[test]
    fn direct_minimizer_trial_projection_is_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("normalized_vec3(sub_vec3("),
            "dispatch.rs must not own projected-gradient trial magnetization projection"
        );
        assert!(
            !dispatch.contains("normalized_vec3(add_vec3("),
            "dispatch.rs must not own nonlinear-CG trial magnetization projection"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        for symbol in [
            "pub(crate) fn projected_gradient_trial_magnetization(",
            "pub(crate) fn nonlinear_cg_trial_magnetization(",
        ] {
            assert!(
                module.contains(symbol),
                "relaxation/direct_minimizer.rs must own {symbol}"
            );
        }
        assert!(
            !std::path::Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/solvers/fdm/workflows/relaxation/direct_minimizer.rs"
            ))
            .exists(),
            "an uncompiled solvers/fdm relaxation copy would create a second algorithm owner"
        );
    }

    #[test]
    fn direct_minimizer_armijo_policy_is_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("energy - ARMIJO_COEFFICIENT"),
            "dispatch.rs must not own projected-gradient Armijo acceptance policy"
        );
        assert!(
            !dispatch.contains("energy + ARMIJO_COEFFICIENT"),
            "dispatch.rs must not own nonlinear-CG Armijo acceptance policy"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        for symbol in [
            "pub(crate) fn projected_gradient_armijo_accepts(",
            "pub(crate) fn nonlinear_cg_armijo_accepts(",
        ] {
            assert!(
                module.contains(symbol),
                "relaxation/direct_minimizer.rs must own {symbol}"
            );
        }
    }

    #[test]
    fn direct_minimizer_backtracking_policy_is_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("trial_lambda *= 0.5"),
            "dispatch.rs must not own direct-minimizer backtrack step-size reduction"
        );
        assert!(
            !dispatch.contains("PROJECTED_GRADIENT_MAX_BACKTRACK"),
            "dispatch.rs must not own projected-gradient max-backtrack policy"
        );
        assert!(
            !dispatch.contains("NONLINEAR_CG_MAX_BACKTRACK"),
            "dispatch.rs must not own nonlinear-CG max-backtrack policy"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        for symbol in [
            "pub(crate) fn backtracked_step_size(",
            "pub(crate) fn direct_minimizer_backtrack_exhausted(",
        ] {
            assert!(
                module.contains(symbol),
                "relaxation/direct_minimizer.rs must own {symbol}"
            );
        }
    }

    #[test]
    fn direct_minimizer_nonlinear_cg_descent_reset_is_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("p_dot_g >= 0.0"),
            "dispatch.rs must not own nonlinear-CG descent-direction reset policy"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        assert!(
            module.contains("pub(crate) fn nonlinear_cg_descent_direction_dot("),
            "relaxation/direct_minimizer.rs must own nonlinear-CG descent-direction reset policy"
        );
    }

    #[test]
    fn direct_minimizer_gradient_degeneracy_is_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("g_norm_sq < 1e-30"),
            "dispatch.rs must not own direct-minimizer gradient-degeneracy policy"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        for symbol in [
            "pub(crate) fn direct_minimizer_gradient_norm_sq(",
            "pub(crate) fn direct_minimizer_gradient_degenerate(",
        ] {
            assert!(
                module.contains(symbol),
                "relaxation/direct_minimizer.rs must own {symbol}"
            );
        }
    }

    #[test]
    fn direct_minimizer_step_budget_is_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("direct_step < control.stop.max_steps.unwrap_or(u64::MAX)"),
            "dispatch.rs must not own direct-minimizer step-budget fallback policy"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        assert!(
            module.contains("pub(crate) fn direct_minimizer_step_budget("),
            "relaxation/direct_minimizer.rs must own direct-minimizer step-budget fallback policy"
        );
    }

    #[test]
    fn direct_minimizer_line_search_is_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("let (trial_stats, m_trial) = loop"),
            "dispatch.rs must not own direct-minimizer trial line-search loops"
        );
        assert!(
            !dispatch.contains("backtracked_step_size(trial_lambda)"),
            "dispatch.rs must not own direct-minimizer trial backtracking updates"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        for symbol in [
            "pub(crate) fn projected_gradient_line_search<",
            "pub(crate) fn nonlinear_cg_line_search<",
        ] {
            assert!(
                module.contains(symbol),
                "relaxation/direct_minimizer.rs must own {symbol}"
            );
        }
        assert!(
            module.contains("Result<Option<DirectMinimizerAcceptedTrial<T>>, E>")
                && module.contains("return Ok(None);"),
            "direct-minimizer line search must reject exhausted Armijo searches instead of returning an accepted trial"
        );
    }

    #[test]
    fn direct_minimizer_reference_rejects_exhausted_armijo_searches() {
        let reference = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer_reference.rs"
        ))
        .expect("read relaxation/direct_minimizer_reference.rs");

        assert!(
            !reference.contains("|| backtracks >= max_backtrack"),
            "FDM CPU/reference direct minimizers must not accept the last trial after exhausted Armijo backtracking"
        );
        assert!(
            reference.matches("accepted_energy = Some").count() >= 2
                && reference.matches("accepted_trial = Some").count() >= 2
                && reference.matches("let Some(").count() >= 4,
            "FDM CPU/reference direct minimizers must explicitly break without updating state when line search fails"
        );
    }

    #[test]
    fn direct_minimizer_iteration_state_is_owned_by_relaxation_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("let mut p = initial_search_direction(&g);"),
            "dispatch.rs must not own direct-minimizer initial search-direction state"
        );
        assert!(
            !dispatch.contains("let mut use_bb1 = true;"),
            "dispatch.rs must not own projected-gradient BB toggle initialization"
        );
        assert!(
            !dispatch.contains("let mut reset_consecutive: u64 = 0;"),
            "dispatch.rs must not own projected-gradient reset counter initialization"
        );
        assert!(
            !dispatch.contains("let mut direct_step: u64 = 0;"),
            "dispatch.rs must not own direct-minimizer accepted-step initialization"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/relaxation/direct_minimizer.rs"
        ))
        .expect("read relaxation/direct_minimizer.rs");
        assert!(
            module.contains("pub(crate) struct DirectMinimizerState"),
            "relaxation/direct_minimizer.rs must own direct-minimizer iteration state"
        );
        assert!(
            module.contains("impl DirectMinimizerState"),
            "DirectMinimizerState must own its initialization behavior"
        );
    }

    #[test]
    fn fem_direct_minimizer_loop_is_owned_by_fem_relax_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch
                .contains("DirectMinimizerState::new(\n            backend.copy_m(node_count)?"),
            "dispatch.rs must not own the native FEM direct-minimizer execution loop"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/direct_minimizer.rs"
        ))
        .expect("read fem/relax/direct_minimizer.rs");
        assert!(
            module.contains("pub(crate) fn execute_direct_minimizer"),
            "fem/relax/direct_minimizer.rs must own FEM direct-minimizer execution"
        );
    }

    #[test]
    fn fem_llg_loop_is_owned_by_fem_relax_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("[fullmag-runner] native-fem LLG loop:"),
            "dispatch.rs must not own the native FEM LLG time-stepping loop"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/llg_overdamped.rs"
        ))
        .expect("read fem/relax/llg_overdamped.rs");
        assert!(
            module.contains("pub(crate) fn execute_llg_overdamped"),
            "fem/relax/llg_overdamped.rs must own FEM LLG time-stepping execution"
        );
    }

    #[test]
    fn fem_live_preview_hot_path_has_no_debug_logging() {
        for path in [
            "/src/fem/relax/direct_minimizer.rs",
            "/src/fem/relax/llg_overdamped.rs",
        ] {
            let source = fs::read_to_string(format!("{}{}", env!("CARGO_MANIFEST_DIR"), path))
                .expect("read FEM relaxation source");
            assert!(
                !source.contains("native-fem live update"),
                "{path} must not print per-preview live-update diagnostics in the solver hot path"
            );
        }
    }

    #[test]
    fn fem_relaxation_preview_copy_is_centralized() {
        for path in [
            "/src/fem/relax/direct_minimizer.rs",
            "/src/fem/relax/llg_overdamped.rs",
        ] {
            let source = fs::read_to_string(format!("{}{}", env!("CARGO_MANIFEST_DIR"), path))
                .expect("read FEM relaxation source");
            assert!(
                !source.contains(".copy_live_preview_field("),
                "{path} must use fem/relax/preview.rs as the only active-preview backend boundary"
            );
        }

        let preview = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/preview.rs"
        ))
        .expect("read fem/relax/preview.rs");
        assert!(
            preview.contains("pub(crate) fn build_fem_live_preview_field("),
            "fem/relax/preview.rs must own the native FEM live-preview boundary"
        );
        assert!(
            preview.contains("backend.copy_live_preview_field(request, node_count)"),
            "FEM live preview helper must route through the shared preview boundary"
        );
        assert!(
            preview.contains("backend.begin_live_preview_snapshot(&request)")
                || preview.contains("backend.begin_live_preview_snapshot(&deferred.request)"),
            "FEM cached vector preview must still use the native snapshot boundary"
        );
    }

    #[test]
    fn fem_relaxation_magnetization_payloads_use_snapshot_boundary() {
        for path in [
            "/src/fem/relax/direct_minimizer.rs",
            "/src/fem/relax/llg_overdamped.rs",
            "/src/fem/relax/finalize.rs",
        ] {
            let source = fs::read_to_string(format!("{}{}", env!("CARGO_MANIFEST_DIR"), path))
                .expect("read FEM relaxation source");
            assert!(
                !source.contains("backend.copy_m("),
                "{path} must not use direct synchronous magnetization copies for heavy payloads"
            );
        }
    }

    #[test]
    fn fem_streaming_field_snapshots_are_writer_owned() {
        let finalize = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/finalize.rs"
        ))
        .expect("read fem/relax/finalize.rs");
        let samples = include_str!("fem/relax/snapshots.rs");
        for (producer, handoff) in [
            (finalize.as_str(), "record_native_fem_field_sample(snapshot, targets)"),
            (samples, "record_native_fem_field_sample(native, targets)"),
        ] {
            let streaming = producer.split_once("if artifacts.is_streaming()")
                .expect("streaming must branch before in-memory materialization").1;
            let pending = streaming.split_once(handoff)
                .expect("terminal and scheduled FEM fields must hand their native handle and destinations to the recorder").0;
            assert!(pending.contains("backend.begin_field_snapshot("));
            assert!(!pending.contains(".flat_values(") && !pending.contains(".into_vector_field("));
        }
        let pipeline = include_str!("artifact_pipeline.rs");
        let enqueue = pipeline.split_once("pub(crate) fn record_native_fem_field_sample(").unwrap().1
            .split_once("pub(crate) fn finish(self)").unwrap().0;
        assert!(enqueue.contains("pipeline.push(ArtifactJob::NativeFemFieldSnapshot"));
        assert!(!enqueue.contains(".flat_values(") && !enqueue.contains(".write_payload("));
        let writer = pipeline.split_once("fn writer_loop(").unwrap().1;
        assert!(writer.contains("writer.append_fem_snapshot(&mut snapshot)"));
        assert!(writer.contains("runtime.append_native_fem_field(&mut snapshot)"));
        assert!(
            finalize
                .contains("copy_native_fem_field_snapshot(backend, &schedule.name, node_count)?"),
            "in-memory native FEM field snapshots must keep the materialized fallback"
        );
    }

    #[test]
    fn native_fem_preview_snapshot_wrapper_uses_abi_begin_wait_destroy() {
        let source = include_str!("native_fem.rs");
        assert!(
            source.contains("pub fn begin_live_preview_snapshot("),
            "NativeFemBackend must expose a preview snapshot wrapper"
        );
        assert!(
            source.contains("fullmag_fem_backend_begin_preview_snapshot"),
            "preview snapshots must use the native FEM begin-preview ABI"
        );
        assert!(
            source.contains("fullmag_fem_preview_snapshot_wait"),
            "preview snapshots must use the native FEM wait ABI"
        );
        assert!(
            source.contains("fullmag_fem_preview_snapshot_destroy"),
            "preview snapshots must destroy native FEM snapshot handles"
        );
    }

    #[test]
    fn fem_live_preview_uses_nonblocking_last_good_handoff() {
        for path in [
            "/src/fem/relax/direct_minimizer.rs",
            "/src/fem/relax/llg_overdamped.rs",
        ] {
            let source = fs::read_to_string(format!("{}{}", env!("CARGO_MANIFEST_DIR"), path))
                .expect("read FEM relaxation source");
            assert!(
                source.contains("FemPreviewHandoff::default()"),
                "{path} must keep live preview snapshot state across solver steps"
            );
            assert!(
                source.contains("preview_handoff.poll_active()?"),
                "{path} must poll completed preview snapshots without blocking"
            );
            assert!(
                source.contains("preview_handoff.request_preview("),
                "{path} must request live preview through the handoff boundary"
            );
            assert!(
                !source.contains("build_fem_live_preview_field(backend"),
                "{path} must not synchronously wait for active live preview snapshots"
            );
        }

        let preview = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/preview.rs"
        ))
        .expect("read fem/relax/preview.rs");
        assert!(
            preview.contains("struct FemPreviewHandoff"),
            "fem/relax/preview.rs must own live preview handoff state"
        );
        assert!(
            preview.contains("try_take_completed"),
            "live preview handoff must poll the bounded worker without blocking"
        );
        assert!(
            preview.contains("last_good") || preview.contains("active_ready"),
            "live preview handoff must retain the last completed preview"
        );
    }

    #[test]
    fn fem_preview_materialization_stays_outside_callback_deadline() {
        let preview = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/preview.rs"
        ))
        .expect("read fem/relax/preview.rs");
        let hot_path = preview
            .split("/// Build the active FEM preview field.")
            .next()
            .expect("preview hot-path section");

        assert!(
            preview.contains("struct PendingFemPreviewState"),
            "FEM live and cache previews must share one bounded materialization state"
        );
        assert!(
            preview.contains("preview_superseded_count"),
            "busy preview requests must be counted explicitly"
        );
        assert!(
            !hot_path.contains("backend.copy_live_preview_field(request, node_count)?"),
            "energy-density previews must not synchronously copy fields on the solver callback"
        );
        assert!(
            !preview.contains("pending: Vec<(LivePreviewRequest, NativeFemPreviewSnapshot)>"),
            "cached previews must not accumulate an unbounded set of native snapshots"
        );
        assert!(
            preview.contains("PreviewDestination::Active => self.active_ready = Some(result.field)")
                && preview.contains("PreviewDestination::Cache => self.cached_ready.push(result.field)"),
            "completed preview payloads must be moved from the worker result into the bounded solver-side handoff"
        );
        let removed_callback_clone = ["let mut last_good_field = field.", "clone();"].concat();
        let removed_reader = ["result.", "last_good_field"].concat();
        assert!(
            !preview.contains(&removed_callback_clone) && !preview.contains(&removed_reader),
            "the callback contract must not regress to a duplicated last-good clone/reader handoff"
        );
    }

    #[test]
    fn preview_disabled_live_runner_does_not_pass_display_selection() {
        let lib_source = fs::read_to_string(format!("{}/src/lib.rs", env!("CARGO_MANIFEST_DIR")))
            .expect("read runner lib.rs source");
        assert!(
            lib_source.contains(
                "let live_display_selection = (field_every_n != u64::MAX).then_some(display_selection);"
            ),
            "/src/lib.rs must translate preview-disabled cadence into no display-selection callbacks"
        );
        assert!(
            lib_source.contains("display_selection: live_display_selection"),
            "/src/lib.rs must wire the gated display-selection option into LiveStepConsumer"
        );
        let hyst_source =
            fs::read_to_string(format!("{}/src/hysteresis.rs", env!("CARGO_MANIFEST_DIR")))
                .expect("read runner hysteresis.rs source");
        assert!(
            !hyst_source.contains("display_selection: Some(display_selection)")
                && hyst_source.contains("display_selection: None"),
            "/src/hysteresis.rs must suppress display-selection callbacks on nested settle steps"
        );
    }

    #[test]
    fn native_fem_field_snapshot_wrapper_uses_abi_begin_wait_destroy() {
        let source = include_str!("native_fem.rs");
        assert!(
            source.contains("pub fn begin_field_snapshot("),
            "NativeFemBackend must expose a field snapshot wrapper"
        );
        assert!(
            source.contains("fullmag_fem_backend_begin_field_snapshot"),
            "field snapshots must use the native FEM begin-field ABI"
        );
        assert!(
            source.contains("fullmag_fem_field_snapshot_wait"),
            "field snapshots must use the native FEM wait ABI"
        );
        assert!(
            source.contains("fullmag_fem_field_snapshot_destroy"),
            "field snapshots must destroy native FEM snapshot handles"
        );
    }

    #[test]
    fn fem_live_magnetization_uses_bounded_deferred_snapshot_handoff() {
        for path in [
            "/src/fem/relax/direct_minimizer.rs",
            "/src/fem/relax/llg_overdamped.rs",
        ] {
            let source = fs::read_to_string(format!("{}{}", env!("CARGO_MANIFEST_DIR"), path))
                .expect("read FEM relaxation source");
            assert!(
                source.contains("FemPreviewHandoff::default()"),
                "{path} must keep the bounded snapshot frame state across solver steps"
            );
            assert!(
                source.contains("preview_handoff.request_magnetization"),
                "{path} must stage magnetization capture through the shared handoff boundary"
            );
            assert!(
                source.contains("preview_handoff.poll_magnetization"),
                "{path} must poll completed magnetization payloads without blocking"
            );
            assert!(
                source.contains("preview_handoff.flush_schedule_fence()"),
                "{path} must fence native enqueue before the next solver mutation"
            );
            assert!(
                !source.contains(
                    "begin_field_snapshot(\"m\", 0, 0.0, 0.0)?\n        .into_vector_field()?"
                ),
                "{path} must not synchronously wait for live magnetization snapshots"
            );
        }

        let preview = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/preview.rs"
        ))
        .expect("read fem/relax/preview.rs");
        assert!(
            preview.contains("struct DeferredFemSnapshotFrame"),
            "fem/relax/preview.rs must own one bounded deferred snapshot frame"
        );
        assert!(
            preview.contains("schedule_tx.send(())")
                || preview.contains("try_send_worker_output(&frame.schedule_tx, ())"),
            "snapshot worker must acknowledge native enqueue before materialization"
        );
        assert!(
            preview.contains("fn flush_schedule(&mut self) -> u64"),
            "solver must expose the exact-step pre-mutation schedule fence"
        );
    }

    #[test]
    fn native_fem_snapshot_abi_stages_gpu_payloads_async() {
        let source = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../backends/fem/src/api.cpp"
        ))
        .expect("read native FEM api.cpp");
        let pool = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../backends/fem/gpu/cuda/transfer/snapshot_pool.cpp"
        ))
        .expect("read native FEM snapshot_pool.cpp");
        assert!(
            pool.contains("cudaHostAlloc(&slot.host_aos"),
            "native FEM GPU snapshot pool must preallocate pinned host storage"
        );
        assert!(
            source.contains("cudaMemcpyAsync(\n        snapshot.staging.x"),
            "native FEM GPU snapshots must stage x component device-to-device asynchronously"
        );
        assert!(
            source.contains("cudaMemcpy2DAsync("),
            "native FEM GPU snapshots must copy staged device data to AoS host payload asynchronously"
        );
        assert!(
            source.contains(
                "cudaEventSynchronize(reinterpret_cast<cudaEvent_t>(snapshot->done_event))"
            ),
            "native FEM GPU snapshot wait must synchronize on the scheduled done event"
        );
        assert!(
            source.contains("destroy_snapshot_payload(*payload)"),
            "native FEM snapshot destroy must release CUDA staging resources"
        );
    }

    #[test]
    fn fem_relaxation_module_support_table_matches_native_algorithm_lanes() {
        let module =
            fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/fem/relax/mod.rs"))
                .expect("read fem/relax/mod.rs");

        assert!(
            module.contains("| `ProjectedGradientBb`   | ✓        | ✓          | native MFEM/CUDA relaxation ABI"),
            "fem/relax/mod.rs must document PG-BB as executable on CPU/MFEM and native CUDA"
        );
        assert!(
            module.contains("| `NonlinearCg`           | ✓        | ✓          | native MFEM/CUDA relaxation ABI"),
            "fem/relax/mod.rs must document NCG as executable on CPU/MFEM and native CUDA"
        );
        assert!(
            module.contains("| `TangentPlaneImplicit`  | dev      | dev        | under development; not production-qualified |"),
            "fem/relax/mod.rs must document TPI as under development, not production-qualified"
        );
    }

    #[test]
    fn fem_relaxation_finalization_is_owned_by_fem_relax_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("Flush a final cached-preview update"),
            "dispatch.rs must not own native FEM relaxation final cached-preview flushing"
        );
        assert!(
            !dispatch.contains("let completion = if let Some(mut completion) = backend_completion"),
            "dispatch.rs must not own native FEM relaxation completion inference"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/finalize.rs"
        ))
        .expect("read fem/relax/finalize.rs");
        assert!(
            module.contains("pub(crate) fn finalize_native_fem_relaxation"),
            "fem/relax/finalize.rs must own native FEM relaxation finalization"
        );
    }

    #[test]
    fn fem_cached_preview_helpers_are_owned_by_fem_relax_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("pub(crate) fn build_fem_cached_preview_fields"),
            "dispatch.rs must not own native FEM relaxation cached-preview helpers"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/preview.rs"
        ))
        .expect("read fem/relax/preview.rs");
        assert!(
            module.contains("pub(crate) fn build_fem_cached_preview_fields"),
            "fem/relax/preview.rs must own native FEM relaxation cached-preview helpers"
        );
        assert!(
            module.contains("pub(crate) fn request_cached_previews(")
                && module.contains("pub(crate) fn poll_cached(")
                && module.contains("pub(crate) fn take_terminal_publication("),
            "fem/relax/preview.rs must own the bounded asynchronous terminal handoff"
        );
        assert!(
            module.contains("field_materialization_quantity_ids()"),
            "FEM cached preview refresh must materialize spatial scalar fields such as eden_total"
        );
        assert!(
            !module.contains("&cached_preview_quantities_for(display_selection)"),
            "FEM cached preview refresh must not use the vector-only preview cache quantity list"
        );
        let interactive_display = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/interactive_runtime/display_preview.rs"
        ))
        .expect("read interactive_runtime/display_preview.rs");
        assert!(
            interactive_display.contains("field_materialization_quantity_ids()"),
            "interactive FEM mesh preview cache must materialize spatial scalar fields such as eden_total"
        );
        assert!(
            module.contains("struct FemPreviewHandoff")
                && module.contains("request_cached_previews(")
                && module.contains("try_take_completed"),
            "fem/relax/preview.rs must own nonblocking cached-preview handoff state"
        );
        for path in [
            "/src/fem/relax/direct_minimizer.rs",
            "/src/fem/relax/llg_overdamped.rs",
        ] {
            let source = fs::read_to_string(format!("{}{}", env!("CARGO_MANIFEST_DIR"), path))
                .expect("read FEM relaxation source");
            assert!(
                source.contains("engine: FemEngine")
                    && !source.contains("FemEngine::CpuNative,"),
                "{path} must use the resolved FEM engine for cached-preview quantities, not hard-code CPU"
            );
            assert!(
                source.contains("FemPreviewHandoff::default()"),
                "{path} must keep one shared preview materializer across solver steps"
            );
            assert!(
                source.contains("preview_handoff.request_cached_previews(")
                    && source.contains("preview_handoff.poll_cached("),
                "{path} must use cached-preview handoff readiness instead of synchronous waits"
            );
            assert!(
                !source.contains("build_fem_cached_preview_fields("),
                "{path} must not synchronously warm cached preview fields in the hot loop"
            );
        }
        let finalize = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/finalize.rs"
        ))
        .expect("read FEM relaxation finalization source");
        assert!(
            finalize.contains("engine: FemEngine") && !finalize.contains("FemEngine::CpuNative,"),
            "FEM relaxation finalization must use the resolved engine for cached-preview flushes"
        );
        assert!(
            finalize.contains("preview_handoff.finalize_pending_until(")
                && finalize.contains("preview_handoff.take_terminal_publication(")
                && finalize.contains("terminal_field_snapshot: true")
                && !finalize.contains("preview_handoff.finalize_terminal_cache(")
                && !finalize.contains("build_fem_final_cached_preview_fields(")
                && !finalize.contains("build_fem_cached_preview_fields("),
            "FEM relaxation finalization must drain the bounded handoff and publish terminal quantities as fragments"
        );
        assert!(
            finalize.contains("if !pending_preview_completed {")
                && finalize.contains("preview_handoff.take_terminal_publication("),
            "an expired terminal drain must retain the bounded handoff path without retrying backend scheduling"
        );
        assert!(
            module.contains("self.finish_terminal_publication(fields, magnetization,")
                && finalize.contains("terminal_stats.field_materialization_states")
                && finalize.contains("terminal_stats.magnetization_source_step")
                && finalize.contains("*last_step = terminal_stats;"),
            "terminal FEM payloads, materialization states, and provenance must be recorded in the accepted terminal stats"
        );
        let runner = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs"))
            .expect("read runner lib.rs");
        assert!(
            runner.contains("BackendPlanIR::Fem(_) => None,"),
            "the generic finished=true update must not mask asynchronous FEM terminal magnetization with a synchronous final-m copy"
        );
        let generic_runner = runner
            .split(
                "pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_fem_mesh_identity_and_autosave_root",
            )
            .nth(1)
            .and_then(|source| source.split("/// Run a problem with live preview").next())
            .expect("generic live runner source");
        assert!(
            generic_runner.contains("let final_m = match &plan.backend_plan")
                && generic_runner.contains("magnetization: final_m,"),
            "the generic FDM runner must publish the final magnetization in its terminal update"
        );
    }

    #[test]
    fn fem_field_snapshot_helpers_are_owned_by_fem_relax_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("pub(crate) fn copy_native_fem_field_snapshot"),
            "dispatch.rs must not own native FEM relaxation field snapshot helpers"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/snapshots.rs"
        ))
        .expect("read fem/relax/snapshots.rs");
        assert!(
            module.contains("pub(crate) fn copy_native_fem_field_snapshot"),
            "fem/relax/snapshots.rs must own native FEM relaxation field snapshot helpers"
        );
        assert!(
            module.contains(".begin_field_snapshot(quantity, 0, 0.0, 0.0)?")
                && module.contains(".into_vector_field()?"),
            "native FEM relaxation field snapshots must use the native snapshot boundary"
        );
        assert!(
            !module.contains("backend.copy_m(")
                && !module.contains("backend.copy_h_ex(")
                && !module.contains("backend.copy_h_demag(")
                && !module.contains("backend.copy_h_eff("),
            "native FEM relaxation field snapshots must not return to synchronous copy helpers"
        );
    }

    #[test]
    fn fem_object_scalar_helpers_are_owned_by_fem_relax_module() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("pub(crate) fn ensure_fem_object_scalars"),
            "dispatch.rs must not own native FEM relaxation object-scalar helpers"
        );

        let module = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/fem/relax/scalars.rs"
        ))
        .expect("read fem/relax/scalars.rs");
        assert!(
            module.contains("pub(crate) fn ensure_fem_object_scalars"),
            "fem/relax/scalars.rs must own native FEM relaxation object-scalar helpers"
        );
    }

    #[test]
    fn native_fem_c_abi_calls_stay_behind_native_fem_wrapper() {
        let dispatch = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/dispatch.rs"))
            .expect("read dispatch.rs");
        assert!(
            !dispatch.contains("fullmag_fem_sys"),
            "dispatch.rs must not import the native FEM sys crate directly"
        );
        assert!(
            !dispatch.contains("ffi::fullmag_fem_"),
            "dispatch.rs must not call native FEM C ABI symbols directly"
        );
        assert!(
            !dispatch.contains("fullmag_fem_"),
            "dispatch.rs must not own native FEM C ABI symbol routing"
        );

        let native_fem =
            fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/native_fem.rs"))
                .expect("read native_fem.rs");
        assert!(
            native_fem.contains("mod availability;"),
            "native_fem.rs must declare the native FEM availability owner module"
        );
        assert!(
            native_fem.contains("mod eigen;"),
            "native_fem.rs must declare the native FEM eigen ABI owner module"
        );
        assert!(
            native_fem.contains("mod plan;"),
            "native_fem.rs must declare the native FEM plan-policy owner module"
        );
        assert!(
            native_fem.contains("mod runtime_info;"),
            "native_fem.rs must declare the native FEM runtime-info owner module"
        );
        assert!(
            native_fem.contains("pub(crate) use availability::"),
            "native_fem.rs must re-export native FEM availability helpers without re-owning them"
        );
        assert!(
            native_fem.contains("pub(crate) use plan::"),
            "native_fem.rs must re-export native FEM plan helpers without re-owning them"
        );
        assert!(
            !native_fem.contains("../../../native/backends/fem"),
            "native_fem.rs tests must not use the previous native/backends/fem path after relocation"
        );
        assert!(
            native_fem.contains("../../../backends/fem/"),
            "native_fem.rs tests must inspect the current backends/fem source tree"
        );
        let native_fem_production = native_fem
            .split("#[cfg(all(test, feature = \"fem-gpu\"))]")
            .next()
            .expect("native_fem production section");
        for symbol in [
            "fn has_slonczewski_stt(",
            "fn has_zhang_li_stt(",
            "fn native_fem_gpu_demag_mode(",
            "fn native_fem_plan_requests_gpu_mfem_device(",
            "fn native_fem_mfem_device_string_requests_gpu(",
            "enum NativeFemDataResidency",
            "struct DeviceInfo",
            "struct NativeFemGpuStateInfo",
            "struct NativeFemGpuRkPlanInfo",
            "struct GpuEigenResult",
            "fn gpu_eigen_dense_solve(",
            "ffi::fullmag_fem_eigen_dense",
            "StageStopReason",
            "StageCompletionIR {",
        ] {
            assert!(
                !native_fem_production.contains(symbol),
                "native_fem.rs must not re-own native FEM plan-policy helper {symbol}"
            );
        }
        for symbol in [
            "use fullmag_fem_sys as ffi;",
            "pub(crate) struct NativeFemBackend",
            "pub fn create(plan: &fullmag_ir::FemPlanIR)",
            "pub fn step(&mut self, dt: f64)",
            "ffi::fullmag_fem_backend_create",
            "ffi::fullmag_fem_backend_step",
        ] {
            assert!(
                native_fem.contains(symbol),
                "native_fem.rs must own native FEM ABI wrapper symbol {symbol}"
            );
        }

        let availability = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/native_fem/availability.rs"
        ))
        .expect("read native_fem/availability.rs");
        for symbol in [
            "pub(crate) struct GpuAvailability",
            "pub(crate) fn native_availability(",
            "pub(crate) fn is_gpu_available(",
            "pub(crate) fn is_cpu_available(",
            "ffi::fullmag_fem_get_availability_info",
        ] {
            assert!(
                availability.contains(symbol),
                "native_fem/availability.rs must own native FEM availability symbol {symbol}"
            );
        }

        let eigen = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/native_fem/eigen.rs"
        ))
        .expect("read native_fem/eigen.rs");
        for symbol in [
            "pub(crate) struct GpuEigenResult",
            "pub(crate) fn gpu_eigen_dense_solve(",
            "ffi::fullmag_fem_eigen_dense_desc",
            "ffi::fullmag_fem_eigen_dense",
        ] {
            assert!(
                eigen.contains(symbol),
                "native_fem/eigen.rs must own native FEM eigen ABI symbol {symbol}"
            );
        }

        let plan = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/native_fem/plan.rs"
        ))
        .expect("read native_fem/plan.rs");
        for symbol in [
            "pub(super) fn has_slonczewski_stt(",
            "pub(super) fn has_zhang_li_stt(",
            "pub(super) fn native_fem_precession_enabled(",
            "pub(super) fn single_precision_rejection(",
            "pub(super) fn native_fem_gpu_demag_mode(",
            "pub(crate) fn native_fem_plan_requests_gpu_mfem_device(",
            "pub(crate) fn native_fem_mfem_device_string_requests_gpu(",
        ] {
            assert!(
                plan.contains(symbol),
                "native_fem/plan.rs must own native FEM plan-policy symbol {symbol}"
            );
        }

        let runtime_info = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/native_fem/runtime_info.rs"
        ))
        .expect("read native_fem/runtime_info.rs");
        for symbol in [
            "pub(crate) struct DeviceInfo",
            "ffi::fullmag_fem_device_info",
            "pub(crate) enum NativeFemDataResidency",
            "pub(crate) struct NativeFemGpuStateInfo",
            "pub(crate) struct NativeFemGpuRkPlanInfo",
            "ffi::fullmag_fem_gpu_state_info",
            "ffi::fullmag_fem_gpu_rk_plan_info",
            "pub(crate) fn stage_completion_from_ffi(",
            "ffi::fullmag_fem_stage_completion",
            "StageStopReason",
        ] {
            assert!(
                runtime_info.contains(symbol),
                "native_fem/runtime_info.rs must own native FEM runtime-info symbol {symbol}"
            );
        }
    }

    #[test]
    fn interactive_fem_gpu_runtime_normalizes_native_gpu_plan() {
        let interactive_runtime = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/interactive_runtime.rs"
        ))
        .expect("read interactive_runtime.rs");

        assert!(
            interactive_runtime.contains("fn fem_plan_for_native_gpu(plan: &FemPlanIR)"),
            "interactive FEM runtime must own native GPU plan normalization"
        );
        assert!(
            interactive_runtime.contains("FemEngine::NativeGpu => fem_plan_for_native_gpu(plan)"),
            "interactive FEM GPU runtime must resolve mfem_device_string before backend creation"
        );
        assert!(
            !interactive_runtime.contains("FemEngine::NativeGpu => plan.clone()"),
            "interactive FEM GPU runtime must not create native backends from unresolved GPU plans"
        );
        // Both native engines share the preview runtime, including a CPU
        // plan with no explicit device. Reuse must respect the chosen engine.
        let resolver = interactive_runtime
            .split_once("fn effective_plan(&self, plan: &FemPlanIR)")
            .expect("shared native FEM plan resolver")
            .1
            .split_once("\n    }")
            .expect("end of native FEM plan resolver")
            .0;
        assert!(resolver.contains("match self.engine"));
        for branch in [
            "FemEngine::CpuNative => fem_plan_for_cpu_native(plan)",
            "FemEngine::NativeGpu => fem_plan_for_native_gpu(plan)",
        ] {
            assert!(resolver.contains(branch), "missing native FEM resolver branch {branch}");
        }
        for signature in [
            "normalize_fem_plan_signature(&runtime.effective_plan(plan))",
            "normalize_fem_runtime_context_signature(&runtime.effective_plan(plan))",
        ] {
            assert!(
                interactive_runtime.contains(signature),
                "interactive FEM plan matching and continuation must use the resolved plan: {signature}"
            );
        }
    }

    #[test]
    fn shared_relaxation_helpers_live_under_relaxation_module_directory() {
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        let root_direct_minimizer =
            std::path::Path::new(manifest_dir).join("src/relaxation_direct_minimizer.rs");
        let root_vector_math =
            std::path::Path::new(manifest_dir).join("src/relaxation_vector_math.rs");
        assert!(
            !root_direct_minimizer.exists(),
            "shared direct-minimizer policy must live under src/relaxation/"
        );
        assert!(
            !root_vector_math.exists(),
            "shared relaxation vector math must live under src/relaxation/"
        );
        assert!(
            std::path::Path::new(manifest_dir)
                .join("src/relaxation/direct_minimizer.rs")
                .exists(),
            "src/relaxation/direct_minimizer.rs must own shared direct-minimizer policy"
        );
        assert!(
            std::path::Path::new(manifest_dir)
                .join("src/relaxation/vector_math.rs")
                .exists(),
            "src/relaxation/vector_math.rs must own shared relaxation vector math"
        );

        let lib = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs"))
            .expect("read lib.rs");
        assert!(
            !lib.lines()
                .any(|line| line.trim() == "mod relaxation_direct_minimizer;"),
            "lib.rs must not expose shared direct-minimizer through a root alias"
        );
        assert!(
            !lib.lines()
                .any(|line| line.trim() == "mod relaxation_vector_math;"),
            "lib.rs must not expose shared vector math through a root alias"
        );

        let relaxation =
            fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/relaxation.rs"))
                .expect("read relaxation.rs");
        assert!(
            relaxation.contains("pub(crate) mod direct_minimizer;"),
            "relaxation.rs must expose shared direct-minimizer policy"
        );
        assert!(
            relaxation.contains("pub(crate) mod vector_math;"),
            "relaxation.rs must expose shared vector math"
        );
    }

    fn make_test_plan() -> FdmPlanIR {
        FdmPlanIR {
            grid: GridDimensions { cells: [4, 4, 1] },
            cell_size: [2e-9, 2e-9, 2e-9],
            region_mask: vec![0; 16],
            active_mask: None,
            initial_magnetization: vec![[1.0, 0.0, 0.0]; 16],
            material: FdmMaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 800e3,
                exchange_stiffness: 13e-12,
                damping: 0.5,
                ..Default::default()
            },
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            integrator: Some(IntegratorChoice::Heun),
            fixed_timestep: Some(1e-14),
            adaptive_timestep: None,
            relaxation: None,
            boundary_correction: None,
            boundary_geometry: None,
            inter_region_exchange: vec![],
            region_owner: Vec::new(),
            enable_exchange: true,
            enable_demag: false,
            external_field: None,
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            stt_thickness: None,
            stt_fixed_layer_position: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            oersted_axis: None,
            static_external_field_xyz: None,
            oersted_field_xyz: None,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            oersted_realization: None,
            temperature: None,
            interfacial_dmi: None,
            bulk_dmi: None,
            ..Default::default()
        }
    }

    #[test]
    fn uniform_relaxation_produces_stable_energy() {
        let plan = make_test_plan();
        let result = run_reference_fdm(&plan, 1e-12, &[]).expect("run should succeed");

        assert_eq!(result.status, RunStatus::Completed);
        assert!(!result.steps.is_empty());
        for step in &result.steps {
            assert!(
                step.e_ex.abs() < 1e-30,
                "uniform m should have zero exchange energy, got {}",
                step.e_ex
            );
        }
    }

    #[test]
    fn default_cpu_threads_uses_all_available() {
        let expected = std::thread::available_parallelism()
            .map(|parallelism| parallelism.get())
            .unwrap_or(1);
        assert_eq!(default_cpu_threads(), expected);
    }

    #[test]
    fn auto_cpu_threads_use_a_conservative_control_plane_cap() {
        assert_eq!(resolve_auto_cpu_threads(40, None), 16);
        assert_eq!(resolve_auto_cpu_threads(8, None), 8);
        assert_eq!(resolve_auto_cpu_threads(40, Some(12)), 12);
        assert_eq!(resolve_auto_cpu_threads(40, Some(64)), 40);
    }

    #[test]
    fn configured_cpu_threads_prefers_runtime_override() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            json!({
                "cpu_threads": 7,
            }),
        );
        assert_eq!(configured_cpu_threads(&problem), 7);
    }

    #[test]
    fn typed_cpu_request_reaches_runner_and_preserves_auto() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "compute_resources".into(),
            json!({"schema_version":"compute_resources.v1", "cpu":{"threads":3}}),
        );
        assert_eq!(requested_cpu_threads(&problem), Some(3));
        assert_eq!(configured_cpu_threads(&problem), 3);
        problem.problem_meta.runtime_metadata.insert(
            "compute_resources".into(),
            json!({"schema_version":"compute_resources.v1", "cpu":{"threads":"auto"}}),
        );
        assert_eq!(requested_cpu_threads(&problem), None);
        assert_eq!(
            configured_cpu_threads_with_auto_resolution(&problem, None),
            resolve_auto_cpu_threads(default_cpu_threads(), None)
        );
    }

    #[test]
    fn native_fem_uses_one_rayon_control_thread_beside_multi_thread_openmp() {
        assert_eq!(effective_control_pool_threads(4, Some(4)), 1);
        assert_eq!(effective_control_pool_threads(4, Some(1)), 4);
        assert_eq!(effective_control_pool_threads(4, None), 4);
    }

    #[test]
    fn typed_auto_cpu_request_uses_external_resolution_without_erasing_auto() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "compute_resources".into(),
            json!({"schema_version":"compute_resources.v1", "cpu":{"threads":"auto"}}),
        );

        assert_eq!(requested_cpu_threads(&problem), None);
        assert_eq!(
            configured_cpu_threads_with_auto_resolution(&problem, Some(7)),
            resolve_auto_cpu_threads(default_cpu_threads(), Some(7))
        );

        problem.problem_meta.runtime_metadata.insert(
            "compute_resources".into(),
            json!({"schema_version":"compute_resources.v1", "cpu":{"threads":3}}),
        );
        assert_eq!(
            configured_cpu_threads_with_auto_resolution(&problem, Some(7)),
            3,
            "an explicit profile count must keep precedence over an auto resolution"
        );
    }

    fn fem_session_runtime_problem() -> fullmag_ir::ProblemIR {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        problem.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: Vec::new(),
            fem_mesh_assets: Vec::new(),
            fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    quadratic_geometry: None,
                    mesh_name: "strip".to_string(),
                    nodes: vec![
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0],
                        [0.0, 0.0, 1.0],
                        [-2.0, -2.0, -2.0],
                        [2.0, -2.0, -2.0],
                        [-2.0, 2.0, -2.0],
                        [-2.0, -2.0, 2.0],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![
                        [0, 1, 2, 3],
                        [4, 5, 6, 7],
                    ]),
                    element_markers: vec![1, 0],
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
                        [0, 1, 2],
                        [4, 5, 6],
                    ]),
                    boundary_markers: vec![1, 99],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
                region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "strip".to_string(),
                    marker: 1,
                }],
                object_region_markers: Vec::new(),
                build_report: None,
            }),
        });
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            json!({
                "device": "auto",
                "precision": "double",
            }),
        );
        problem
    }

    const GAMMA_TABLE_PERIOD_S: f64 = 1.0 / (2.0 * 1.3 * 3e9);
    const GAMMA_RUN_START_S: f64 = 2.5e-9;

    fn fem_gamma_table_case(
        offsets: &[f64],
        automatic: bool,
    ) -> (ProblemIR, ExecutionPlanIR, types::ExecutedRun) {
        let period = GAMMA_TABLE_PERIOD_S;
        let mut problem = fem_session_runtime_problem();
        let metadata = &mut problem.problem_meta.runtime_metadata;
        metadata.insert("active_stage_id".into(), json!("run-1"));
        metadata.insert("stage_start_time_s".into(), json!(GAMMA_RUN_START_S));
        metadata.insert(
            "stage_waveform_origin_time_s".into(),
            json!(GAMMA_RUN_START_S - period),
        );
        metadata.insert(
            "spin_wave_response".into(),
            json!({
                "schema_version": "spin_wave_response.request.v1",
                "analysis": "gamma",
                "response_component": "my",
                "detrend": "linear"
            }),
        );
        problem.field_drives = serde_json::from_value(json!([{
            "id": "test-sinc", "name": "Test sinc", "kind": "regional",
            "amplitude_B_T": MU0, "direction": [0.0, 1.0, 0.0],
            "target": {"kind": "global"}, "spatial_profile": {"kind": "uniform"},
            "waveform": {"kind": "sinc_pulse", "cutoff_hz": 3e9, "t0": period},
            "time_origin": "stage_local", "activation": {"kind": "all_time_evolution"}
        }]))
        .unwrap();
        let mut table = json!({"quantities": ["t", "my", "mz"]});
        if automatic {
            table["sample_period_policy"] =
                json!({"kind": "auto_sinc_cutoff", "nyquist_guard_factor": 1.3});
        } else {
            table["sample_period_s"] = json!(period);
        }
        problem.study.sampling_mut().table_autosave = Some(serde_json::from_value(table).unwrap());
        fullmag_plan::resolve_auto_sampling_for_stage(&mut problem).unwrap();
        let plan = fullmag_plan::plan(&problem).expect("FEM Run with an active global sinc");
        let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
            panic!("expected FEM")
        };
        let initial_magnetization = vec![[0.0, 0.6, 0.8]; fem.mesh.nodes.len()];
        let steps = offsets
            .iter()
            .enumerate()
            .map(|(index, &offset)| {
                let signal = (std::f64::consts::FRAC_PI_2 * offset).sin();
                StepStats {
                    step: index as u64 + 1,
                    time: GAMMA_RUN_START_S + offset * period,
                    my: 0.6 + 0.01 * signal,
                    mz: 0.8 - 0.02 * signal,
                    ..Default::default()
                }
            })
            .collect();
        let executed = types::ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps,
                final_magnetization: vec![],
                completion: None,
            },
            initial_magnetization,
            field_snapshots: vec![],
            field_snapshot_count: 0,
            auxiliary_artifacts: vec![],
            provenance: Default::default(),
        };
        (problem, plan, executed)
    }

    #[test]
    fn gamma_table_clock_selects_observed_adaptive_fem_states_in_half_open_run() {
        let period = GAMMA_TABLE_PERIOD_S;
        for (automatic, terminal_offset) in [(true, 3.9), (false, 4.0), (false, 3.0 + 2e-12)] {
            let offsets = [0.001, 0.54, 1.0, 1.7, 2.0 + 1e-10, 2.8, 3.0, terminal_offset];
            let (problem, plan, mut executed) = fem_gamma_table_case(&offsets, automatic);
            let steps = &executed.result.steps;
            let times: Vec<_> = steps.iter().map(|row| row.time).collect();
            let moments: Vec<_> = steps.iter().map(|row| row.my).collect();
            let error = spin_wave_response::build_gamma_response(&times, &moments, &moments, 1e-6)
                .expect_err("raw adaptive steps cannot be used directly for the FFT");
            assert_eq!(error, "FFT input requires a uniformly sampled time axis");
            executed.result.steps.insert(
                0,
                StepStats {
                    kind: fullmag_quantities::StepDataKind::LegacyUnclassified,
                    time: GAMMA_RUN_START_S,
                    my: -0.5,
                    ..Default::default()
                },
            );

            spin_wave_response::append_requested_spin_wave_artifacts(
                &problem,
                &plan,
                &mut executed,
                terminal_offset * period,
            )
            .expect("adaptive steps include every response clock observation");
            let gamma: spin_wave_response::SpinWaveResponseArtifact =
                serde_json::from_slice(&executed.auxiliary_artifacts[0].bytes).unwrap();
            assert_eq!(executed.result.steps.len(), offsets.len() + 1);
            assert_eq!(gamma.time_s.len(), 4);
            for (index, offset) in [0.0, 1.0, offsets[4], 3.0].into_iter().enumerate() {
                let expected_time = GAMMA_RUN_START_S + offset * period;
                assert!((gamma.time_s[index] - expected_time).abs() < 1e-23);
                let signal = (std::f64::consts::FRAC_PI_2 * offset).sin();
                let my = gamma.response_trace[index] + gamma.reference_m0;
                let mz = gamma.secondary_response_trace[index] + gamma.reference_m0_secondary;
                assert!((my - (0.6 + 0.01 * signal)).abs() < 1e-12);
                assert!((mz - (0.8 - 0.02 * signal)).abs() < 1e-12);
            }
            assert!((gamma.source_trace[0] - 1.0).abs() < 1e-12);
            assert!((gamma.nyquist_hz - 3.9e9).abs() < 1e-4);
            assert!((gamma.frequency_hz[1] - 1.95e9).abs() < 1e-4);
        }
    }

    #[test]
    fn gamma_table_clock_follows_native_fem_steps_at_distinct_nearby_events() {
        let start = GAMMA_RUN_START_S;
        let period = GAMMA_TABLE_PERIOD_S;
        let duration = 3.9 * period;
        let first_tick = start + period;
        let edge = first_tick + 5e-19;
        let (mut problem, _, mut executed) = fem_gamma_table_case(&[], false);
        problem.study.sampling_mut().outputs.clear();
        let mut pulse = problem.field_drives[0].clone();
        pulse.id = "nearby-pulse".into();
        pulse.name = "Nearby pulse".into();
        pulse.time_origin = fullmag_ir::FieldTimeOriginIR::Absolute;
        pulse.waveform = fullmag_ir::TimeDependenceIR::Pulse {
            t_on: edge,
            t_off: start + 2.5 * period,
        };
        problem.field_drives.push(pulse);
        let plan = fullmag_plan::plan(&problem).unwrap();
        let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
            panic!("expected FEM")
        };
        let outputs = runtime_outputs_with_table_autosave(&problem, &plan);
        let events = time_events::build_native_fem_stage_event_schedule(
            &fem.field_drives,
            &fem.solved_antenna_drive_bases,
            &fem.time_stage,
            duration,
            &outputs,
            true,
        )
        .unwrap()
        .times_s;
        assert!(events.contains(&first_tick) && events.contains(&edge));

        let dt_min = 1e-16;
        let bounds = Some((dt_min, 2.0 * period));
        let dt = time_events::native_fem_physical_event_dt(start, edge - start, &events, bounds)
            .expect("step crossing the observation is clipped to the table clock");
        assert_eq!(start + dt, first_tick);
        let short = time_events::native_fem_physical_event_dt(start, period - 5e-19, &events, bounds)
            .expect("two legal steps can reach the table clock");
        assert!(short >= dt_min && first_tick - (start + short) >= dt_min);
        let error = time_events::native_fem_physical_event_dt(first_tick, period, &events, bounds)
            .expect_err("the source edge is closer than one legal adaptive step");
        assert!(error.contains("cannot reach physical event"));

        let mut current = start;
        let end = start + duration;
        while current < end {
            let dt = time_events::native_fem_physical_event_dt(
                current,
                (edge - start).min(end - current),
                &events,
                Some((1e-20, 2.0 * period)),
            )
            .expect("this smaller floor resolves both the pulse edge and the table observation");
            current += dt;
            executed.result.steps.push(StepStats {
                time: current,
                my: 0.6,
                mz: 0.8,
                ..Default::default()
            });
        }
        assert!(executed.result.steps.iter().any(|row| row.time == edge));
        spin_wave_response::append_requested_spin_wave_artifacts(
            &problem, &plan, &mut executed, duration,
        )
        .unwrap();
        let gamma: spin_wave_response::SpinWaveResponseArtifact =
            serde_json::from_slice(&executed.auxiliary_artifacts[0].bytes).unwrap();
        assert_eq!(
            gamma.time_s,
            [start, first_tick, start + 2.0 * period, start + 3.0 * period]
        );
    }

    #[test]
    fn gamma_table_clock_rejects_missing_observation_between_adaptive_steps() {
        for (offsets, missing) in [
            (&[0.1, 1.0, 1.99, 2.01, 3.0, 3.9][..], 2),
            (&[0.1, 1.0, 2.0 + 2e-9, 3.0, 3.9][..], 2),
            (&[0.1, 1.0, 2.0, 2.6][..], 3),
        ] {
            let (problem, plan, mut executed) = fem_gamma_table_case(offsets, true);
            let missing_time = GAMMA_RUN_START_S + f64::from(missing) * GAMMA_TABLE_PERIOD_S;
            executed.result.steps.extend([
                StepStats {
                    kind: fullmag_quantities::StepDataKind::SolverProgress,
                    solver_progress: Some(fullmag_quantities::SolverProgress::FemEigen {
                        metrics: Default::default(),
                    }),
                    time: missing_time,
                    ..Default::default()
                },
                StepStats {
                    kind: fullmag_quantities::StepDataKind::LegacyUnclassified,
                    time: missing_time,
                    ..Default::default()
                },
            ]);
            executed
                .result
                .steps
                .sort_by(|a, b| a.time.total_cmp(&b.time));
            let error = spin_wave_response::append_requested_spin_wave_artifacts(
                &problem,
                &plan,
                &mut executed,
                3.9 * GAMMA_TABLE_PERIOD_S,
            )
            .expect_err("every scheduled observation is required, including the last one");
            assert!(
                error.message.contains(&format!("missing table observation {missing}")),
                "{}",
                error.message
            );
            assert!(executed.auxiliary_artifacts.is_empty());
        }
    }

    #[test]
    fn gamma_table_clock_preserves_unfinished_run_status_and_observations() {
        let (problem, plan, mut executed) = fem_gamma_table_case(&[0.1], true);
        let sample_time = executed.result.steps[0].time;
        for status in [RunStatus::Paused, RunStatus::Cancelled, RunStatus::Failed] {
            executed.result.status = status;
            spin_wave_response::append_requested_spin_wave_artifacts(
                &problem,
                &plan,
                &mut executed,
                3.9 * GAMMA_TABLE_PERIOD_S,
            )
            .expect("unfinished Run retains its original result");
            assert_eq!(executed.result.status, status);
            assert_eq!(executed.result.steps.len(), 1);
            assert_eq!(executed.result.steps[0].time, sample_time);
            assert!(executed.auxiliary_artifacts.is_empty());
        }
    }

    #[test]
    fn gamma_table_clock_preserves_solver_trace_when_no_table_is_requested() {
        let (mut problem, plan, mut executed) = fem_gamma_table_case(&[1.0, 2.0, 3.0, 4.0], false);
        problem.study.sampling_mut().table_autosave = None;
        spin_wave_response::append_requested_spin_wave_artifacts(
            &problem,
            &plan,
            &mut executed,
            4.0 * GAMMA_TABLE_PERIOD_S,
        )
        .expect("legacy clock uses each accepted solver step, including its endpoint");
        let gamma: spin_wave_response::SpinWaveResponseArtifact =
            serde_json::from_slice(&executed.auxiliary_artifacts[0].bytes).unwrap();
        let times: Vec<_> = executed.result.steps.iter().map(|row| row.time).collect();
        assert_eq!(gamma.time_s, times);
    }

    fn fem_cpu_runtime_registry(prefix: &str) -> (std::path::PathBuf, RuntimeRegistry) {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time before unix epoch")
            .as_nanos();
        let temp = std::env::temp_dir().join(format!("{prefix}-{unique}"));
        let cpu_pack = temp.join("runtimes").join("fem-cpu");
        fs::create_dir_all(cpu_pack.join("bin")).expect("create fem cpu runtime");
        fs::write(cpu_pack.join("bin").join("fullmag-fem-cpu-bin"), b"stub")
            .expect("write fem cpu worker");
        fs::write(
            cpu_pack.join("manifest.json"),
            r#"{
                "family": "fem-cpu",
                "version": "0.1.0",
                "worker": "bin/fullmag-fem-cpu-bin",
                "engines": [
                    {
                        "backend": "fem",
                        "device": "cpu",
                        "precision": "double"
                    }
                ]
            }"#,
        )
        .expect("write fem cpu manifest");
        let registry = RuntimeRegistry::discover(&temp.join("runtimes"));
        (temp, registry)
    }

    #[test]
    fn session_runtime_registry_rejects_env_forced_fem_gpu_without_gpu_runtime() {
        let _env_guard = ENV_LOCK.lock().expect("lock env mutex");
        let problem = fem_session_runtime_problem();
        let (temp, registry) =
            fem_cpu_runtime_registry("fullmag-session-runtime-env-forced-fem-gpu");

        unsafe {
            std::env::set_var("FULLMAG_FEM_EXECUTION", "gpu");
        }
        let result = resolve_session_runtime_with_registry(&problem, Some(&registry));
        unsafe {
            std::env::remove_var("FULLMAG_FEM_EXECUTION");
        }
        fs::remove_dir_all(&temp).expect("remove temp runtime tree");

        let err = result.expect_err("forced FEM GPU must not silently fall back to CPU registry");
        assert!(
            err.message
                .contains("no advertised FEM runtime matches device=gpu"),
            "{}",
            err.message
        );
    }

    #[test]
    fn session_runtime_registry_uses_native_fem_engine_ids_for_auto_gpu_fallback() {
        let _env_guard = ENV_LOCK.lock().expect("lock env mutex");
        unsafe {
            std::env::remove_var("FULLMAG_FEM_EXECUTION");
        }
        let problem = fem_session_runtime_problem();
        let (temp, registry) =
            fem_cpu_runtime_registry("fullmag-session-runtime-auto-fem-fallback");

        let runtime = resolve_session_runtime_with_registry(&problem, Some(&registry))
            .expect("auto FEM registry should resolve CPU fallback");
        fs::remove_dir_all(&temp).expect("remove temp runtime tree");

        assert_eq!(
            runtime.resolved_engine_id.as_deref(),
            Some("fem_cpu_native")
        );
        let fallback = runtime
            .resolved_fallback
            .expect("auto GPU miss should remain visible");
        assert_eq!(fallback.original_engine, "fem_native_gpu");
        assert_eq!(fallback.fallback_engine, "fem_cpu_native");
        assert_eq!(fallback.reason, "native_fem_gpu_unavailable");
    }

    /// A frequency response with `auto` in its plan that the production GPU
    /// solver cannot run, because of its element order.
    fn auto_frequency_response_without_gpu_support(
    ) -> (fullmag_ir::ProblemIR, fullmag_ir::ExecutionPlanIR) {
        let problem = fem_frequency_response_validation_problem(vec![1.0e9]);
        let mut plan = fullmag_plan::plan(&problem).expect("frequency response should plan");
        let response = topology_guard_frequency_plan_mut(&mut plan);
        assert_eq!(response.requested_device, fullmag_ir::ExecutionDevice::Auto);
        response.fe_order = 2;
        (problem, plan)
    }

    /// What a route selects for a FEM plan when a GPU is usable. Only the
    /// registry route names a runtime family.
    fn selected_fem_gpu_engine(family: Option<&str>) -> dispatch::DispatchEngineResolution {
        dispatch::DispatchEngineResolution {
            engine: dispatch::DispatchEngine::Fem(dispatch::FemEngine::NativeGpu),
            fallback: None,
            runtime_family: family.map(str::to_string),
            worker: family.map(str::to_string),
            resolved_backend: "fem".to_string(),
            resolved_device: "gpu".to_string(),
            resolved_precision: "double".to_string(),
            fem_crossover_decision: None,
        }
    }

    const EXPLICIT_FEM_GPU_ENVIRONMENTS: [(&str, &str); 3] = [
        ("FULLMAG_FEM_EXECUTION", "gpu"),
        ("FULLMAG_FEM_EXECUTION", "cuda"),
        ("FULLMAG_FEM_ALL_IN_GPU", "1"),
    ];

    #[test]
    fn auto_frequency_response_takes_the_cpu_only_for_an_effective_auto_request() {
        let (authored, mut plan) = auto_frequency_response_without_gpu_support();
        let response = topology_guard_frequency_plan_mut(&mut plan);
        let reason =
            frequency_response::production_gpu_frequency_response_rejection_reason(response)
                .expect("the production GPU solver supports P1 meshes only");
        let assert_refused = |error: RunError, source: &str| {
            for part in [source, reason, "fallback=none"] {
                assert!(error.message.contains(part), "{part}: {}", error.message);
            }
        };

        for mode in [
            fullmag_ir::ExecutionMode::Strict,
            fullmag_ir::ExecutionMode::Extended,
            fullmag_ir::ExecutionMode::Hybrid,
        ] {
            let mut problem = authored.clone();
            problem.validation_profile.execution_mode = mode;
            let mut launched = problem.clone();
            launched.problem_meta.runtime_metadata.insert(
                "runtime_device_override".to_string(),
                json!({"device": "gpu", "source": "managed_launcher"}),
            );

            // The registry route and the direct route end with the same step.
            for family in [Some("fem-gpu"), None] {
                {
                    let _env = FemSelectionEnvGuard::pin(&[]);
                    let resolved = dispatch::apply_frequency_response_gpu_limits(
                        &problem,
                        response,
                        selected_fem_gpu_engine(family),
                    )
                    .expect("an effective auto request may use the CPU");
                    assert_eq!(
                        resolved.engine,
                        dispatch::DispatchEngine::Fem(dispatch::FemEngine::CpuNative)
                    );
                    assert_eq!(resolved.resolved_device, "cpu");
                    assert_eq!(resolved.runtime_family, None);
                    assert_eq!(resolved.worker, None);
                    let fallback = resolved.fallback.expect("the fallback must stay visible");
                    assert!(fallback.occurred);
                    assert_eq!(fallback.reason, reason);
                    assert_eq!(
                        fallback.original_engine,
                        "fem_frequency_response_production_gpu"
                    );
                    assert_eq!(
                        fallback.fallback_engine,
                        "fem_frequency_response_production_cpu"
                    );

                    let error = dispatch::apply_frequency_response_gpu_limits(
                        &launched,
                        response,
                        selected_fem_gpu_engine(family),
                    )
                    .expect_err("a launcher GPU request must not take the CPU");
                    assert_refused(error, "launcher or execution plan (device=gpu)");
                }
                for variable in EXPLICIT_FEM_GPU_ENVIRONMENTS {
                    let _env = FemSelectionEnvGuard::pin(&[variable]);
                    let error = dispatch::apply_frequency_response_gpu_limits(
                        &problem,
                        response,
                        selected_fem_gpu_engine(family),
                    )
                    .expect_err("a GPU environment must not take the CPU");
                    assert_refused(
                        error,
                        "environment (FULLMAG_FEM_EXECUTION or FULLMAG_FEM_ALL_IN_GPU)",
                    );
                }
            }
        }
    }

    #[test]
    fn frequency_response_run_never_turns_a_gpu_request_into_a_cpu_run() {
        let (problem, mut plan) = auto_frequency_response_without_gpu_support();
        let response = topology_guard_frequency_plan_mut(&mut plan);
        {
            let _env = FemSelectionEnvGuard::pin(&[]);
            assert!(!resolve_fem_frequency_response_use_gpu(&problem, response)
                .expect("an effective auto request may use the CPU"));
        }
        for variable in EXPLICIT_FEM_GPU_ENVIRONMENTS {
            let _env = FemSelectionEnvGuard::pin(&[variable]);
            response.fe_order = 2;
            let error = resolve_fem_frequency_response_use_gpu(&problem, response)
                .expect_err("the production GPU solver cannot run this plan");
            assert!(
                error.message.contains("cannot run this plan"),
                "{}",
                error.message
            );
            // The GPU solver supports this plan. Without a usable GPU the
            // request is an error, with one the run uses it.
            response.fe_order = 1;
            assert!(!matches!(
                resolve_fem_frequency_response_use_gpu(&problem, response),
                Ok(false)
            ));
        }
    }

    #[test]
    fn frequency_response_gpu_limits_keep_bound_and_coupled_plans() {
        let (problem, mut plan) = auto_frequency_response_without_gpu_support();
        let response = topology_guard_frequency_plan_mut(&mut plan);
        let _env = FemSelectionEnvGuard::pin(&[("FULLMAG_FEM_EXECUTION", "gpu")]);

        // The coupled solver has its own GPU lane and its own limits.
        response.include_mechanics = true;
        let resolved = dispatch::apply_frequency_response_gpu_limits(
            &problem,
            response,
            selected_fem_gpu_engine(None),
        )
        .expect("the limits of the magnetic solver do not apply to a coupled plan");
        assert_eq!(
            resolved.engine,
            dispatch::DispatchEngine::Fem(dispatch::FemEngine::NativeGpu)
        );
        // An `auto` coupled plan keeps the GPU too, so the report matches the run.
        {
            drop(_env);
            let _auto = FemSelectionEnvGuard::pin(&[]);
            let resolved = dispatch::apply_frequency_response_gpu_limits(
                &problem,
                response,
                selected_fem_gpu_engine(None),
            )
            .expect("the limits of the magnetic solver do not apply to a coupled plan");
            assert_eq!(
                resolved.engine,
                dispatch::DispatchEngine::Fem(dispatch::FemEngine::NativeGpu)
            );
            assert!(resolved.fallback.is_none());
        }
        let _env = FemSelectionEnvGuard::pin(&[("FULLMAG_FEM_EXECUTION", "gpu")]);
        response.include_mechanics = false;

        // The executor checks the limits of a plan that is bound to the GPU.
        response.requested_device = fullmag_ir::ExecutionDevice::Gpu;
        let resolved = dispatch::apply_frequency_response_gpu_limits(
            &problem,
            response,
            selected_fem_gpu_engine(None),
        )
        .expect("a bound plan keeps its engine");
        assert_eq!(
            resolved.engine,
            dispatch::DispatchEngine::Fem(dispatch::FemEngine::NativeGpu)
        );
        assert!(resolve_fem_frequency_response_use_gpu(&problem, response)
            .expect("a plan bound to the GPU needs no probe"));
        response.requested_device = fullmag_ir::ExecutionDevice::Cpu;
        assert!(!resolve_fem_frequency_response_use_gpu(&problem, response)
            .expect("a plan bound to the CPU needs no probe"));
    }

    #[test]
    fn exported_request_of_a_bound_frequency_response_ignores_the_environment() {
        let (mut problem, mut plan) = auto_frequency_response_without_gpu_support();
        problem.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
        for (device, environment, expected) in [
            (fullmag_ir::ExecutionDevice::Gpu, "cpu", "gpu"),
            (fullmag_ir::ExecutionDevice::Cpu, "gpu", "cpu"),
            (fullmag_ir::ExecutionDevice::Auto, "cpu", "cpu"),
        ] {
            topology_guard_frequency_plan_mut(&mut plan).requested_device = device;
            let _env = FemSelectionEnvGuard::pin(&[("FULLMAG_FEM_EXECUTION", environment)]);
            let request = artifacts::effective_execution_request(&problem, &plan);
            assert_eq!(request.device, expected, "{device:?} {environment}");
        }
    }

    #[test]
    fn resolved_fallback_is_attached_to_execution_provenance_before_artifacts() {
        let fallback = ResolvedFallback {
            occurred: true,
            original_engine: "fem_native_gpu".to_string(),
            fallback_engine: "fem_cpu_native".to_string(),
            reason: "native_fem_gpu_unavailable".to_string(),
            message: "native FEM GPU unavailable in test".to_string(),
        };
        let mut executed = types::ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps: Vec::new(),
                final_magnetization: Vec::new(),
                completion: None,
            },
            initial_magnetization: Vec::new(),
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: Vec::new(),
            provenance: ExecutionProvenance {
                execution_engine: "fem_cpu_native".to_string(),
                precision: "double".to_string(),
                ..ExecutionProvenance::default()
            },
        };

        attach_resolved_fallback_to_executed_run(&mut executed, Some(fallback.clone()));

        assert_eq!(executed.provenance.resolved_fallback, Some(fallback));
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn imported_geometry_fdm_cuda_matches_cpu_reference_when_cuda_is_available() {
        if !native_fdm::is_cuda_available() {
            eprintln!(
                "skipping imported-geometry CUDA parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.geometry.entries = vec![GeometryEntryIR::ImportedGeometry {
            name: "mesh".to_string(),
            source: "examples/nanoflower.stl".to_string(),
            format: "stl".to_string(),
            scale: fullmag_ir::ImportedGeometryScaleIR::Uniform(1.0),
        }];
        problem.regions[0].geometry = "mesh".to_string();
        problem.geometry_assets = Some(GeometryAssetsIR {
            fdm_grid_assets: vec![FdmGridAssetIR {
                geometry_name: "mesh".to_string(),
                cells: [4, 2, 1],
                cell_size: [2e-9, 2e-9, 2e-9],
                origin: [-4e-9, -2e-9, -1e-9],
                active_mask: vec![true, true, true, true, false, false, false, false],
            }],
            fem_mesh_assets: vec![],
            fem_domain_mesh_asset: None,
        });
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Demag {
                realization: fullmag_ir::RequestedFemDemagIR::Auto,
            },
        ];
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            json!({
                "backend": "fdm",
                "device": "cuda",
                "gpu_count": 1,
                "execution_mode": "strict",
                "execution_precision": "double",
            }),
        );

        let plan = fullmag_plan::plan(&problem).expect("plan imported geometry");
        let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
            panic!("expected FDM plan");
        };

        let cpu = dispatch::execute_fdm(
            dispatch::FdmEngine::CpuReference,
            fdm,
            2e-13,
            &plan.output_plan.outputs,
            None,
            None,
        )
        .expect("cpu run");
        let cuda = dispatch::execute_fdm(
            dispatch::FdmEngine::CudaFdm,
            fdm,
            2e-13,
            &plan.output_plan.outputs,
            None,
            None,
        )
        .expect("cuda run");

        let cpu_final = cpu.result.steps.last().expect("cpu final step");
        let cuda_final = cuda.result.steps.last().expect("cuda final step");

        let e_total_rel = (cuda_final.e_total - cpu_final.e_total).abs() / cpu_final.e_total.abs();
        let e_demag_rel =
            (cuda_final.e_demag - cpu_final.e_demag).abs() / cpu_final.e_demag.abs().max(1e-30);
        let max_h_eff_rel =
            (cuda_final.max_h_eff - cpu_final.max_h_eff).abs() / cpu_final.max_h_eff.abs();

        assert!(
            e_total_rel < 1e-3,
            "imported geometry total energy drift too large: cpu={} cuda={} rel={}",
            cpu_final.e_total,
            cuda_final.e_total,
            e_total_rel
        );
        assert!(
            e_demag_rel < 1e-3,
            "imported geometry demag energy drift too large: cpu={} cuda={} rel={}",
            cpu_final.e_demag,
            cuda_final.e_demag,
            e_demag_rel
        );
        assert!(
            max_h_eff_rel < 1e-3,
            "imported geometry max|H_eff| drift too large: cpu={} cuda={} rel={}",
            cpu_final.max_h_eff,
            cuda_final.max_h_eff,
            max_h_eff_rel
        );

        assert_eq!(
            cpu.result.final_magnetization.len(),
            cuda.result.final_magnetization.len(),
            "final magnetization length mismatch"
        );
        for (index, (cpu_m, cuda_m)) in cpu
            .result
            .final_magnetization
            .iter()
            .zip(cuda.result.final_magnetization.iter())
            .enumerate()
        {
            let err = ((cpu_m[0] - cuda_m[0]).abs())
                .max((cpu_m[1] - cuda_m[1]).abs())
                .max((cpu_m[2] - cuda_m[2]).abs());
            assert!(
                err < 5e-4,
                "final magnetization drift too large at cell {index}: cpu={:?} cuda={:?}",
                cpu_m,
                cuda_m
            );
        }
    }

    #[test]
    fn random_initial_relaxes_with_decreasing_energy() {
        let random_m0 = fullmag_plan::generate_random_unit_vectors(42, 16);

        let plan = FdmPlanIR {
            initial_magnetization: random_m0,
            ..make_test_plan()
        };

        let result = run_reference_fdm(&plan, 5e-12, &[]).expect("run should succeed");

        assert_eq!(result.status, RunStatus::Completed);
        let first_energy = result.steps.first().unwrap().e_ex;
        let last_energy = result.steps.last().unwrap().e_ex;
        assert!(
            last_energy <= first_energy,
            "exchange energy should decrease during relaxation: {} -> {}",
            first_energy,
            last_energy
        );
    }

    #[test]
    fn exchange_energy_respects_planned_material_parameters() {
        let random_m0 = fullmag_plan::generate_random_unit_vectors(42, 16);
        let base_plan = FdmPlanIR {
            initial_magnetization: random_m0.clone(),
            ..make_test_plan()
        };
        let stronger_exchange_plan = FdmPlanIR {
            initial_magnetization: random_m0,
            material: FdmMaterialIR {
                exchange_stiffness: base_plan.material.exchange_stiffness * 2.0,
                ..base_plan.material.clone()
            },
            ..make_test_plan()
        };

        let base_result =
            run_reference_fdm(&base_plan, 1e-14, &[]).expect("base run should succeed");
        let stronger_result = run_reference_fdm(&stronger_exchange_plan, 1e-14, &[])
            .expect("scaled run should succeed");

        let base_initial = base_result.steps.first().unwrap().e_ex;
        let stronger_initial = stronger_result.steps.first().unwrap().e_ex;
        let ratio = stronger_initial / base_initial;
        assert!(
            (ratio - 2.0).abs() < 1e-9,
            "exchange energy should scale with A: got ratio {}",
            ratio
        );
    }

    #[test]
    fn fdm_checkpoint_only_rejects_scheduled_outputs_and_preserves_terminal_state() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({"device": "cpu", "source": "qualification_fixture"}),
        );
        let with_outputs = fullmag_plan::plan(&problem).expect("bootstrap plan");
        assert!(validate_fdm_checkpoint_only(&problem, &with_outputs).is_err());

        let sampling = problem.study.sampling_mut();
        sampling.outputs.clear();
        sampling.stage_autosave = None;
        sampling.table_autosave = None;
        let plan = fullmag_plan::plan(&problem).expect("state-only plan");
        let mut observed_step = 0;
        let state_only = run_planned_fdm_checkpoint_only(&problem, &plan, 2e-13, None, |update| {
            observed_step = observed_step.max(update.stats.step);
            StepAction::Continue
        })
        .expect("state-only run");
        let work_dir =
            std::env::temp_dir().join(format!("fullmag-state-only-{}", uuid::Uuid::new_v4()));
        let standard =
            run_planned_problem(&problem, &plan, 2e-13, &work_dir).expect("standard run");
        fs::remove_dir_all(&work_dir).expect("remove private test results");

        assert_eq!(state_only.status, RunStatus::Completed);
        assert!(observed_step > 0);
        assert_eq!(
            state_only.steps.last().unwrap().step,
            standard.steps.last().unwrap().step
        );
        assert_eq!(state_only.final_magnetization, standard.final_magnetization);
    }

    #[test]
    fn accepted_static_probe_publishes_the_initial_state_without_step_recovery() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.study.sampling_mut().outputs.clear();
        let metadata = &mut problem.problem_meta.runtime_metadata;
        metadata.insert("runtime_selection".into(), serde_json::json!({"device":"cpu"}));
        metadata.insert("stage_start_time_s".into(), serde_json::json!(4e-12));
        metadata.insert(fullmag_ir::STATIC_FIELD_PROBE_KEY.into(), serde_json::json!({"quantity":"H_ex"}));
        let plan = fullmag_plan::plan(&problem).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let run = |recovery| run_with_accepted_step_recovery(
            &problem, &plan, None, 0.0, dir.path(), dir.path(),
            LiveFieldCadence::every_n_steps(1), &DisplaySelectionState::default,
            None, recovery, |_| StepAction::Continue,
        );
        let recovery = solver_recovery::StepRecovery::for_test(dir.path());
        let result = run(recovery.clone()).unwrap();
        assert_eq!(result.status, RunStatus::Completed);
        assert_eq!(result.steps.len(), 1);
        assert_eq!(result.steps[0].step, 0);
        let pycore = serde_json::to_value(&result).unwrap();
        assert_eq!(pycore["steps"][0]["step"], 0);
        assert_eq!(pycore["steps"][0]["time"], 4e-12);
        assert_eq!(pycore["steps"][0]["dt"], 0.0);
        let trace = std::fs::read_to_string(dir.path().join("scalars.csv")).unwrap();
        let mut rows = trace.lines().skip(1);
        let mut row = rows.next().unwrap().split(',');
        assert_eq!(row.next(), Some("0"));
        assert_eq!(row.next().unwrap().parse::<f64>().unwrap(), 4e-12);
        assert_eq!(row.next().unwrap().parse::<f64>().unwrap(), 0.0);
        assert!(rows.next().is_none());
        let snapshot: FdmCpuAcceptedStateSnapshotV1 = serde_json::from_slice(
            &std::fs::read(dir.path().join(FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE)).unwrap(),
        ).unwrap();
        snapshot.validate().unwrap();
        assert_eq!(snapshot.clock, ObservationClock {
            accepted_step: 0, time_seconds: 4e-12, dt_seconds: None,
        });
        let metadata: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.path().join("metadata.json")).unwrap(),
        ).unwrap();
        assert_eq!(metadata["static_field_probe"]["time_s"], 4e-12);
        assert_eq!(metadata["accepted_solver_steps"], 0);
        assert_eq!(metadata["scalar_rows"], 1);
        assert!(metadata.get("solver_resume").is_none());

        recovery.save(1, 5e-12, &true).unwrap();
        let error = run(recovery.resume_for_test()).unwrap_err();
        assert!(error.message.contains("static_field_probe cannot resume"));
    }

    #[test]
    fn run_problem_streams_artifacts_and_preserves_layout() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cpu", "source": "qualification_fixture"}),
        );
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-artifacts-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        let result = run_problem(&problem, 2e-13, &output_dir).expect("run_problem should succeed");
        assert_eq!(result.status, RunStatus::Completed);
        assert!(output_dir.join("scalars.csv").is_file());
        assert!(output_dir.join("m_initial.json").is_file());
        assert!(output_dir.join("m_final.json").is_file());
        assert!(output_dir.join("fields/m/step_000000.json").is_file());
        assert!(output_dir.join("fields/m/step_000002.json").is_file());
        assert!(output_dir.join("fields/H_ex/step_000000.json").is_file());
        assert!(output_dir.join("fields/H_ex/step_000002.json").is_file());

        let metadata: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(output_dir.join("metadata.json"))
                .expect("metadata.json should be readable"),
        )
        .expect("metadata should parse");
        assert_eq!(metadata["field_snapshots"].as_u64(), Some(4));
        assert_eq!(metadata["scalar_rows"].as_u64(), Some(2));
        let evaluation = &metadata["execution_provenance"]["fdm_cpu_evaluation_telemetry"];
        assert_eq!(
            evaluation["schema_version"],
            "fullmag.fdm.cpu.evaluation.v1"
        );
        assert_eq!(
            evaluation["minimal_step_count"].as_u64().unwrap_or(0)
                + evaluation["full_step_count"].as_u64().unwrap_or(0),
            2
        );

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[test]
    fn public_interactive_runtime_publishes_one_completed_update_last() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem
            .problem_meta
            .runtime_metadata
            .insert("runtime_selection".to_string(), json!({"device": "cpu"}));
        let plan = fullmag_plan::plan(&problem).expect("CPU FDM fixture should plan");
        let mut runtime = create_planned_interactive_runtime(&problem, &plan, None)
            .expect("CPU interactive runtime should build");
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-public-terminal-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let display_selection = || {
            let mut state = DisplaySelectionState::default();
            state.selection.quantity = "E_total".to_string();
            state.selection.kind = DisplayKind::GlobalScalar;
            state
        };
        let mut updates = Vec::new();

        let result = run_planned_problem_with_interactive_runtime_live_preview_interruptible(
            &mut runtime,
            &problem,
            &plan,
            2e-13,
            &output_dir,
            u64::MAX,
            &display_selection,
            None,
            |update| {
                updates.push(update);
                StepAction::Continue
            },
        )
        .expect("public interactive runtime should complete");

        assert_eq!(result.status, RunStatus::Completed);
        assert_eq!(updates.iter().filter(|update| update.finished).count(), 1);
        let terminal = updates.last().expect("runtime should publish updates");
        assert!(terminal.finished, "completed update must be published last");
        let final_stats = result
            .steps
            .last()
            .expect("completed run should report stats");
        assert_eq!(terminal.stats.step, final_stats.step);
        assert_eq!(terminal.stats.time, final_stats.time);
        assert_eq!(
            terminal.magnetization.as_deref(),
            Some(
                result
                    .final_magnetization
                    .iter()
                    .flat_map(|value| value.iter().copied())
                    .collect::<Vec<_>>()
                    .as_slice()
            )
        );
        assert!(terminal
            .cached_preview_fields
            .as_ref()
            .is_some_and(|fields| fields.iter().any(|field| field.quantity == "eden_total")));

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[test]
    fn public_live_preview_wrapper_publishes_complete_terminal_field_fragments() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem
            .problem_meta
            .runtime_metadata
            .insert("runtime_selection".to_string(), json!({"device": "cpu"}));
        problem.energy_terms.push(fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        });
        let plan = fullmag_plan::plan(&problem).expect("CPU FDM fixture should plan");
        let expected_terminal_quantities = match &plan.backend_plan {
            BackendPlanIR::Fdm(fdm) => crate::quantities::active_fdm_preview_quantities(
                dispatch::FdmEngine::CpuReference,
                fdm,
                &crate::quantities::field_materialization_quantity_ids(),
            )
            .into_iter()
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>(),
            other => panic!("CPU FDM fixture resolved to unexpected plan: {other:?}"),
        };
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-public-live-preview-terminal-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let display_selection = DisplaySelectionState::default;
        let mut updates = Vec::new();

        let result = run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_fem_mesh_identity_and_autosave_root(
            &problem,
            &plan,
            None,
            2e-13,
            &output_dir,
            &output_dir,
            LiveFieldCadence::every_n_steps(1),
            &display_selection,
            None,
            true,
            |update| {
                updates.push(update);
                StepAction::Continue
            },
        )
        .expect("public live-preview wrapper should complete");

        assert_eq!(result.status, RunStatus::Completed);
        assert_eq!(updates.iter().filter(|update| update.finished).count(), 1);
        let terminal_fragments = updates
            .iter()
            .filter(|update| update.terminal_field_snapshot)
            .collect::<Vec<_>>();
        assert_eq!(
            terminal_fragments.len(),
            expected_terminal_quantities.len(),
            "terminal capture must emit exactly one complete quantity fragment per active field"
        );
        let final_stats = result
            .steps
            .last()
            .expect("completed run should report stats");
        let expected_m = result
            .final_magnetization
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect::<Vec<_>>();
        let expected_m_digest = live_preview_values_sha256(&expected_m);
        let mut observed_terminal_quantities = std::collections::BTreeSet::new();
        for update in &terminal_fragments {
            assert_eq!(update.stats.step, final_stats.step);
            assert_eq!(update.stats.time, final_stats.time);
            assert_eq!(
                update.magnetization.as_deref(),
                Some(expected_m.as_slice()),
                "each terminal field fragment must carry the same final magnetization"
            );
            assert_eq!(
                live_preview_values_sha256(
                    update
                        .magnetization
                        .as_deref()
                        .expect("terminal fragment magnetization")
                ),
                expected_m_digest
            );
            let fields = update
                .cached_preview_fields
                .as_ref()
                .expect("terminal fragment must carry its field");
            assert_eq!(fields.len(), 1);
            let field = &fields[0];
            assert!(
                observed_terminal_quantities.insert(field.quantity.clone()),
                "terminal quantity was emitted more than once: {}",
                field.quantity
            );
            assert_eq!(field.source_step, final_stats.step);
            assert_eq!(field.source_time_seconds, Some(final_stats.time));
            assert!(field.materialized_at_unix_ms > 0);
            assert!(!field.auto_downscaled);
            if field.quantity == "m" {
                assert_eq!(field.vector_field_values, expected_m);
            }
        }
        assert_eq!(observed_terminal_quantities, expected_terminal_quantities);

        let terminal = updates
            .last()
            .expect("completed run should publish a terminal update");
        assert!(terminal.finished, "completed update must be published last");
        assert_eq!(terminal.stats.step, final_stats.step);
        assert_eq!(terminal.stats.time, final_stats.time);
        assert_eq!(terminal.magnetization.as_deref(), Some(expected_m.as_slice()));
        let final_field = terminal
            .cached_preview_fields
            .as_ref()
            .expect("completed update should retain the final terminal fragment");
        assert_eq!(final_field.len(), 1);
        assert!(expected_terminal_quantities.contains(&final_field[0].quantity));
        assert_eq!(final_field[0].source_step, final_stats.step);
        assert_eq!(final_field[0].source_time_seconds, Some(final_stats.time));

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[test]
    fn public_interactive_runtime_does_not_publish_terminal_update_after_pause_or_cancel() {
        for (action, expected_status, label) in [
            (StepAction::Pause, RunStatus::Paused, "paused"),
            (StepAction::Stop, RunStatus::Cancelled, "cancelled"),
        ] {
            let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
            problem
                .problem_meta
                .runtime_metadata
                .insert("runtime_selection".to_string(), json!({"device": "cpu"}));
            let plan = fullmag_plan::plan(&problem).expect("CPU FDM fixture should plan");
            let mut runtime = create_planned_interactive_runtime(&problem, &plan, None)
                .expect("CPU interactive runtime should build");
            let unique_suffix = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock drift")
                .as_nanos();
            let output_dir = std::env::temp_dir().join(format!(
                "fullmag-runner-public-{label}-{}-{}",
                std::process::id(),
                unique_suffix
            ));
            let display_selection = || {
                let mut state = DisplaySelectionState::default();
                state.selection.quantity = "E_total".to_string();
                state.selection.kind = DisplayKind::GlobalScalar;
                state
            };
            let mut updates = Vec::new();

            let result = run_planned_problem_with_interactive_runtime_live_preview_interruptible(
                &mut runtime,
                &problem,
                &plan,
                2e-13,
                &output_dir,
                u64::MAX,
                &display_selection,
                None,
                |update| {
                    updates.push(update);
                    action
                },
            )
            .expect("public interactive runtime should stop cleanly");

            assert_eq!(result.status, expected_status);
            assert_eq!(
                updates.len(),
                1,
                "{label} must not append a terminal callback"
            );
            assert!(!updates[0].finished);

            fs::remove_dir_all(&output_dir)
                .expect("temporary artifact directory should be removable");
        }
    }

    #[cfg(not(feature = "cuda"))]
    #[test]
    fn auto_fdm_batch_run_persists_unavailable_cuda_fallback() {
        let _guard = ENV_LOCK.lock().expect("lock FDM execution environment");
        unsafe {
            std::env::remove_var("FULLMAG_FDM_EXECUTION");
        }
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        // Positive fallback coverage requires an authored mode that permits fallback.
        problem.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
        problem
            .problem_meta
            .runtime_metadata
            .insert("runtime_selection".to_string(), json!({"device": "auto"}));
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-auto-fdm-fallback-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        let result = run_problem(&problem, 2e-13, &output_dir)
            .expect("auto FDM should execute on the CPU when CUDA is unavailable");
        assert_eq!(result.status, RunStatus::Completed);

        let metadata: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(output_dir.join("metadata.json"))
                .expect("metadata.json should be readable"),
        )
        .expect("metadata should parse");
        let fallback = &metadata["execution_provenance"]["resolved_fallback"];
        assert_eq!(fallback["original_engine"], "fdm_cuda");
        assert_eq!(fallback["fallback_engine"], "fdm_cpu_reference");
        assert_eq!(fallback["reason"], "fdm_cuda_unavailable");

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[cfg(not(feature = "cuda"))]
    #[test]
    fn auto_fdm_live_run_persists_unavailable_cuda_fallback() {
        let _guard = ENV_LOCK.lock().expect("lock FDM execution environment");
        unsafe {
            std::env::remove_var("FULLMAG_FDM_EXECUTION");
        }
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        // Positive fallback coverage requires an authored mode that permits fallback.
        problem.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
        problem
            .problem_meta
            .runtime_metadata
            .insert("runtime_selection".to_string(), json!({"device": "auto"}));
        let plan = fullmag_plan::plan(&problem).expect("auto FDM should plan");
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-auto-fdm-live-fallback-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        let result =
            run_planned_problem_with_callback(&problem, &plan, 2e-13, &output_dir, 1, |_| {
                StepAction::Continue
            })
            .expect("live auto FDM should execute on the CPU when CUDA is unavailable");
        assert_eq!(result.status, RunStatus::Completed);

        let metadata: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(output_dir.join("metadata.json"))
                .expect("metadata.json should be readable"),
        )
        .expect("metadata should parse");
        let fallback = &metadata["execution_provenance"]["resolved_fallback"];
        assert_eq!(fallback["original_engine"], "fdm_cuda");
        assert_eq!(fallback["fallback_engine"], "fdm_cpu_reference");
        assert_eq!(fallback["reason"], "fdm_cuda_unavailable");

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[cfg(not(feature = "fem-native"))]
    #[test]
    fn fem_frequency_response_plan_runs_dense_validation_and_writes_response_bundle() {
        let _env = FemSelectionEnvGuard::pin(&[]);
        let _oscillator = crate::frequency_response::lifecycle_test_oscillator::LifecycleTestOscillatorGuard::enable();
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        problem.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: None,
            fem: Some(fullmag_ir::FemHintsIR {
                p2_formulation: None,
                geometry_order: None,
                gpu_bb_preconditioner: None,
                order: 1,
                hmax: 2e-9,
                mesh: Some("meshes/unit_tet.msh".to_string()),
                demag_solver_policy: None,
            }),
            hybrid: None,
        });
        problem.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: Vec::new(),
            fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
                geometry_name: "strip".to_string(),
                mesh_source: Some("meshes/unit_tet.msh".to_string()),
                mesh: Some(fullmag_ir::MeshIR {
                    quadratic_geometry: None,
                    mesh_name: "strip".to_string(),
                    nodes: vec![
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0],
                        [0.0, 0.0, 1.0],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                    element_markers: vec![1],
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                    boundary_markers: vec![1],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
            }],
            fem_domain_mesh_asset: None,
        });
        problem.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        problem.study = fullmag_ir::StudyIR::FrequencyResponse {
            dynamics: problem.study.dynamics().clone(),
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
                include_demag: false,
            },
            equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
            k_sampling: Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            }),
            normalization: fullmag_ir::FrequencyResponseNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Include,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
            excitation: fullmag_ir::FrequencyExcitationIR {
                field_au_per_m: [0.0, 0.0, 1.0],
                phase_rad: 0.0,
                spatial_profile: None,
            },
            frequencies_hz: fullmag_ir::FrequencySweepIR {
                values_hz: vec![1.0e9, 2.0e9],
            },
            solver_policy: Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
                method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference),
                preconditioner: None,
                preconditioner_workspace_bytes: None,
                rtol: None,
                max_iterations: None,
                restart_iterations: None,
            }),
            sampling: fullmag_ir::SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![fullmag_ir::OutputIR::FrequencyResponseOutput {
                    observable: fullmag_ir::FrequencyResponseOutputIR::SusceptibilityTensor,
                }],
            },
            include_mechanics: false,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
        };
        let plan = fullmag_plan::plan(&problem).expect("frequency response should plan");
        assert!(matches!(
            plan.backend_plan,
            fullmag_ir::BackendPlanIR::FemFrequencyResponse(_)
        ));
        let runtime = resolve_planned_runtime_engine(&problem, &plan)
            .expect("frequency response validation runtime should resolve");
        assert_eq!(runtime.backend_family, "fem_frequency_response");
        assert_eq!(runtime.engine_id, "fem_frequency_response_dense_validation");
        let capabilities = resolve_planned_runtime_capabilities(&problem, &plan)
            .expect("frequency response validation capabilities should resolve");
        assert_eq!(
            capabilities.engine_id.as_str(),
            "fem_frequency_response_dense_validation"
        );
        assert!(!capabilities.supports_frequency_response);
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        let result = run_planned_problem(&problem, &plan, 0.0, &output_dir)
            .expect("frequency response validation runner should write artifacts");

        assert_eq!(result.status, RunStatus::Completed);
        let sweep_path = output_dir.join("response/magnetic_response_sweep.v1.json");
        let manifest_path = output_dir.join("response/artifact_manifest.json");
        let diagnostics_path = output_dir.join("response/diagnostics/solver.v1.json");
        let family_manifest_path = output_dir.join("frequency_domain/manifest.v1.json");
        assert!(sweep_path.is_file());
        assert!(manifest_path.is_file());
        assert!(diagnostics_path.is_file());
        assert!(family_manifest_path.is_file());
        assert!(output_dir
            .join("response/frequency_points/frequency_0001.json")
            .is_file());
        assert!(output_dir
            .join("response/field_payloads/frequency_0001/vector.bin")
            .is_file());
        let sweep: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(sweep_path).expect("response sweep should be readable"),
        )
        .expect("response sweep should parse");
        assert_eq!(sweep["schema_version"], "magnetic_response_sweep.v1");
        assert_eq!(
            sweep["backend_engine_id"],
            "runner.dense_block_real_validation"
        );
        assert_eq!(sweep["point_count"], 2);
        assert_eq!(sweep["points"][0]["frequency_hz"], 1.0e9);
        let diagnostics: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(diagnostics_path).expect("response diagnostics should be readable"),
        )
        .expect("response diagnostics should parse");
        assert_eq!(
            diagnostics["schema_version"],
            "frequency_domain_response_diagnostics.v1"
        );
        assert_eq!(diagnostics["status"], "completed");
        assert_eq!(diagnostics["complete"], true);
        assert_eq!(diagnostics["completed_frequency_point_count"], 2);
        let family_manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(family_manifest_path)
                .expect("frequency-domain manifest should be readable"),
        )
        .expect("frequency-domain manifest should parse");
        assert_eq!(
            family_manifest["schema_version"],
            "frequency_domain_manifest.v1"
        );
        assert_eq!(
            family_manifest["analysis_family"],
            "magnetic_frequency_domain"
        );
        assert_eq!(family_manifest["study_product"], "driven_response");
        assert_eq!(family_manifest["stage_kind"], "frequency_response");
        assert_eq!(family_manifest["diagnostics"]["complete"], true);
        assert_eq!(
            family_manifest["artifacts"]["solver_diagnostics_path"],
            "response/diagnostics/solver.v1.json"
        );
        assert_eq!(
            family_manifest["artifacts"]["response_diagnostics_v1_path"],
            "response/diagnostics/solver.v1.json"
        );
        assert_eq!(
            family_manifest["resources"]["response_sweep_resource_key"],
            "/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep"
        );

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[cfg(not(feature = "fem-native"))]
    #[test]
    fn fem_frequency_response_planned_callback_reports_dense_validation_progress() {
        let _env = FemSelectionEnvGuard::pin(&[]);
        let _oscillator = crate::frequency_response::lifecycle_test_oscillator::LifecycleTestOscillatorGuard::enable();
        let mut problem = fem_frequency_response_validation_problem(vec![1.0e9, 2.0e9]);
        if let fullmag_ir::StudyIR::FrequencyResponse { solver_policy, .. } = &mut problem.study {
            *solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
                method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference),
                preconditioner: None,
                preconditioner_workspace_bytes: None,
                rtol: None,
                max_iterations: None,
                restart_iterations: None,
            });
        }
        let plan = fullmag_plan::plan(&problem).expect("frequency response should plan");
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-live-progress-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let mut seen_updates = Vec::new();

        let activity = crate::StageActivity::default();
        let mut final_activity = None;
        let result = activity.observe(|| {
            run_planned_problem_with_callback(&problem, &plan, 0.0, &output_dir, 1, |update| {
                if update.finished {
                    final_activity = Some(activity.description());
                }
                seen_updates.push((update.stats.step, update.finished));
                StepAction::Continue
            })
        })
        .expect("frequency response validation runner should stream progress");

        let final_activity = final_activity.expect("terminal callback");
        assert!(final_activity.contains("runner=[finalizing stage callback]"));
        assert!(final_activity.contains("writer=[closed]"));
        assert_eq!(result.status, RunStatus::Completed);
        assert_eq!(seen_updates, vec![(1, false), (2, false), (2, true)]);
        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[cfg(not(feature = "fem-native"))]
    #[test]
    fn fem_frequency_response_dmi_rejects_dense_validation_fallback() {
        let _env = FemSelectionEnvGuard::pin(&[]);
        let mut problem = fem_frequency_response_validation_problem(vec![1.0e9]);
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::BulkDmi { d: 2.5e-3 },
        ];
        let plan = fullmag_plan::plan(&problem).expect("frequency response with DMI should plan");
        assert_frequency_response_rejects_without_dense_artifacts(
            &problem,
            &plan,
            "dmi-reject",
            "requires the native FEM production CPU solver",
        );
    }

    #[test]
    fn fem_frequency_response_nonzero_k_rejects_dense_validation_fallback() {
        let mut problem = fem_frequency_response_validation_problem(vec![1.0e9]);
        if let fullmag_ir::StudyIR::FrequencyResponse { k_sampling, .. } = &mut problem.study {
            *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [1.0e6, 0.0, 0.0],
            });
        }
        let error = fullmag_plan::plan(&problem)
            .expect_err("nonzero-k frequency response should reject during planning");
        assert!(
            error
                .reasons
                .iter()
                .any(|reason| reason.contains("nonzero-k Floquet/Bloch")),
            "expected nonzero-k Floquet/Bloch rejection, got {error:?}"
        );
    }

    #[test]
    fn fem_frequency_response_nonzero_k_floquet_rejects_dense_validation_fallback() {
        let mut problem = fem_frequency_response_validation_problem(vec![1.0e9]);
        let mesh = problem
            .geometry_assets
            .as_mut()
            .expect("fixture should carry FEM geometry assets")
            .fem_mesh_assets
            .first_mut()
            .expect("fixture should carry one FEM mesh asset")
            .mesh
            .as_mut()
            .expect("fixture should carry inline FEM mesh");
        mesh.periodic_boundary_pairs = vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "x_faces".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 10,
            marker_b: 11,
            translation: None,
            tolerance: None,
            axis_hint: None,
            orientation: None,
            pairing_policy: None,
        }];
        mesh.periodic_node_pairs = vec![fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x_faces".to_string(),
            node_a: 0,
            node_b: 1,
        }];
        if let fullmag_ir::StudyIR::FrequencyResponse {
            k_sampling,
            spin_wave_bc,
            ..
        } = &mut problem.study
        {
            *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [1.0e6, 0.0, 0.0],
            });
            *spin_wave_bc = fullmag_ir::SpinWaveBoundaryConditionIR::Config(
                fullmag_ir::SpinWaveBoundaryConfigIR {
                    kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                    boundary_pair_id: Some("x_faces".to_string()),
                    pair_ids: Vec::new(),
                    phase_convention: fullmag_ir::PhaseConventionIR::default(),
                    surface_anisotropy_ks: None,
                    surface_anisotropy_axis: None,
                },
            );
        }
        let error = fullmag_plan::plan(&problem)
            .expect_err("Floquet frequency response should reject during planning");
        assert!(
            error
                .reasons
                .iter()
                .any(|reason| reason.contains("nonzero-k Floquet/Bloch")),
            "expected Floquet/Bloch rejection, got {error:?}"
        );
    }

    #[test]
    fn fem_frequency_response_native_production_cpu_unavailable_is_not_dense_fallback() {
        let source = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/frequency_response.rs"
        ))
        .expect("frequency_response.rs should be readable");

        assert!(
            !source.contains("NativeFrequencyDomainStatus::Unavailable => Ok(None)"),
            "native production CPU unavailable must surface as an error, not dense validation fallback"
        );
        assert!(
            !source.contains("let Ok(native_result) = native_result else"),
            "native production CPU invocation errors must surface as errors, not dense validation fallback"
        );
    }

    #[cfg(feature = "fem-native")]
    #[test]
    #[ignore = "requires native FEM library with production CPU frequency-domain support"]
    fn fem_frequency_response_exchange_zeeman_runs_native_production_cpu() {
        let _env = FemSelectionEnvGuard::pin(&[]);
        let mut problem = fem_frequency_response_validation_problem(vec![0.15915494309189535]);
        const MU0: f64 = 4.0 * std::f64::consts::PI * 1.0e-7;
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Zeeman {
                b: [0.0, 0.0, 2.0 * MU0],
            },
        ];
        if let fullmag_ir::StudyIR::FrequencyResponse {
            excitation,
            k_sampling,
            ..
        } = &mut problem.study
        {
            excitation.field_au_per_m = [1.0, 0.0, 0.0];
            *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            });
        }
        let plan =
            fullmag_plan::plan(&problem).expect("exchange+Zeeman frequency response should plan");
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-production-cpu-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        let result = run_planned_problem(&problem, &plan, 0.0, &output_dir)
            .expect("exchange+Zeeman frequency response should run through native production CPU");

        assert_eq!(result.status, RunStatus::Completed);
        let family_manifest_path = output_dir.join("frequency_domain/manifest.v1.json");
        let sweep_v2_path = output_dir.join("response/magnetic_response_sweep.v2.json");
        let field_payload_path =
            output_dir.join("response/field_payloads/frequency_0000/vector.bin");
        assert!(family_manifest_path.is_file());
        assert!(sweep_v2_path.is_file());
        assert!(field_payload_path.is_file());
        let family_manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(family_manifest_path)
                .expect("production CPU frequency-domain manifest should be readable"),
        )
        .expect("production CPU frequency-domain manifest should parse");
        assert_eq!(
            family_manifest["resolved_execution"]["engine"],
            "native_fem_mfem_frequency_domain_cpu"
        );
        assert_eq!(
            family_manifest["resolved_execution"]["reference_or_production"],
            "production"
        );
        assert_eq!(
            family_manifest["resolved_execution"]["solver_model"],
            "matrix_free_gmres"
        );
        assert_eq!(
            family_manifest["capabilities"]["production_native_solver_available"],
            true
        );
        assert_eq!(
            family_manifest["capabilities"]["validation_artifact"],
            false
        );

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[cfg(feature = "fem-native")]
    #[test]
    #[ignore = "requires native FEM library with production CPU frequency-domain DMI support"]
    fn fem_frequency_response_bulk_dmi_runs_native_production_cpu() {
        let _env = FemSelectionEnvGuard::pin(&[]);
        let mut problem = fem_frequency_response_validation_problem(vec![0.15915494309189535]);
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::BulkDmi { d: 2.5e-3 },
        ];
        if let fullmag_ir::StudyIR::FrequencyResponse {
            excitation,
            k_sampling,
            ..
        } = &mut problem.study
        {
            excitation.field_au_per_m = [1.0, 0.5, 0.0];
            *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            });
        }
        let plan =
            fullmag_plan::plan(&problem).expect("bulk-DMI frequency response should plan for FEM");
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-production-cpu-dmi-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        let result = run_planned_problem(&problem, &plan, 0.0, &output_dir)
            .expect("bulk-DMI frequency response should run through native production CPU");

        assert_eq!(result.status, RunStatus::Completed);
        let family_manifest_path = output_dir.join("frequency_domain/manifest.v1.json");
        let sweep_v2_path = output_dir.join("response/magnetic_response_sweep.v2.json");
        let field_payload_path =
            output_dir.join("response/field_payloads/frequency_0000/vector.bin");
        assert!(family_manifest_path.is_file());
        assert!(sweep_v2_path.is_file());
        assert!(field_payload_path.is_file());
        let family_manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(family_manifest_path)
                .expect("production CPU DMI frequency-domain manifest should be readable"),
        )
        .expect("production CPU DMI frequency-domain manifest should parse");
        assert_eq!(
            family_manifest["resolved_execution"]["engine"],
            "native_fem_mfem_frequency_domain_cpu"
        );
        assert_eq!(
            family_manifest["resolved_execution"]["reference_or_production"],
            "production"
        );
        assert_eq!(
            family_manifest["capabilities"]["production_native_solver_available"],
            true
        );
        assert_eq!(
            family_manifest["capabilities"]["validation_artifact"],
            false
        );

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[cfg(feature = "fem-native")]
    #[test]
    #[ignore = "requires native FEM library with production CPU frequency-domain DMI support"]
    fn fem_frequency_response_interfacial_dmi_runs_native_production_cpu() {
        let _env = FemSelectionEnvGuard::pin(&[]);
        let mut problem = fem_frequency_response_validation_problem(vec![0.15915494309189535]);
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::InterfacialDmi {
                d: 1.5e-3,
                interface_normal: Some([0.0, 0.0, 2.0]),
                interface_normal_field: None,
            },
        ];
        if let fullmag_ir::StudyIR::FrequencyResponse {
            excitation,
            k_sampling,
            ..
        } = &mut problem.study
        {
            excitation.field_au_per_m = [0.5, 1.0, 0.0];
            *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            });
        }
        let plan = fullmag_plan::plan(&problem)
            .expect("interfacial-DMI frequency response should plan for FEM");
        if let fullmag_ir::BackendPlanIR::FemFrequencyResponse(response) = &plan.backend_plan {
            assert_eq!(response.interfacial_dmi, Some(1.5e-3));
            assert_eq!(response.dmi_interface_normal, Some([0.0, 0.0, 1.0]));
        } else {
            panic!("expected FEM frequency response plan");
        }
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-production-cpu-idmi-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        let result = run_planned_problem(&problem, &plan, 0.0, &output_dir)
            .expect("interfacial-DMI frequency response should run through native production CPU");

        assert_eq!(result.status, RunStatus::Completed);
        let family_manifest_path = output_dir.join("frequency_domain/manifest.v1.json");
        let sweep_v2_path = output_dir.join("response/magnetic_response_sweep.v2.json");
        let field_payload_path =
            output_dir.join("response/field_payloads/frequency_0000/vector.bin");
        assert!(family_manifest_path.is_file());
        assert!(sweep_v2_path.is_file());
        assert!(field_payload_path.is_file());
        let family_manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(family_manifest_path)
                .expect("production CPU iDMI frequency-domain manifest should be readable"),
        )
        .expect("production CPU iDMI frequency-domain manifest should parse");
        assert_eq!(
            family_manifest["resolved_execution"]["engine"],
            "native_fem_mfem_frequency_domain_cpu"
        );
        assert_eq!(
            family_manifest["resolved_execution"]["reference_or_production"],
            "production"
        );
        assert_eq!(
            family_manifest["capabilities"]["production_native_solver_available"],
            true
        );
        assert_eq!(
            family_manifest["capabilities"]["validation_artifact"],
            false
        );

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[cfg(not(feature = "fem-native"))]
    #[test]
    fn fem_frequency_response_interrupt_before_first_point_writes_cancelled_manifest() {
        let _env = FemSelectionEnvGuard::pin(&[]);
        let _oscillator = crate::frequency_response::lifecycle_test_oscillator::LifecycleTestOscillatorGuard::enable();
        let mut problem = fem_frequency_response_validation_problem(vec![1.0e9, 2.0e9, 3.0e9]);
        if let fullmag_ir::StudyIR::FrequencyResponse { solver_policy, .. } = &mut problem.study {
            *solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
                method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference),
                preconditioner: None,
                preconditioner_workspace_bytes: None,
                rtol: None,
                max_iterations: None,
                restart_iterations: None,
            });
        }
        let plan = fullmag_plan::plan(&problem).expect("frequency response should plan");
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-interrupt-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let interrupt = AtomicBool::new(true);
        let display_selection = || DisplaySelectionState::default();

        let result = run_planned_problem_with_live_preview_interruptible_with_initial_snapshot(
            &problem,
            &plan,
            0.0,
            &output_dir,
            1,
            &display_selection,
            Some(&interrupt),
            false,
            |_| StepAction::Continue,
        )
        .expect("interrupted frequency response validation should return a cancelled run");

        assert_eq!(result.status, RunStatus::Cancelled);
        let manifest_path = output_dir.join("response/artifact_manifest.json");
        let manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(&manifest_path).expect("response manifest should be readable"),
        )
        .expect("response manifest should parse");
        let family_manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(output_dir.join("frequency_domain/manifest.v1.json"))
                .expect("frequency-domain manifest should be readable"),
        )
        .expect("frequency-domain manifest should parse");
        let diagnostics: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(output_dir.join("response/diagnostics/solver.v1.json"))
                .expect("response diagnostics should be readable"),
        )
        .expect("response diagnostics should parse");
        assert_eq!(manifest["status"], "interrupted");
        assert_eq!(manifest["complete"], false);
        assert_eq!(manifest["requested_frequency_point_count"], 3);
        assert_eq!(manifest["completed_frequency_point_count"], 0);
        assert_eq!(manifest["cancellation_reason"], "interrupt_requested");
        assert_eq!(family_manifest["diagnostics"]["status"], "interrupted");
        assert_eq!(family_manifest["diagnostics"]["complete"], false);
        assert_eq!(
            family_manifest["diagnostics"]["completed_frequency_point_count"],
            0
        );
        assert_eq!(diagnostics["status"], "interrupted");
        assert_eq!(diagnostics["complete"], false);
        assert_eq!(diagnostics["completed_frequency_point_count"], 0);
        assert!(!output_dir
            .join("response/frequency_points/frequency_0000.json")
            .exists());
        assert!(!output_dir
            .join("response/field_payloads/frequency_0000/vector.bin")
            .exists());

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[test]
    fn run_problem_writes_prescribed_current_transport_artifact() {
        let _guard = ENV_LOCK.lock().expect("lock FDM execution environment");
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        // This fixture verifies current artifacts, not device availability fallback.
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(), json!({"device": "cpu"}),
        );
        problem
            .current_modules
            .push(CurrentModuleIR::CurrentTransport {
                name: "drive".to_string(),
                model: CurrentTransportModelIR::PrescribedDensity,
                current_density: Some([0.0, 0.0, 5e10]),
                solve_region: None,
                conductivity_s_per_m: None,
                coupling: fullmag_ir::TransportCouplingIR::OneWay,
                time_envelope: None,
                definition: None,
            });
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-current-transport-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        let result = run_problem(&problem, 2e-13, &output_dir).expect("run_problem should succeed");
        assert_eq!(result.status, RunStatus::Completed);

        let artifact: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(output_dir.join("current_transport/drive.json"))
                .expect("current transport artifact should be readable"),
        )
        .expect("current transport artifact should parse");
        assert_eq!(artifact["kind"], "current_transport");
        assert_eq!(artifact["model"], "prescribed_density");
        assert_eq!(artifact["unit"], "A/m^2");

        let values = artifact["values"]
            .as_array()
            .expect("values should be an array");
        let total_cell_count = artifact["layout"]["total_cell_count"]
            .as_u64()
            .expect("layout should report total_cell_count")
            as usize;
        assert_eq!(values.len(), total_cell_count);
        assert_eq!(values[0], serde_json::json!([0.0, 0.0, 5e10]));

        fs::remove_dir_all(&output_dir).expect("temporary artifact directory should be removable");
    }

    #[test]
    fn scheduled_fields_include_initial_and_final_snapshots() {
        let plan = FdmPlanIR {
            initial_magnetization: fullmag_plan::generate_random_unit_vectors(42, 16),
            ..make_test_plan()
        };
        let outputs = [
            OutputIR::Field {
                name: "m".to_string(),
                every_seconds: 100e-12,
            },
            OutputIR::Field {
                name: "H_ex".to_string(),
                every_seconds: 100e-12,
            },
            OutputIR::Scalar {
                name: "E_ex".to_string(),
                every_seconds: 100e-12,
            },
        ];

        let executed = cpu_reference::execute_reference_fdm(&plan, 1e-12, &outputs, None, None)
            .expect("scheduled field run should succeed");

        let m_snapshots = executed
            .field_snapshots
            .iter()
            .filter(|snapshot| snapshot.name == "m")
            .collect::<Vec<_>>();
        let h_ex_snapshots = executed
            .field_snapshots
            .iter()
            .filter(|snapshot| snapshot.name == "H_ex")
            .collect::<Vec<_>>();

        assert_eq!(
            m_snapshots.len(),
            2,
            "m should have initial and final snapshots"
        );
        assert_eq!(
            h_ex_snapshots.len(),
            2,
            "H_ex should have initial and final snapshots"
        );
        assert_eq!(m_snapshots[0].step, 0);
        assert!(m_snapshots[1].step > 0);
    }

    #[test]
    fn mesh_preview_active_mask_marks_only_non_air_nodes_for_m() {
        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "shared".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [2.0, 0.0, 0.0],
                [2.0, 1.0, 0.0],
                [2.0, 0.0, 1.0],
                [3.0, 0.0, 0.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]),
            element_markers: vec![1, 0],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
            boundary_markers: vec![1, 99],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };

        let magnetization_mask = crate::preview::mesh_quantity_active_mask("m", &mesh)
            .expect("magnetization preview should expose a mask for FEM mesh previews");
        let demag_mask = crate::preview::mesh_quantity_active_mask("H_demag", &mesh);

        assert_eq!(
            magnetization_mask,
            vec![true, true, true, true, false, false, false, false]
        );
        assert!(demag_mask.is_none());
    }

    #[test]
    fn fem_runtime_and_eigen_engine_ids_stay_distinct() {
        let legacy_eigen_cpu = fem::eigen_execution_resolution::PlannedFemEigenExecution::legacy(
            fem::eigen_execution_resolution::FemEigenExecutionLane::Cpu,
        );
        assert_eq!(
            fem_runtime_engine_info(dispatch::FemEngine::CpuNative),
            ("fem_cpu_native", "CPU FEM (MFEM/libCEED/hypre)", "cpu")
        );
        assert_eq!(
            fem_eigen_runtime_engine_info(legacy_eigen_cpu),
            ("fem_eigen_cpu_baseline", "CPU FEM Eigen Baseline", "cpu")
        );
        assert_eq!(
            fem_session_runtime_defaults(dispatch::FemEngine::CpuNative),
            ("fem-cpu-native", "fem_cpu_native", "../../bin/fullmag-bin")
        );
        assert_eq!(
            fem_eigen_session_runtime_defaults(legacy_eigen_cpu),
            (
                "fem-eigen-cpu-baseline",
                "fem_eigen_cpu_baseline",
                "../../bin/fullmag-bin",
            )
        );
        #[cfg(feature = "fem-native")]
        assert_eq!(
            fem_frequency_response_session_runtime_defaults(dispatch::FemEngine::CpuNative),
            (
                "fem-frequency-response-production-cpu",
                "fem_frequency_response_production_cpu",
                if cfg!(feature = "fem-gpu") {
                    "bin/fullmag-fem-gpu-bin"
                } else {
                    "../../bin/fullmag-bin"
                },
            )
        );
        #[cfg(not(feature = "fem-native"))]
        assert_eq!(
            fem_frequency_response_session_runtime_defaults(dispatch::FemEngine::CpuNative),
            (
                "fem-frequency-response-validation",
                "fem_frequency_response_dense_validation",
                "../../bin/fullmag-bin",
            )
        );
    }
}
