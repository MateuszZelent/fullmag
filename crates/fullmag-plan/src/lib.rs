//! Execution planning: lowers `ProblemIR` into backend-specific `ExecutionPlanIR`.
//!
//! Phase 1 scope: `Box/Cylinder/SinWaveguide/ArchWaveguide/(ImportedGeometry + precomputed grid asset) +
//! (Exchange | Demag | Zeeman combinations) + fdm/strict`
//! is the legal executable path.
//! Additionally, `backend='fem'` produces an executable `FemPlanIR`
//! when a precomputed `MeshIR` asset is attached; runner execution is fully supported.

use fullmag_ir::{
    AntennaFieldSolvePlanIR, BackendTarget, ExecutionMode, ExecutionPlanIR, ProblemIR, StudyIR,
};

#[cfg(test)]
use fullmag_ir::*;

mod antenna_composition;
mod antenna_current_source;
mod antenna_field_solve;
mod antenna_field_only;
mod antenna_retained_current;
mod antenna_retained_preparation;
mod antenna_retained_direct;
mod antenna_projection;
mod antenna_validity;
mod antenna_zeeman;
mod bdmm;
mod compute_resources;
mod current_transport;
mod dispersive_nep;
mod error;
mod execution_profile_guard;
mod fdm;
mod fem;
pub mod fem_bdmm;
mod fem_step_limit;
mod geometry;
mod iec_spacer;
mod iec_spatial;
pub mod hysteresis_auto;
pub mod hysteresis_supervisor;
mod magnetization_textures;
mod mask_field;
mod magnetization_textures_v2;
mod material;
mod material_transition;
mod mechanics;
mod mesh;
pub use mesh::{pack_geometry_only_domain_with_object_regions, rebind_ranked_cells};
pub mod mtj;
mod nonlinear_waveguide;
mod oersted;
mod physics_graph;
pub mod preparation;
pub mod quantities;
mod region_conflict;
mod region_textures;
pub use region_textures::study_magnetization_overlay_mask;
mod regional_field_drive;
mod sampling;
mod selection;
mod spin_torque;
mod spin_transport;
pub mod study_catalog;
pub mod study_lowering;
pub mod sweep_invalidation;
mod surface_normal;
mod surface_selectors;
mod util;
mod validate;
mod voronoi;

pub mod boundary_geometry;

pub use antenna_composition::{bind_antenna_field_solve, bind_antenna_field_solve_v03};
pub use antenna_field_only::plan_antenna_field_only_carrier;
pub use antenna_retained_current::plan_retained_current_field_inspection;
pub use antenna_retained_preparation::plan_retained_preparation_field_inspection;
pub use antenna_retained_direct::plan_retained_direct_field_inspection;
pub use antenna_current_source::{materialize_antenna_external_lead_current_input, materialize_antenna_closed_loop_current_input, antenna_closed_loop_authored_input_preimage, validate_retained_current_authored_source, validate_retained_preparation_authored_source};
pub use antenna_field_solve::{
    plan_antenna_external_lead_inspection, plan_antenna_field_solve_execution,
    AntennaFieldSolveExecutionPlan,
};
pub use antenna_projection::{resolve_fem_antenna_projection_mask, resolve_fem_antenna_transverse_cell_mask};
pub use antenna_validity::{
    antenna_validity_notes, antenna_waveform_bandwidth_aggregate_note,
    antenna_waveform_bandwidth_notes, classify_antenna_waveform_bandwidth,
};
pub use dispersive_nep::dispersive_nep_binding_matches;
pub use error::PlanError;
pub use fem::{damping_on_geometry_mesh, eigen_policy_floquet_phase_is_nontrivial};
pub use material::validate_absorbing_region_boundary;
pub use mtj::{
    has_any_mtj_feature, has_mtj_m1_fdm_interfaces, resolve_fdm_multilayer_mtj_interfaces,
    validate_mtj_problem_legality,
};
pub use fdm::{
    checked_multilayer_aggregate_memory_bytes, checked_multilayer_pair_kernel_footprint,
    fdm_multilayer_cuda_aligned_embedding_eligible, fdm_multilayer_cuda_aligned_embedding_error,
    fdm_multilayer_cuda_projected_bb_error, fdm_multilayer_projected_bb_error,
    fdm_layer_has_spatial_material_fields, fdm_layer_spatial_material_field_names,
    fdm_multilayer_cuda_containment_reason_codes, fdm_multilayer_cuda_material_field_errors,
    fdm_multilayer_cuda_native_single_grid_eligible,
    fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi,
    resolve_multilayer_kernel_memory,
    ResolvedMultilayerKernelMemory, FDM_CUDA_MULTILAYER_HETEROGENEOUS_NATIVE_HZ_UNQUALIFIED,
    FDM_CUDA_MULTILAYER_MATERIAL_FIELD_UNQUALIFIED, FDM_CUDA_MULTILAYER_PUSH_PULL_UNQUALIFIED,
    FDM_CUDA_MULTILAYER_TWO_D_STACK_UNQUALIFIED, FDM_CUDA_MULTILAYER_XY_OFFSET_UNQUALIFIED,
};
pub use geometry::{
    checked_fdm_grid_cost, FdmGridCost, FDM_GRID_ESTIMATED_BYTES_PER_CELL, FDM_GRID_MAX_BYTES,
    FDM_GRID_MAX_CELLS,
};
pub use hysteresis_supervisor::{
    resolve_and_lower_hysteresis_supervisor, PlannedHysteresisSupervisor,
    ResolvedSupervisorLowering,
};
pub use fullmag_ir::PlannedHysteresisSupervisorIR;
pub use magnetization_textures::{sample_preset_texture, TextureSamplePoint};
pub use magnetization_textures_v2::{
    resolve_default_tile_period, sample_preset_texture_versioned,
    sample_preset_texture_versioned_with_bounds, OrientedPlaneFrame, TextureError,
};
pub use physics_graph::{
    physics_graph_provenance_notes, physics_graph_realization_provenance,
    physics_graph_runtime_provenance, physics_graph_sha256, resolve_physics_graph,
    resolve_physics_modules, ResolvedPhysicsModule,
};
pub use preparation::{
    accepted_fem_eigen_preparation_plan, assess_selective_reuse, NativeFemMeshSpaceEvidence, PreparationCertificate,
    PreparationJacobianQualityCertificate, PreparationMarkerCertificate,
    PreparationMaterialization, PreparationPlan, PreparationPlanError, PreparationPlanSource,
    PreparationProducer, PreparationProducerKind, PreparationQualityCertificate,
    PreparationReuseDecision, PreparationReuseDisposition, PreparationReuseReason,
    PreparationSpaceCertificate, PreparationStateTransfer, PREPARATION_CERTIFICATE_SCHEMA,
    PREPARATION_PLAN_ACCEPTED_RUN_SCHEMA, PREPARATION_PLAN_SCHEMA,
    PREPARATION_STATE_TRANSFER_SCHEMA,
};
pub use quantities::{
    default_capability_matrix, validate_quantity_requests, BackendFamily, CapabilityMatrix,
    QuantityCapability,
};
pub use sampling::{
    resolve_auto_sampling_for_stage, resolve_texture_monitors,
    validate_continuous_autosave_targets, validate_stage_autosave_capabilities,
    ResolvedAutosaveClock, ResolvedStageAutosave, ResolvedTextureMonitorPlan,
    SamplingResolutionIR, SAMPLING_RESOLUTION_SCHEMA_VERSION,
    TEXTURE_MONITOR_PLAN_SCHEMA_VERSION,
};
pub use selection::geometry::{
    evaluate_geometry_predicate, object_region_bounds_in_object_space,
    region_shape_bounds_in_object_space, AffineTransform3, BoundaryMembership, GeometryPredicate,
    SelectionError,
};
pub use selection::{
    compile_fdm_frozen_spins, compile_fem_frozen_spins, FdmFrozenSpinsDomain, FemIncidentElement,
    FemTrueDofDomain, FrozenSpinsCompileRequest, FrozenSpinsStateSnapshot,
    ResolvedFrozenSpinsReference, SelectionDofMembership,
};
pub use study_catalog::{
    authored_initial_state_reference, validate_authored_initial_state,
    capture_study_input_references, lower_study_plan_with_catalog, CapturedStudyInputIdentity,
    CapturedStudyInputReferences, StudyCatalogError, StudyProblemCatalog, StudyProblemCatalogEntry,
    CAPTURED_STUDY_INPUT_IDENTITY_SCHEMA_V1, STUDY_PROBLEM_CATALOG_SCHEMA,
    STUDY_PROBLEM_CATALOG_SCHEMA_V1, STUDY_PROBLEM_CATALOG_SCHEMA_V3,
};
pub use study_lowering::{
    lower_study_plan, StudyExecutionPlan, StudyLoweringError, StudyStepExecutionPlan,
    StudyStepLoweringStatus, STUDY_EXECUTION_PLAN_SCHEMA, STUDY_EXECUTION_PLAN_SCHEMA_V1,
    STUDY_EXECUTION_PLAN_SCHEMA_V2,
};
pub use sweep_invalidation::{
    classify_sweep_invalidation_scope, expand_sweep_execution_dag, ExpandedSweepCase,
    ExpandedSweepDag, SweepDagStageNode, SweepPlanError, MAX_SWEEP_NESTING_DEPTH,
    MAX_SWEEP_TOTAL_CASES, PURE_CONTINUATION_CLAMPING_REASON,
};
pub use surface_selectors::{resolve_fem_surface_selector, ResolvedFemSurfaceSelector};
pub use util::generate_random_unit_vectors;

