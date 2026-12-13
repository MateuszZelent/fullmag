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
mod compute_resources;
mod current_transport;
mod dispersive_nep;
mod error;
mod execution_profile_guard;
mod fdm;
mod fem;
mod geometry;
mod magnetization_textures;
mod mask_field;
mod magnetization_textures_v2;
mod material;
mod material_transition;
mod mechanics;
mod mesh;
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
    resolve_auto_sampling_for_stage, validate_continuous_autosave_targets,
    validate_stage_autosave_capabilities, ResolvedAutosaveClock, ResolvedStageAutosave,
    SamplingResolutionIR, SAMPLING_RESOLUTION_SCHEMA_VERSION,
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
    pack_geometry_only_shared_domain_mesh_with_regions(
        mesh,
        region_markers,
        &[],
        &std::collections::BTreeMap::new(),
    )
}

/// Packs a geometry-only shared-domain mesh that may also carry conformal
/// object-region element markers owned by scene objects.
pub fn pack_geometry_only_shared_domain_mesh_with_regions(
    mesh: &fullmag_ir::MeshIR,
    region_markers: &[fullmag_ir::FemDomainRegionMarkerIR],
    object_region_markers: &[fullmag_ir::FemDomainRegionMarkerIR],
    region_owners: &std::collections::BTreeMap<String, String>,
) -> Result<
    (
        fullmag_ir::MeshIR,
        Vec<fullmag_ir::FemObjectSegmentIR>,
        Vec<fullmag_ir::FemMeshPartIR>,
    ),
    String,
> {
    let mut entries: Vec<mesh::SharedDomainRegionEntry> = region_markers
        .iter()
        .map(|region| mesh::SharedDomainRegionEntry {
            object_id: region.geometry_name.clone(),
            geometry_id: region.geometry_name.clone(),
            marker: region.marker,
        })
        .collect();
    let active_markers: std::collections::BTreeSet<u32> =
        mesh.element_markers.iter().copied().collect();
    for region_marker in object_region_markers {
        if !active_markers.contains(&region_marker.marker) {
            continue;
        }
        let owner_object_id = region_owners
            .get(&region_marker.geometry_name)
            .cloned()
            .unwrap_or_else(|| region_marker.geometry_name.clone());
        entries.push(mesh::SharedDomainRegionEntry {
            object_id: owner_object_id,
            geometry_id: region_marker.geometry_name.clone(),
            marker: region_marker.marker,
        });
    }
    mesh::reorder_shared_domain_mesh_with_entries(mesh, entries, true)
}

/// Plans a `ProblemIR` into an `ExecutionPlanIR`.
///
/// Current planner coverage:
/// - executable FDM: `Box | Cylinder | SinWaveguide | ArchWaveguide | ImportedGeometry + precomputed active_mask`
///   with the narrow interaction subset,
/// - executable multilayer FDM for stacked multi-body cases,
/// - executable FEM / FEM eigen with precomputed mesh assets.
pub fn plan(problem: &ProblemIR) -> Result<ExecutionPlanIR, PlanError> {
    execution_profile_guard::validate_bound_intent(problem).map_err(|reason| PlanError {
        reasons: vec![reason],
    })?;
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

    let tw_bloch_floquet = matches!(
        &problem.study,
        StudyIR::FloquetStability { stability, .. }
            if stability.orbit_method == Some(fullmag_ir::NonlinearOrbitMethodIR::TwBlochS2)
    );
    if floquet_stability || dispersive_nep {
        let study = if floquet_stability { "floquet_stability" } else { "dispersive_nep" };
        if resolved_backend != BackendTarget::Fem || util::runtime_requests_cuda(problem) {
            errors.push(format!("{study} requires native FEM CPU; fallback=none"));
        }
        if problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double {
            errors.push(format!("{study} requires FP64"));
        }
    }
    if nonlinear_orbit {
        if resolved_backend != BackendTarget::Fem || util::runtime_requests_cuda(problem) {
            errors.push("nonlinear_dispersion currently requires native FEM CPU; fallback=none".into());
        }
        if problem.backend_policy.execution_precision == fullmag_ir::ExecutionPrecision::Single {
            errors.push("nonlinear_dispersion requires FP64".into());
        }
        if !driven_frc && problem.materials.iter().any(|m| {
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
    mtj::validate_mtj_problem_legality(
        problem,
        resolved_backend,
        resolved_backend == BackendTarget::Fdm && routes_to_fdm_multilayer(problem),
    )?;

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
            if let StudyIR::Eigenmodes {
                include_mechanics, ..
            } = problem.study
            {
                if include_mechanics {
                    fdm::plan_fdm_eigen(problem, resolved_backend)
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
            "Floquet stability: requested_device={}, resolved_device=cpu, operator=periodic_llg_variational, periodic_axis_mask={periodic_axes:#x}",
            util::runtime_device_request(problem).unwrap_or("auto")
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
        } else if !driven_frc && !fem.mesh.periodic_node_pairs.is_empty() {
            Some("nonlinear_dispersion conservative hbm_s2 does not support periodic node constraints")
        } else if !driven_frc && (fem.material.damping != 0.0 || resolved_damping.iter().any(|&a| a != 0.0)) {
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
            }) || !problem.spin_torque_modules.is_empty() ||
            problem.current_density.is_some_and(|j| j.iter().any(|&v| v != 0.0)) {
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
            "Nonlinear LLG orbit: requested_device={}, resolved_device=cpu, projection=hbm_s2, regime={}, periodic_axis_mask={periodic_axes:#x}",
            util::runtime_device_request(problem).unwrap_or("auto"),
            if driven_frc { "driven_frc" } else { "conservative_nnm" }
        ));
    }
    finalize_execution_plan(problem, parsed_compute_resources.as_ref(), execution_plan)
}

fn finalize_execution_plan(
    problem: &ProblemIR,
    compute_resources: Option<&fullmag_ir::ComputeResourcesIR>,
    mut execution_plan: ExecutionPlanIR,
) -> Result<ExecutionPlanIR, PlanError> {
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