fn routes_to_fdm_multilayer(problem: &ProblemIR) -> bool {
    let requested_demag_strategy = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fdm.as_ref())
        .and_then(|fdm| fdm.demag.as_ref())
        .map(|demag| demag.strategy.as_str())
        .unwrap_or("auto");
    problem.magnets.len() > 1
        || requested_demag_strategy == "multilayer_convolution"
        || mtj::has_mtj_m1_fdm_interfaces(problem)
        || spin_transport::is_fdm_multilayer_tier2_request(problem)
}

/// Packs a shared-domain mesh realized from geometry alone (ADR 0074) into
/// object segments and mesh parts. No materials are involved; each region
/// marker's geometry name is the scene object id.
pub fn pack_geometry_only_shared_domain_mesh(
    mesh: &fullmag_ir::MeshIR,
    region_markers: &[fullmag_ir::FemDomainRegionMarkerIR],
) -> Result<
    (
        fullmag_ir::MeshIR,
        Vec<fullmag_ir::FemObjectSegmentIR>,
        Vec<fullmag_ir::FemMeshPartIR>,
    ),
    String,
> {
    mesh::reorder_shared_domain_mesh(mesh, region_markers, true)
}

/// Plans a `ProblemIR` into an `ExecutionPlanIR`.
///
/// Current planner coverage:
/// - executable FDM: `Box | Cylinder | SinWaveguide | ArchWaveguide | ImportedGeometry + precomputed active_mask`
///   with the narrow interaction subset,
/// - executable multilayer FDM for stacked multi-body cases,
/// - executable FEM / FEM eigen with precomputed mesh assets.
pub fn plan(problem: &ProblemIR) -> Result<ExecutionPlanIR, PlanError> {
    if problem.backend_policy.requested_backend != BackendTarget::Fem
        && fem::p2::requested(problem)
    {
        return Err(PlanError {
            reasons: vec!["P2 magnetization requires an explicit FEM backend".into()],
        });
    }
    execution_profile_guard::validate_bound_intent(problem).map_err(|reason| PlanError {
        reasons: vec![reason],
    })?;
    fem::validate_cudss_fp32_request(problem)?;
    if matches!(problem.study, fullmag_ir::StudyIR::FieldOnly { .. }) {
        let stage_id = util::active_stage_id(problem).ok_or_else(|| PlanError {
            reasons: vec!["field_only requires an explicitly selected antenna stage; drafts are not executable".into()],
        })?;
        let stage = problem.antenna_field_solve_stages.iter().find(|stage| stage.id == stage_id)
            .ok_or_else(|| PlanError { reasons: vec!["field_only selected antenna stage is missing".into()] })?;
        if stage.port_mode_ids.len() != 1 {
            return Err(PlanError { reasons: vec!["field_only requires exactly one selected port mode".into()] });
        }
        return plan_antenna_field_only_carrier(problem, stage_id, &stage.port_mode_ids[0]);
    }
    if matches!(problem.study, StudyIR::AntennaFieldSolve { .. }) {
        return antenna_field_solve::plan_standalone_antenna(problem);
    }
    if sampling::has_unresolved_auto_sampling(problem) {
        let context = if util::active_stage_id(problem).is_none() {
            "runtime_metadata.active_stage_id and an enabled active sinc drive"
        } else {
            "per-stage automatic sampling resolution"
        };
        return Err(PlanError {
            reasons: vec![format!(
                "automatic sampling is unresolved; {context} are required before backend planning"
            )],
        });
    }
    if let Err(validation_errors) = problem.validate() {
        return Err(PlanError {
            reasons: validation_errors,
        });
    }
    let _ = sampling::resolve_texture_monitors(problem)?;
    mechanics::validate_legacy_loads(problem)?;
    if let Err(graph_errors) = resolve_physics_graph(problem) {
        return Err(PlanError {
            reasons: graph_errors,
        });
    }

    let parsed_compute_resources =
        fullmag_ir::ComputeResourcesIR::from_problem(problem).map_err(|reason| PlanError {
            reasons: vec![reason],
        })?;
    if let Some(resources) = parsed_compute_resources.as_ref() {
        compute_resources::validate_current_runtime_support(resources)
            .map_err(|reasons| PlanError { reasons })?;
    }

    if let StudyIR::NonlinearDispersion { orbit, .. } = &problem.study {
        if let Some(request) = orbit.waveguide.as_deref() {
            let waveguide = nonlinear_waveguide::resolve(problem, request)
                .map_err(|reasons| PlanError { reasons })?;
            let device = util::runtime_device_request(problem).unwrap_or("auto");
            let execution_plan = ExecutionPlanIR {
                common: fullmag_ir::CommonPlanMeta {
                    ir_version: fullmag_ir::IR_VERSION.into(),
                    requested_backend: problem.backend_policy.requested_backend,
                    resolved_backend: BackendTarget::Fem,
                    execution_mode: problem.validation_profile.execution_mode,
                    material_field_plans: Vec::new(),
                },
                backend_plan: fullmag_ir::BackendPlanIR::FemWaveguideOrbit(waveguide),
                output_plan: fullmag_ir::OutputPlanIR { outputs: Vec::new() },
                provenance: fullmag_ir::ProvenancePlanIR {
                    notes: vec![format!(
                        "Nonlinear LLG orbit: requested_device={device}, resolved_device=cpu, projection=tw_bloch_s2, regime=conservative_nnm"
                    )],
                    ..Default::default()
                },
            };
            return finalize_execution_plan(problem, parsed_compute_resources.as_ref(), execution_plan);
        }
    }

    let mut errors = Vec::new();
    let nonlinear_orbit = matches!(problem.study, StudyIR::NonlinearDispersion { .. });
    let floquet_stability = matches!(problem.study, StudyIR::FloquetStability { .. });
    let dispersive_nep = matches!(problem.study, StudyIR::DispersiveNep { .. });
    let driven_frc = matches!(&problem.study, StudyIR::NonlinearDispersion { orbit, .. }
        if orbit.regime == fullmag_ir::NonlinearOrbitRegimeIR::DrivenFrc);
    let auto_oscillator = matches!(&problem.study, StudyIR::NonlinearDispersion { orbit, .. }
        if orbit.regime == fullmag_ir::NonlinearOrbitRegimeIR::AutoOscillator);
    let gpu_requested = util::runtime_requests_cuda(problem);
    let runtime_precision = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(|selection| {
            selection
                .get("execution_precision")
                .or_else(|| selection.get("precision"))
        })
        .and_then(serde_json::Value::as_str);
    let runtime_mode_is_strict = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(serde_json::Value::as_object)
        .and_then(|selection| selection.get("execution_mode"))
        .is_none_or(|mode| mode.as_str() == Some("strict"));
    let gpu_stage = fullmag_ir::nonlinear_fem_gpu_stage(&problem.study);
    let gpu_nonlinear_orbit = matches!(
        gpu_stage,
        Some(
            fullmag_ir::NonlinearFemGpuStage::ConservativeOrbit2A
                | fullmag_ir::NonlinearFemGpuStage::DrivenOrbit2B
                | fullmag_ir::NonlinearFemGpuStage::AutoOscillator2C
        )
    );
    let gpu_floquet_hill = matches!(
        gpu_stage,
        Some(fullmag_ir::NonlinearFemGpuStage::FloquetHill)
    );
    let resolved_backend = match problem.backend_policy.requested_backend {
        BackendTarget::Auto if nonlinear_orbit || floquet_stability || dispersive_nep => BackendTarget::Fem,
        BackendTarget::Fdm => BackendTarget::Fdm,
        BackendTarget::Auto => {
            if let Err(reason) = mesh::reject_auto_backend_mixed_fem_topology(problem) {
                errors.push(reason);
            }
            validate::resolve_auto_backend(problem)
        }
        BackendTarget::Fem => BackendTarget::Fem,
        other => {
            errors.push(format!(
                "backend '{}' is not yet supported by the current planner entry point",
                other.as_str()
            ));
            BackendTarget::Fdm
        }
    };

    if resolved_backend != BackendTarget::Fem
        && problem
            .problem_meta
            .runtime_metadata
            .get("mesh_workflow")
            .and_then(|workflow| workflow.get("automatic"))
            .is_some_and(|automatic| !automatic.is_null())
    {
        errors.push("automatic mesh preparation requires FEM execution".to_string());
    }
    if resolved_backend != BackendTarget::Fem && validate::has_local_mesh_rules(problem) {
        errors.push("LocalRule size fields require FEM execution".to_string());
    }

    let tw_bloch_floquet = matches!(
        &problem.study,
        StudyIR::FloquetStability { stability, .. }
            if stability.orbit_method == Some(fullmag_ir::NonlinearOrbitMethodIR::TwBlochS2)
    );
    if floquet_stability || dispersive_nep {
        let study = if floquet_stability { "floquet_stability" } else { "dispersive_nep" };
        if resolved_backend != BackendTarget::Fem
            || (gpu_requested && (dispersive_nep || !gpu_floquet_hill))
        {
            errors.push(if gpu_requested && dispersive_nep {
                "dispersive_nep is CPU-only; forced FEM GPU is unsupported; fallback=none".into()
            } else if gpu_requested {
                format!("{study} forced FEM GPU supports strict FP64 HBM_S2 Hill for Γ and pinned periodic 2B Q or autonomous 2C Q=0; fallback=none")
            } else {
                format!("{study} requires native FEM; fallback=none")
            });
        }
        if problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double {
            errors.push(format!("{study} requires FP64"));
        }
        if gpu_requested
            && (problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict
                || !runtime_mode_is_strict
                || runtime_precision.is_some_and(|precision| precision != "double"))
        {
            errors.push(format!("{study} FEM GPU requires strict FP64 execution; fallback=none"));
        }
    }
    if nonlinear_orbit {
        if resolved_backend != BackendTarget::Fem || (gpu_requested && !gpu_nonlinear_orbit) {
            errors.push(if gpu_requested {
                "nonlinear_dispersion forced FEM GPU supports strict FP64 finite conservative 2A, driven 2B, or autonomous 2C HBM_S2; fallback=none".into()
            } else {
                "nonlinear_dispersion requires native FEM; fallback=none".into()
            });
        }
        if problem.backend_policy.execution_precision == fullmag_ir::ExecutionPrecision::Single {
            errors.push("nonlinear_dispersion requires FP64".into());
        }
        if gpu_requested
            && (problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double
                || runtime_precision.is_some_and(|precision| precision != "double")
                || !runtime_mode_is_strict
                || problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict)
        {
            errors.push("nonlinear_dispersion FEM GPU requires strict FP64 execution; fallback=none".into());
        }
        if !driven_frc && !auto_oscillator && problem.materials.iter().any(|m| {
            m.damping != 0.0 || m.alpha_field.as_ref().is_some_and(|field| field.iter().any(|&a| a != 0.0))
        }) {
            errors.push("nonlinear_dispersion conservative_nnm requires zero Gilbert damping".into());
        }
    }

    let spin_wave_request = problem
        .problem_meta
        .runtime_metadata
        .get("spin_wave_response");
    let requests_finite_k = spin_wave_request
        .and_then(|request| request.get("analysis"))
        .and_then(|analysis| analysis.as_str())
        == Some("finite_k");
    let thermal_finite_k = requests_finite_k && spin_wave_request
        .is_some_and(|request| request.get("thermal_sample_period_s").is_some());
    if requests_finite_k && resolved_backend != BackendTarget::Fem {
        errors.push(
            "spin_wave_response.finite_k_requires_fem_backend; fallback=none".to_string(),
        );
    }
    if thermal_finite_k {
        if util::runtime_requests_cuda(problem) {
            errors.push("spin_wave_response.thermal_finite_k_requires_fem_cpu; fallback=none".into());
        }
        if has_active_finite_k_source(problem) || problem.field_drives.iter().any(|drive| {
            drive.enabled && drive.amplitude_b_t > 0.0
                && util::drive_activation_is_active(&drive.activation, problem)
                && !matches!(drive.waveform, fullmag_ir::TimeDependenceIR::Constant)
        }) {
            errors.push("spin_wave_response.thermal_finite_k_rejects_active_drives".into());
        }
    } else if requests_finite_k {
        if !has_active_finite_k_source(problem) {
            errors.push("spin_wave_response.finite_k_requires_active_localized_or_solved_antenna_source".into());
        }
        let field_periods = |quantity: &str| {
            problem.study.sampling().outputs.iter().filter_map(|output| match output {
                fullmag_ir::OutputIR::Field { name, every_seconds }
                | fullmag_ir::OutputIR::FieldResolvedAuto { name, every_seconds, .. }
                    if name == quantity => Some(*every_seconds),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let magnetization_periods = field_periods("m");
        let drive_periods = field_periods("H_drive");
        if magnetization_periods.is_empty() || drive_periods.is_empty() {
            errors.push("spin_wave_response.finite_k_requires_m_and_h_drive_field_outputs".into());
        } else {
            let period = magnetization_periods[0];
            if !period.is_finite() || period <= 0.0
                || magnetization_periods.iter().chain(&drive_periods).any(|candidate| *candidate != period)
            {
                errors.push("spin_wave_response.finite_k_requires_matching_field_sampling_periods".into());
            }
        }
    }

    if problem.validation_profile.execution_mode == ExecutionMode::Hybrid {
        errors.push("execution_mode='hybrid' is not supported by the current planner".to_string());
    }
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    let is_multilayer_fdm = resolved_backend == BackendTarget::Fdm && routes_to_fdm_multilayer(problem);
    let resolved_supervisor = hysteresis_supervisor::resolve_and_lower_hysteresis_supervisor(
        problem,
        resolved_backend,
        is_multilayer_fdm,
    )?;
    let effective_problem: std::borrow::Cow<'_, ProblemIR> = match resolved_supervisor
        .as_ref()
        .and_then(|resolved| resolved.lowered_problem.as_ref())
    {
        Some(lowered) => std::borrow::Cow::Owned(lowered.clone()),
        None => std::borrow::Cow::Borrowed(problem),
    };
    let problem: &ProblemIR = effective_problem.as_ref();

    validate::validate_region_owned_planning(problem, resolved_backend, &mut errors);

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    if tw_bloch_floquet {
        return Err(PlanError {
            reasons: vec![
                "tw_bloch_s2 Floquet planning requires the compiled source stage's exact FEM waveguide plan; standalone planning will not generate an unrelated 3D mesh".into(),
            ],
        });
    }
    let auto_oscillator_contract = if auto_oscillator {
        let fullmag_ir::StudyIR::NonlinearDispersion { orbit, .. } = &problem.study else {
            unreachable!("auto_oscillator was derived from a nonlinear orbit study");
        };
        let auto = orbit.auto_oscillator.as_deref().ok_or_else(|| PlanError {
            reasons: vec!["auto_oscillator regime requires auto_oscillator parameters".into()],
        })?;
        let kind = spin_torque::validate_auto_oscillator_torque_source(
            problem,
            auto.current_density_a_per_m2,
        )?;
        Some((auto.current_density_a_per_m2, kind))
    } else {
        None
    };
    mtj::validate_mtj_problem_legality(
        problem,
        resolved_backend,
        resolved_backend == BackendTarget::Fdm && routes_to_fdm_multilayer(problem),
    )?;

    let is_bdmm = matches!(
        &problem.study,
        StudyIR::Eigenmodes {
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::Bdmm(_),
                ..
            },
            ..
        }
    );
    if is_bdmm && resolved_backend == BackendTarget::Fem {
        fem_bdmm::validate_request(problem)?;
    } else if is_bdmm && resolved_backend != BackendTarget::Fdm {
        return Err(PlanError {
            reasons: vec!["bdmm requires FDM or FEM CPU double; fallback=none".into()],
        });
    }
    if matches!(
        &problem.study,
        StudyIR::FrequencyResponse {
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::Bdmm(_),
                ..
            },
            ..
        }
    ) {
        return Err(PlanError {
            reasons: vec!["bdmm supports eigenmodes only; fallback=none".into()],
        });
    }
    let mut execution_plan = match resolved_backend {
        BackendTarget::Fem => match &problem.study {
            StudyIR::Eigenmodes { .. } => fem::plan_fem_eigen(problem, resolved_backend),
            StudyIR::DispersiveNep { dynamics, nep, .. } => {
                dispersive_nep::plan_fem_dispersive_nep(problem, dynamics, nep)
            }
            StudyIR::FrequencyResponse { .. } => {
                fem::plan_fem_frequency_response(problem, resolved_backend)
            }
            _ => fem::plan_fem(problem, resolved_backend),
        },
        BackendTarget::Fdm => {
            if let StudyIR::Eigenmodes {
                bias_field_sweep: Some(_),
                ..
            } = problem.study
            {
                return Err(PlanError {
                    reasons: vec![
                        "eigenmodes.bias_field_sweep_requires_fem_backend; fallback=none"
                            .to_string(),
                    ],
                });
            }
            if is_bdmm {
                bdmm::plan_fdm_bdmm(problem, resolved_backend)
            } else if let StudyIR::Eigenmodes {
                include_mechanics,
                ref spin_wave_bc,
                ..
            } = problem.study
            {
                if include_mechanics {
                    fdm::plan_fdm_eigen(problem, resolved_backend)
                } else if spin_wave_bc.kind() == fullmag_ir::SpinWaveBoundaryKindIR::Floquet {
                    fdm::plan_fdm_bloch_slab_eigen(problem, resolved_backend)
                } else {
                    return Err(PlanError {
                        reasons: vec![
                            "StudyIR::Eigenmodes is currently executable only with backend='fem'"
                                .to_string(),
                        ],
                    });
                }
            } else if let StudyIR::FrequencyResponse {
                include_mechanics, ..
            } = problem.study
            {
                if include_mechanics {
                    fdm::plan_fdm_frequency_response(problem, resolved_backend)
                } else {
                    return Err(PlanError {
                        reasons: vec![
                            "StudyIR::FrequencyResponse is not executable on backend='fdm'; use backend='fem' for the dense validation frequency-response path or wait for a production FDM frequency-domain backend"
                                .to_string(),
                        ],
                    });
                }
            } else if routes_to_fdm_multilayer(problem) {
                fdm::plan_fdm_multilayer(problem, resolved_backend)
            } else {
                fdm::plan_fdm(problem, resolved_backend)
            }
        }
        BackendTarget::Hybrid => Err(PlanError {
            reasons: vec![
                "backend 'hybrid' is not yet supported by the current planner entry point"
                    .to_string(),
            ],
        }),
        BackendTarget::Auto => unreachable!("auto backend should resolve before dispatch"),
    }?;

    if let StudyIR::FloquetStability { stability, .. } = &problem.study {
        let fullmag_ir::BackendPlanIR::Fem(fem) = &execution_plan.backend_plan else {
            unreachable!("Floquet stability requires a FEM carrier");
        };
        let reject = |reason: &str| PlanError {
            reasons: vec![format!("floquet_stability {reason}; fallback=none")],
        };
        if fem.fe_order != 1 {
            return Err(reject("requires a P1 FEM carrier"));
        }
        let periodic_axes =
            mesh::cartesian_periodic_axis_mask(&fem.mesh).map_err(|reason| reject(&reason))?;
        if periodic_axes != 0
            && stability
                .orbit_method
                .is_some_and(|method| method != fullmag_ir::NonlinearOrbitMethodIR::HbmS2)
        {
            return Err(reject("requires an hbm_s2 source for a periodic cell"));
        }
        if stability.modulation_q_grid.iter().any(|q| {
            q.iter()
                .enumerate()
                .any(|(axis, component)| *component != 0.0 && periodic_axes & (1 << axis) == 0)
        }) {
            return Err(reject(
                "requires nonzero Q components to lie in the realized periodic axes",
            ));
        }
        execution_plan.provenance.notes.push(format!(
            "Floquet stability: requested_device={}, resolved_device={}, operator=periodic_llg_variational, periodic_axis_mask={periodic_axes:#x}",
            if gpu_requested { "gpu" } else { util::runtime_device_request(problem).unwrap_or("auto") },
            if gpu_requested { "gpu" } else { "cpu" },
        ));
    }
    if nonlinear_orbit {
        let fullmag_ir::BackendPlanIR::Fem(fem) = &execution_plan.backend_plan else {
            unreachable!("nonlinear_dispersion planning requires a FEM carrier");
        };
        let resolved_damping = fem.material.alpha_field.as_deref()
            .unwrap_or_else(|| std::slice::from_ref(&fem.material.damping));
        let reason = if fem.fe_order != 1 || fem.precision != fullmag_ir::ExecutionPrecision::Double {
            Some("nonlinear_dispersion requires an FP64 FEM P1 carrier")
        } else if gpu_requested
            && gpu_stage == Some(fullmag_ir::NonlinearFemGpuStage::ConservativeOrbit2A)
            && (!fem.mesh.periodic_node_pairs.is_empty()
                || !fem.mesh.periodic_boundary_pairs.is_empty())
        {
            Some("forced FEM GPU conservative 2A requires a finite nonperiodic carrier")
        } else if gpu_requested
            && fem.enable_demag
            && gpu_stage == Some(fullmag_ir::NonlinearFemGpuStage::ConservativeOrbit2A)
        {
            Some("forced FEM GPU conservative 2A does not support demag; fallback=none")
        } else if gpu_requested
            && fem.enable_demag
            && fem.demag_realization != Some(fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet)
        {
            Some("forced nonlinear FEM GPU demag requires a Dirichlet airbox; fallback=none")
        } else if auto_oscillator && !fem.mesh.periodic_node_pairs.is_empty() {
            Some("nonlinear_dispersion auto_oscillator does not support periodic node constraints")
        } else if !driven_frc && !fem.mesh.periodic_node_pairs.is_empty() {
            Some("nonlinear_dispersion conservative hbm_s2 does not support periodic node constraints")
        } else if !driven_frc
            && !auto_oscillator
            && (fem.material.damping != 0.0 || resolved_damping.iter().any(|&a| a != 0.0))
        {
            Some("nonlinear_dispersion conservative_nnm resolved nonzero Gilbert damping")
        } else if driven_frc && (resolved_damping.iter().any(|&a| !a.is_finite() || a < 0.0)
            || !resolved_damping.iter().any(|&a| a > 0.0)) {
            Some("nonlinear_dispersion driven_frc requires finite nonnegative Gilbert damping with at least one positive value")
        } else if fem.frozen_spins.is_some() {
            Some("nonlinear_dispersion does not support frozen spin constraints")
        } else if !fem.field_drives.is_empty() || !fem.solved_antenna_drive_bases.is_empty() ||
            !fem.mask_field_term_bases.is_empty() || !fem.charge_transport_plans.is_empty() ||
            !fem.spin_transport_plans.is_empty() || problem.energy_terms.iter().any(|term| {
                matches!(term, fullmag_ir::EnergyTermIR::OerstedCylinder { .. } | fullmag_ir::EnergyTermIR::OerstedField { .. })
            }) || (!auto_oscillator && (
                !problem.spin_torque_modules.is_empty()
                    || problem.current_density.is_some_and(|j| j.iter().any(|&v| v != 0.0))
            )) {
            Some("nonlinear_dispersion requires static magnetic fields without current or torque drives")
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(PlanError { reasons: vec![reason.into()] });
        }
        let periodic_axes =
            mesh::cartesian_periodic_axis_mask(&fem.mesh).map_err(|reason| PlanError {
                reasons: vec![format!("nonlinear_dispersion {reason}; fallback=none")],
            })?;
        execution_plan.provenance.notes.push(format!(
            "Nonlinear LLG orbit: requested_device={}, resolved_device={}, projection=hbm_s2, regime={}, periodic_axis_mask={periodic_axes:#x}",
            if gpu_requested { "gpu" } else { util::runtime_device_request(problem).unwrap_or("auto") },
            if gpu_requested { "gpu" } else { "cpu" },
            if driven_frc {
                "driven_frc"
            } else if auto_oscillator {
                "auto_oscillator"
            } else {
                "conservative_nnm"
            }
        ));
        if let Some((expected_j, torque_kind)) = auto_oscillator_contract {
            {
                let fullmag_ir::BackendPlanIR::Fem(fem) = &mut execution_plan.backend_plan else {
                    unreachable!("auto_oscillator planning requires a FEM carrier");
                };
                validate_resolved_auto_oscillator_plan(fem, expected_j, torque_kind)
                    .map_err(|reason| PlanError { reasons: vec![reason] })?;
                fem.use_consistent_mass = Some(false);
            }
            execution_plan.provenance.notes.push(format!(
                "Auto-oscillator source: signed_J_A_per_m2={expected_j:.17e}, torque_kind={torque_kind:?}, exchange_mass=lumped"
            ));
        }
    }
    if let Some(resolved) = resolved_supervisor {
        hysteresis_supervisor::attach_hysteresis_supervisor_plan(&mut execution_plan, resolved);
    }
    finalize_execution_plan(problem, parsed_compute_resources.as_ref(), execution_plan)
}

/// Plan Q=0 Floquet analysis on the exact FEM carrier that produced an
/// accepted autonomous spin-torque orbit. Reusing the carrier preserves its
/// signed CPP/SOT source, target masks, and required lumped exchange mass.
pub fn plan_floquet_stability_from_auto_oscillator_source(
    problem: &ProblemIR,
    source_problem: &ProblemIR,
    source_stage_id: &str,
    source_plan: &ExecutionPlanIR,
    backend_override: Option<BackendTarget>,
) -> Result<ExecutionPlanIR, PlanError> {
    let reject = |reason: &str| PlanError {
        reasons: vec![format!("floquet_stability {reason}; fallback=none")],
    };
    let fullmag_ir::StudyIR::FloquetStability { stability, .. } = &problem.study else {
        return Err(reject("requires a FloquetStability analysis stage"));
    };
    let fullmag_ir::StudyIR::NonlinearDispersion { orbit, .. } = &source_problem.study else {
        return Err(reject(
            "source must be an earlier nonlinear_dispersion stage",
        ));
    };
    if source_stage_id.trim().is_empty() || stability.orbit_stage_id != source_stage_id {
        return Err(reject(
            "source stage identity does not match orbit_stage_id",
        ));
    }
    if orbit.method != fullmag_ir::NonlinearOrbitMethodIR::HbmS2
        || orbit.regime != fullmag_ir::NonlinearOrbitRegimeIR::AutoOscillator
        || stability
            .orbit_method
            .unwrap_or(fullmag_ir::NonlinearOrbitMethodIR::HbmS2)
            != fullmag_ir::NonlinearOrbitMethodIR::HbmS2
    {
        return Err(reject("requires an earlier auto_oscillator hbm_s2 source"));
    }
    if stability.modulation_q_grid.as_slice() != [[0.0; 3]] {
        return Err(reject(
            "auto_oscillator source requires exactly one Q=0 sector",
        ));
    }
    stability
        .validate()
        .map_err(|errors| PlanError { reasons: errors })?;
    orbit
        .validate()
        .map_err(|errors| PlanError { reasons: errors })?;
    if stability.hill_harmonics < orbit.harmonics {
        return Err(reject(
            "Hill truncation must cover the source orbit harmonics",
        ));
    }
    if !(2 * stability.hill_harmonics + 1..=128).contains(&orbit.output_phase_count) {
        return Err(reject(
            "source output_phase_count must be between 2*hill_harmonics+1 and 128",
        ));
    }
    let auto_oscillator = orbit
        .auto_oscillator
        .as_deref()
        .ok_or_else(|| reject("source is missing validated auto_oscillator parameters"))?;
    let point_count = auto_oscillator
        .continuation
        .as_ref()
        .map_or(Some(1), |policy| u64::from(policy.max_steps).checked_add(2))
        .ok_or_else(|| reject("requested source point count overflows"))?;
    stability
        .arc_step_selector
        .validate_for_point_count(point_count)
        .map_err(|reason| reject(&reason))?;

    let requested_backend = backend_override.unwrap_or(problem.backend_policy.requested_backend);
    if !matches!(requested_backend, BackendTarget::Auto | BackendTarget::Fem)
        || problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double
        || util::runtime_requests_cuda(problem) != util::runtime_requests_cuda(source_problem)
    {
        return Err(reject(
            "source and analysis must request the same native FEM device lane with FP64",
        ));
    }
    let gpu_requested = util::runtime_requests_cuda(problem);
    if gpu_requested {
        let runtime_is_strict = |problem: &ProblemIR| {
            let selection = problem
                .problem_meta
                .runtime_metadata
                .get("runtime_selection");
            selection
                .and_then(|value| value.get("execution_mode"))
                .and_then(serde_json::Value::as_str)
                .is_none_or(|mode| mode == "strict")
                && selection
                    .and_then(|value| {
                        value
                            .get("execution_precision")
                            .or_else(|| value.get("precision"))
                    })
                    .and_then(serde_json::Value::as_str)
                    .is_none_or(|precision| precision == "double")
                && problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Strict
                && problem.backend_policy.execution_precision
                    == fullmag_ir::ExecutionPrecision::Double
        };
        if !runtime_is_strict(problem) || !runtime_is_strict(source_problem) {
            return Err(reject("GPU source and analysis both require strict FP64"));
        }
    }
    if source_plan.common.resolved_backend != BackendTarget::Fem {
        return Err(reject(
            "accepted auto_oscillator source plan is not a FEM plan",
        ));
    }
    let fullmag_ir::BackendPlanIR::Fem(source_fem) = &source_plan.backend_plan else {
        return Err(reject(
            "accepted auto_oscillator source plan is not a FEM carrier",
        ));
    };
    if source_fem.fe_order != 1
        || source_fem.precision != fullmag_ir::ExecutionPrecision::Double
        || !source_fem.mesh.periodic_node_pairs.is_empty()
        || source_fem.use_consistent_mass != Some(false)
        || (gpu_requested && !source_fem.mesh.periodic_boundary_pairs.is_empty())
    {
        return Err(reject(
            "accepted auto_oscillator source must use finite P1 FP64 FEM with lumped exchange mass",
        ));
    }

    let mut analysis_problem = problem.clone();
    analysis_problem.backend_policy.requested_backend = requested_backend;
    let mut analysis_plan = plan(&analysis_problem)?;
    // The logical carrier has no MFEM device string yet. Compare the
    // requested bindings here. The runner resolves the engine and checks
    // the source receipt's ordinal and UUID against the actual Hill call.
    if gpu_requested
        && (source_plan.common.execution_mode != fullmag_ir::ExecutionMode::Strict
            || analysis_plan.provenance.gpu_selection != source_plan.provenance.gpu_selection)
    {
        return Err(reject("requires the same strict GPU selection as the accepted source"));
    }
    let fullmag_ir::BackendPlanIR::Fem(analysis_fem) = &mut analysis_plan.backend_plan else {
        return Err(reject("analysis did not resolve to a FEM carrier"));
    };
    // The source solver deliberately opts into lumped mass for exchange; make
    // the comparison use that same discretization policy. Preserve the
    // Floquet time-stage context in the returned plan, while comparing all
    // physical fields after normalizing only that stage metadata.
    analysis_fem.use_consistent_mass = source_fem.use_consistent_mass;
    if analysis_fem.current_modules != source_fem.current_modules
        || analysis_fem.field_drives != source_fem.field_drives
        || analysis_fem.solved_antenna_drive_bases != source_fem.solved_antenna_drive_bases
        || analysis_fem.mask_field_term_bases != source_fem.mask_field_term_bases
        || analysis_fem.current_density != source_fem.current_density
        || analysis_fem.spin_torque_contract != source_fem.spin_torque_contract
        || analysis_fem.charge_transport_plans != source_fem.charge_transport_plans
        || analysis_fem.spin_transport_plans != source_fem.spin_transport_plans
    {
        return Err(reject(
            "source or drive activation differs from the accepted auto_oscillator plan",
        ));
    }
    let analysis_time_stage =
        std::mem::replace(&mut analysis_fem.time_stage, source_fem.time_stage.clone());
    let physical_plan_matches = *analysis_fem == *source_fem;
    analysis_fem.time_stage = analysis_time_stage;
    if !physical_plan_matches {
        return Err(reject(
            "Floquet physical snapshot differs from its accepted auto_oscillator FEM source",
        ));
    }
    analysis_plan.provenance.notes.push(format!(
        "Floquet stability: source_stage={source_stage_id}, source_method=hbm_s2, source_regime=auto_oscillator, carrier_plan=reused_exactly, current=selected_accepted_orbit_point, goldstone=autonomous_source"
    ));
    Ok(analysis_plan)
}

fn nonlinear_auto_oscillator_magnetic_masks(
    fem: &fullmag_ir::FemPlanIR,
) -> Result<(Vec<bool>, Vec<bool>), String> {
    let node_count = fem.mesh.nodes.len();
    let element_count = fem.mesh.cell_count();
    let markers = if fem.mesh.element_markers.is_empty() {
        vec![1; element_count]
    } else if fem.mesh.element_markers.len() == element_count {
        fem.mesh.element_markers.clone()
    } else {
        return Err("auto_oscillator FEM element markers must match the resolved element count".into());
    };

    let mut magnetic_elements = vec![false; element_count];
    let mut has_magnetic_part = false;
    for part in &fem.mesh_parts {
        if part.role != fullmag_ir::FemMeshPartRole::MagneticObject {
            continue;
        }
        has_magnetic_part = true;
        match &part.element_selector {
            fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                let start = usize::try_from(*start)
                    .map_err(|_| format!("auto_oscillator mesh part '{}' element start overflows usize", part.id))?;
                let count = usize::try_from(*count)
                    .map_err(|_| format!("auto_oscillator mesh part '{}' element count overflows usize", part.id))?;
                let end = start.checked_add(count)
                    .ok_or_else(|| format!("auto_oscillator mesh part '{}' element range overflows", part.id))?;
                if end > element_count {
                    return Err(format!(
                        "auto_oscillator magnetic mesh part '{}' range [{start}, {end}) exceeds {element_count} elements",
                        part.id
                    ));
                }
                magnetic_elements[start..end].fill(true);
            }
            fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers: selected } => {
                for (index, marker) in markers.iter().enumerate() {
                    if selected.contains(marker) {
                        magnetic_elements[index] = true;
                    }
                }
            }
            other => {
                return Err(format!(
                    "auto_oscillator magnetic mesh part '{}' has non-element selector {other:?}",
                    part.id
                ));
            }
        }
    }
    if !has_magnetic_part {
        // Homogeneous legacy meshes may not carry explicit part roles. Their
        // normalized marker convention is 0=air and nonzero=magnetic.
        for (is_magnetic, marker) in magnetic_elements.iter_mut().zip(&markers) {
            *is_magnetic = *marker != 0;
        }
    } else {
        // Marker zero is always air, even if a stale selector accidentally
        // includes it. Absent markers were normalized above to marker 1.
        for (is_magnetic, marker) in magnetic_elements.iter_mut().zip(&markers) {
            *is_magnetic &= *marker != 0;
        }
    }

    let mut magnetic_nodes = vec![false; node_count];
    for (element, selected) in magnetic_elements.iter().copied().enumerate() {
        if !selected {
            continue;
        }
        let nodes = fem.mesh.cells.item_nodes(element).ok_or_else(|| {
            format!("auto_oscillator magnetic element {element} has no connectivity")
        })?;
        for node in nodes {
            let slot = magnetic_nodes.get_mut(*node as usize).ok_or_else(|| {
                format!("auto_oscillator magnetic element {element} references node {node} outside the mesh")
            })?;
            *slot = true;
        }
    }
    if !magnetic_elements.iter().any(|selected| *selected)
        || !magnetic_nodes.iter().any(|selected| *selected)
    {
        return Err("auto_oscillator FEM mesh has no resolved magnetic elements or nodes".into());
    }
    Ok((magnetic_nodes, magnetic_elements))
}

fn validate_resolved_auto_oscillator_plan(
    fem: &fullmag_ir::FemPlanIR,
    expected_j: f64,
    torque_kind: spin_torque::AutoOscillatorTorqueKind,
) -> Result<(), String> {
    if fem.mechanics.is_some() || fem.magnetoelastic.is_some() {
        return Err(
            "auto_oscillator does not support mechanics or magnetoelastic coupling".into(),
        );
    }
    if !fem.field_drives.is_empty()
        || !fem.solved_antenna_drive_bases.is_empty()
        || !fem.mask_field_term_bases.is_empty()
        || !fem.antenna_zeeman_masks.is_empty()
        || !fem.current_modules.is_empty()
        || !fem.charge_transport_plans.is_empty()
        || !fem.spin_transport_plans.is_empty()
        || fem.thermal_seed_config.is_some()
        || fem.temperature.is_some_and(|temperature| temperature != 0.0)
        || fem.has_oersted_cylinder
        || fem.oersted_current.is_some()
        || fem.oersted_radius.is_some()
        || fem.oersted_center.is_some()
        || fem.oersted_axis.is_some()
        || fem.oersted_field_xyz.is_some()
        || fem.oersted_realization.is_some()
    {
        return Err("auto_oscillator resolved FEM plan contains a forbidden drive, thermal, Oersted or transport source".into());
    }

    let (magnetic_nodes, magnetic_elements) = nonlinear_auto_oscillator_magnetic_masks(fem)?;
    let node_count = fem.mesh.nodes.len();
    let nodal_alpha = fem.material.alpha_field.as_deref();
    if nodal_alpha.is_some_and(|field| field.len() != node_count) {
        return Err("auto_oscillator FEM nodal alpha field must match the mesh node count".into());
    }
    if magnetic_nodes.iter().enumerate().any(|(node, active)| {
        let alpha = nodal_alpha.map_or(fem.material.damping, |field| field[node]);
        *active && (!alpha.is_finite() || alpha <= 0.0)
    }) {
        return Err("auto_oscillator requires finite positive Gilbert alpha on every active magnetic node".into());
    }

    let contract = fem
        .spin_torque_contract
        .as_ref()
        .ok_or_else(|| "auto_oscillator resolved FEM plan is missing its spin_torque_contract".to_string())?;
    if contract.target.is_none() {
        return Err("auto_oscillator torque contract requires an explicit magnetic target".into());
    }
    let target_nodes = contract
        .active_node_mask
        .as_deref()
        .ok_or_else(|| "auto_oscillator torque contract is missing active_node_mask".to_string())?;
    if target_nodes.len() != node_count || !target_nodes.iter().any(|selected| *selected) {
        return Err("auto_oscillator active_node_mask must be nonempty and match the full mesh node count".into());
    }
    if target_nodes
        .iter()
        .zip(&magnetic_nodes)
        .any(|(target, magnetic)| *target && !*magnetic)
    {
        return Err("auto_oscillator active_node_mask selects an air or nonmagnetic node".into());
    }

    match torque_kind {
        spin_torque::AutoOscillatorTorqueKind::Slonczewski => {
            if contract.formula_version != "slonczewski.fullmag.v2"
                || contract.realization_version.as_deref()
                    != Some("slonczewski_thin_layer_homogenized.v1")
                || contract.sot_current_density.is_some()
                || contract.sot_drive.is_some()
                || contract.sot_envelope.is_some()
            {
                return Err("auto_oscillator resolved CPP contract is not canonical thin-layer Slonczewski v2".into());
            }
            let target_elements = contract
                .active_element_mask
                .as_deref()
                .ok_or_else(|| "auto_oscillator CPP contract is missing active_element_mask".to_string())?;
            if target_elements.len() != magnetic_elements.len()
                || !target_elements.iter().any(|selected| *selected)
            {
                return Err("auto_oscillator CPP active_element_mask must be nonempty and match the full mesh element count".into());
            }
            for (element, selected) in target_elements.iter().copied().enumerate() {
                if selected && !magnetic_elements[element] {
                    return Err(format!(
                        "auto_oscillator CPP active_element_mask selects nonmagnetic element {element}"
                    ));
                }
            }
            let mut expected_nodes = vec![false; node_count];
            for (element, selected) in target_elements.iter().copied().enumerate() {
                if !selected {
                    continue;
                }
                let nodes = fem.mesh.cells.item_nodes(element).ok_or_else(|| {
                    format!("auto_oscillator CPP target element {element} has no connectivity")
                })?;
                for node in nodes {
                    let slot = expected_nodes.get_mut(*node as usize).ok_or_else(|| {
                        format!("auto_oscillator CPP target element {element} references node {node} outside the mesh")
                    })?;
                    *slot = true;
                }
            }
            if target_nodes != expected_nodes {
                return Err("auto_oscillator CPP active node and element masks do not describe the same magnetic target".into());
            }

            let current = fem
                .current_density
                .ok_or_else(|| "auto_oscillator CPP FEM plan is missing its signed current vector".to_string())?;
            if current.iter().any(|value| !value.is_finite()) {
                return Err("auto_oscillator CPP FEM current vector must be finite".into());
            }
            let raw_normal = contract
                .stack_normal
                .ok_or_else(|| "auto_oscillator CPP FEM contract is missing stack_normal".to_string())?;
            let scale = raw_normal.iter().map(|value| value.abs()).fold(0.0, f64::max);
            if !scale.is_finite() || scale == 0.0 {
                return Err("auto_oscillator CPP FEM stack_normal must be finite and nonzero".into());
            }
            let scaled = [raw_normal[0] / scale, raw_normal[1] / scale, raw_normal[2] / scale];
            let norm = (scaled[0] * scaled[0] + scaled[1] * scaled[1] + scaled[2] * scaled[2]).sqrt();
            if !norm.is_finite() || norm == 0.0 {
                return Err("auto_oscillator CPP FEM stack_normal must be finite and nonzero".into());
            }
            let normal = [scaled[0] / norm, scaled[1] / norm, scaled[2] / norm];
            let j0 = current[0] * normal[0] + current[1] * normal[1] + current[2] * normal[2];
            if !spin_torque::current_matches_fp64(j0, expected_j)
                || current
                    .iter()
                    .zip(normal.map(|component| component * j0))
                    .any(|(actual, expected)| {
                        !spin_torque::current_matches_fp64(*actual, expected)
                    })
            {
                return Err("auto_oscillator CPP FEM current must equal signed J0 times normalized stack_normal".into());
            }
        }
        spin_torque::AutoOscillatorTorqueKind::PrescribedSot => {
            if contract.formula_version != "prescribed_sot.fullmag.v1"
                || contract.sot_envelope.is_some()
                || contract.active_element_mask.is_some()
                || fem.current_density.is_some()
            {
                return Err("auto_oscillator resolved SOT contract must be signed-scalar v1 without envelope or CPP current".into());
            }
            let contract_current = contract
                .sot_current_density
                .ok_or_else(|| "auto_oscillator SOT contract is missing sot_current_density".to_string())?;
            let drive_current = match contract.sot_drive.as_ref() {
                Some(fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                    current_density_apm2,
                    envelope: None,
                    ..
                }) => *current_density_apm2,
                _ => return Err("auto_oscillator SOT contract must retain SignedScalar with no envelope".into()),
            };
            if !spin_torque::current_matches_fp64(contract_current, expected_j)
                || !spin_torque::current_matches_fp64(drive_current, expected_j)
                || !spin_torque::current_matches_fp64(contract_current, drive_current)
            {
                return Err("auto_oscillator SOT plan scalars must both match the authored signed current".into());
            }
        }
    }
    Ok(())
}

fn finalize_execution_plan(
    problem: &ProblemIR,
    compute_resources: Option<&fullmag_ir::ComputeResourcesIR>,
    mut execution_plan: ExecutionPlanIR,
) -> Result<ExecutionPlanIR, PlanError> {
    if let Some(formulation) = problem.backend_policy.discretization_hints.as_ref()
        .and_then(|hints| hints.fem.as_ref())
        .and_then(|fem| fem.p2_formulation)
    {
        execution_plan.provenance.notes.push(format!(
            "fem.p2_formulation={}", formulation.as_str()
        ));
    }
    for monitor_plan in sampling::resolve_texture_monitors(problem)? {
        execution_plan
            .provenance
            .notes
            .push(monitor_plan.provenance_note());
    }
    execution_plan
        .provenance
        .notes
        .extend(antenna_waveform_bandwidth_notes(problem));
    execution_plan
        .provenance
        .notes
        .push(antenna_waveform_bandwidth_aggregate_note(problem));
    execution_plan
        .provenance
        .notes
        .extend(antenna_validity_notes(problem));

    if problem.physics_graph.is_some() {
        let notes = physics_graph_provenance_notes(problem, execution_plan.common.resolved_backend)
            .map_err(|reasons| PlanError { reasons })?;
        execution_plan.provenance.notes.extend(notes);
        execution_plan.provenance.physics_graph =
            physics_graph_runtime_provenance(problem, &execution_plan.backend_plan)
                .map_err(|reasons| PlanError { reasons })?;
    }

    execution_plan.provenance.gpu_selection =
        extract_gpu_selection_provenance(problem, compute_resources);

    if matches!(problem.study, StudyIR::DispersiveNep { .. }) {
        execution_plan.provenance.dispersive_nep_binding_sha256 =
            Some(dispersive_nep::binding_sha256(problem, &execution_plan)?);
    }

    Ok(execution_plan)
}

fn extract_gpu_selection_provenance(
    problem: &ProblemIR,
    resources: Option<&fullmag_ir::ComputeResourcesIR>,
) -> Option<fullmag_ir::GpuSelectionProvenanceIR> {
    let legacy_device_index = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(|selection| selection.get("device_index"))
        .and_then(|value| value.as_i64())
        .and_then(|ordinal| i32::try_from(ordinal).ok())
        .filter(|ordinal| *ordinal >= 0);

    if let Some(gpu) = resources.and_then(|res| res.gpu.as_ref()) {
        return Some(fullmag_ir::GpuSelectionProvenanceIR {
            requested_selector: gpu.selector,
            requested_device_uuids: gpu.device_uuids.clone(),
            requested_device_index: legacy_device_index,
            selection_policy: gpu.selection_policy,
            allocation_mode: gpu.allocation_mode,
            min_vram_bytes: gpu.vram_per_device_bytes,
            ..Default::default()
        });
    }

    if let Some(ordinal) = legacy_device_index {
        let legacy_uuid = problem
            .problem_meta
            .runtime_metadata
            .get("runtime_selection")
            .and_then(|selection| selection.get("legacy_cuda_binding"))
            .and_then(|binding| binding.get("gpu_uuid"))
            .and_then(|value| value.as_str())
            .map(str::to_owned);
        let (selector, uuids) = match legacy_uuid {
            Some(uuid) => (fullmag_ir::GpuSelectorIR::Required, vec![uuid]),
            None => (fullmag_ir::GpuSelectorIR::AnyCompatible, Vec::new()),
        };
        return Some(fullmag_ir::GpuSelectionProvenanceIR {
            requested_selector: selector,
            requested_device_uuids: uuids,
            requested_device_index: Some(ordinal),
            selection_policy: fullmag_ir::GpuSelectionPolicyIR::Auto,
            allocation_mode: fullmag_ir::GpuAllocationModeIR::OnCompute,
            min_vram_bytes: None,
            ..Default::default()
        });
    }

    None
}

fn has_active_finite_k_source(problem: &ProblemIR) -> bool {
    problem.field_drives.iter().any(|drive| {
        util::field_drive_is_active(drive, problem)
            && (!matches!(drive.target, fullmag_ir::FieldTargetIR::Global {})
                || matches!(drive.spatial_profile, fullmag_ir::FieldSpatialProfileIR::GeometryMask { .. }))
    }) || problem.solved_antenna_drives.iter().any(|drive| {
        drive.peak_current_a.is_finite()
            && drive.peak_current_a != 0.0
            && util::drive_activation_is_active(&drive.activation, problem)
    }) || !mask_field::active_mask_field_drives(problem).is_empty()
}

#[cfg(test)]
#[test]
fn finite_k_source_gate_respects_antenna_stage_and_current() {
    let mut problem = ProblemIR::bootstrap_example();
    problem.field_drives.clear();
    problem.problem_meta.runtime_metadata.insert("active_stage_id".into(), serde_json::json!("run"));
    problem.solved_antenna_drives = vec![SolvedAntennaDriveIR {
        id: "antenna-drive".into(),
        name: "Antenna drive".into(),
        projection_ref: "projection".into(),
        port_mode_id: "port".into(),
        peak_current_a: 1e-3,
        waveform: TimeDependenceIR::Constant,
        bandwidth_declaration: None,
        time_origin: FieldTimeOriginIR::StageLocal,
        activation: DriveActivationIR::StageIds { stage_ids: vec!["other".into()] },
    }];
    assert!(!has_active_finite_k_source(&problem));
    problem.field_drives.push(RegionalFieldDriveIR {
        id: "global-drive".into(),
        name: "Global drive".into(),
        kind: FieldDriveKindIR::Regional,
        enabled: true,
        target: FieldTargetIR::Global {},
        amplitude_b_t: 1e-3,
        direction: [0.0, 1.0, 0.0],
        spatial_profile: FieldSpatialProfileIR::Uniform {},
        waveform: TimeDependenceIR::Constant,
        time_origin: FieldTimeOriginIR::StageLocal,
        activation: DriveActivationIR::AllTimeEvolution {},
        migration: None,
    });
    assert!(!has_active_finite_k_source(&problem), "global companion must not activate an antenna assigned to another stage");
    problem.field_drives[0].spatial_profile = FieldSpatialProfileIR::GeometryMask {
        object_id: "strip".into(),
        envelope: FieldEnvelopeIR::Uniform {},
    };
    assert!(has_active_finite_k_source(&problem));
    problem.field_drives[0].enabled = false;
    assert!(!has_active_finite_k_source(&problem));
    problem.solved_antenna_drives[0].activation = DriveActivationIR::StageIds { stage_ids: vec!["run".into()] };
    assert!(has_active_finite_k_source(&problem));
    for current in [0.0, f64::NAN, f64::INFINITY] {
        problem.solved_antenna_drives[0].peak_current_a = current;
        assert!(!has_active_finite_k_source(&problem));
    }
    problem.solved_antenna_drives[0].peak_current_a = -1e-3;
    assert!(has_active_finite_k_source(&problem));
}

/// Plan one explicit static antenna basis solve without authorizing LLG,
/// relaxation, eigenmode, or frequency-response execution.
pub fn plan_antenna_field_solve(
    problem: &ProblemIR,
    stage_id: &str,
    port_mode_id: &str,
) -> Result<AntennaFieldSolvePlanIR, PlanError> {
    antenna_field_solve::plan_antenna_field_solve_v03(problem, stage_id, port_mode_id)
}

#[cfg(test)]
mod tests;

pub use study_lowering::{validate_closed_loop_operation, validate_retained_current_field_operation, validate_retained_direct_field_operation, validate_retained_preparation_field_operation, STUDY_EXECUTION_PLAN_SCHEMA_V4};
