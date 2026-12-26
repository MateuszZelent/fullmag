use crate::types::{AuxiliaryArtifact, FieldSnapshot, RunError, TransportExecutionProvenance};
use fullmag_fem_sys as ffi;
use fullmag_ir::{
    ConservativeCurrentBoundaryRoleIR, ConservativeCurrentClosureIR, FemCellTypeIR, FemPlanIR,
    MeshIR, ResolvedFemConservativeCurrentViewIR,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::f64::consts::PI;
use std::ffi::{CStr, CString};
use std::ptr;

const CONSTITUTIVE_VERSION: &str = "transport_constitutive.one_way.fullmag.v1";
const OPERATOR_VERSION: &str = "fem_charge_spin_conforming_h1_p1.transparent.v1";
const M2_CONSTITUTIVE_VERSION: &str = "transport_constitutive.reciprocal.fullmag.v1";
const M2_OPERATOR_VERSION: &str = "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1";
const PHYSICAL_RESIDUAL_VERSION: &str = "transport_balance_integrated_l2.v1";
pub(crate) const DIRECT_OERSTED_MAX_SOURCE_TARGET_PAIRS: u64 =
    fullmag_ir::ANTENNA_DIRECT_OERSTED_MAX_SOURCE_TARGET_PAIRS;

fn preflight_direct_oersted_pair_budget(
    source_cell_count: usize,
    target_count: usize,
) -> Result<u64, RunError> {
    preflight_direct_oersted_pair_budget_with_limit(
        source_cell_count, target_count, DIRECT_OERSTED_MAX_SOURCE_TARGET_PAIRS,
        fullmag_ir::ANTENNA_DIRECT_OERSTED_BUDGET_POLICY_V1,
    )
}

fn preflight_direct_oersted_pair_budget_with_limit(
    source_cell_count: usize,
    target_count: usize,
    maximum_pairs: u64,
    policy_version: &str,
) -> Result<u64, RunError> {
    if source_cell_count == 0 || target_count == 0 {
        return Err(RunError {
            message: format!(
                "antenna Oersted preflight requires nonempty source tetrahedra and target points ({source_cell_count} source tetrahedra x {target_count} target points)"
            ),
        });
    }
    let source_count = u64::try_from(source_cell_count).map_err(|_| RunError {
        message: "antenna Oersted preflight source cell count is not representable".into(),
    })?;
    let target_count = u64::try_from(target_count).map_err(|_| RunError {
        message: "antenna Oersted preflight target point count is not representable".into(),
    })?;
    let pairs = source_count.checked_mul(target_count).ok_or_else(|| RunError {
        message: format!(
            "antenna Oersted preflight source-target pair count overflows: {source_count} source tetrahedra x {target_count} target points"
        ),
    })?;
    if pairs > maximum_pairs {
        return Err(RunError {
            message: format!(
                "antenna Oersted preflight policy='{}' requires {pairs} source-target pairs ({source_count} source tetrahedra x {target_count} target points), exceeding the limit {maximum_pairs}; reduce the authored target resolution or select the qualified vector-potential realization",
                policy_version,
            ),
        });
    }
    Ok(pairs)
}

pub(crate) fn preflight_direct_oersted_pair_budget_for_evaluations(
    source_cell_count: usize,
    target_count: usize,
    evaluation_count: usize,
) -> Result<u64, RunError> {
    if evaluation_count == 0 {
        return Ok(0);
    }
    let pairs_per_evaluation =
        preflight_direct_oersted_pair_budget(source_cell_count, target_count)?;
    let evaluation_count = u64::try_from(evaluation_count).map_err(|_| RunError {
        message: "antenna Oersted preflight evaluation count is not representable".into(),
    })?;
    let total_pairs = pairs_per_evaluation
        .checked_mul(evaluation_count)
        .ok_or_else(|| RunError {
            message: format!(
                "antenna Oersted preflight global pair count overflows: {pairs_per_evaluation} pairs per evaluation x {evaluation_count} evaluations"
            ),
        })?;
    if total_pairs > DIRECT_OERSTED_MAX_SOURCE_TARGET_PAIRS {
        return Err(RunError {
            message: format!(
                "antenna Oersted preflight policy='{}' global budget requires {total_pairs} source-target pairs ({pairs_per_evaluation} per evaluation x {evaluation_count} evaluations), exceeding the limit {DIRECT_OERSTED_MAX_SOURCE_TARGET_PAIRS}; reduce the authored target resolution, reduce the number of simultaneous sources, or select the qualified vector-potential realization",
                fullmag_ir::ANTENNA_DIRECT_OERSTED_BUDGET_POLICY_V1,
            ),
        });
    }
    Ok(total_pairs)
}

mod artifact_identity;
mod descriptor;
mod direct_oersted_snapshot;
#[path = "surface_rt0.rs"]
mod surface_rt0;
use surface_rt0::SurfaceSnapshotBuffer;
#[path = "retained_surface_rt0.rs"]
mod retained_surface_rt0;
#[path = "retained_rt0_source.rs"]
mod retained_rt0_source;
#[path = "retained_direct_rt0.rs"]
mod retained_direct_rt0;
pub(crate) use retained_direct_rt0::{evaluate_retained_rt0_direct, verify_retained_dtq_binding};
pub(crate) use retained_surface_rt0::evaluate_retained_rt0_surface;
use crate::antenna_field_solution::surface_rt0_evidence_v1::SurfaceRt0Snapshot;
mod closed_loop_source_snapshot;
mod prepared_closed_loop;
pub(crate) use prepared_closed_loop::{NativeFemPreparedClosedLoopChargeRequest, PreparedClosedLoopRuntimeBinding, PreparedClosedLoopAcceptedSnapshot};
pub(crate) use closed_loop_source_snapshot::ClosedLoopSourceSnapshot;
use closed_loop_source_snapshot::SourceSnapshotBuffer;
mod provenance;
mod publication;
mod stage_cache;

pub(crate) use descriptor::preflight_transport_plans;
pub(crate) use direct_oersted_snapshot::DirectOerstedSnapshot;
use direct_oersted_snapshot::SnapshotBuffer;
use publication::transport_field_snapshots;
use stage_cache::{
    validate_plan as validate_stage_cache_plan, SteadySourceStageCoordinator,
    STEADY_SOURCE_CACHE_POLICY,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeFemSteadyTransportExecution {
    CpuDouble,
    /// Representable for fail-closed preflight testing, but unavailable in M1.
    #[allow(dead_code)]
    GpuDouble,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeFemSteadyTransportConstitutiveModel {
    OneWay,
    ReciprocalM2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeFemSteadyTransportInterface {
    TransparentConformingH1,
    /// Representable for fail-closed preflight testing, but unavailable in M1.
    #[allow(dead_code)]
    MixingBrokenH1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeFemSteadyTransportGauge {
    BoundaryReference,
    ZeroMeanPotential,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeFemSteadyTransportOerstedMethod {
    DirectTetraQuadrature,
    FemVectorPotential,
    AnalyticRt0Surface,
}

#[derive(Debug, Clone)]
pub(crate) struct NativeFemSteadyTransportRequest {
    pub mesh: MeshIR,
    pub execution: NativeFemSteadyTransportExecution,
    pub interface: NativeFemSteadyTransportInterface,
    pub gauge: NativeFemSteadyTransportGauge,
    pub constitutive_model: NativeFemSteadyTransportConstitutiveModel,
    pub constitutive_version: String,
    pub operator_version: String,
    pub physical_residual_version: String,
    pub charge_conductivity_spm_per_element: Vec<f64>,
    pub magnetization: Vec<[f64; 3]>,
    pub sigma_s_spm: f64,
    pub sigma_parallel_spm: Option<f64>,
    pub sigma_perpendicular_spm: Option<f64>,
    pub sigma_ahe_spm: Option<f64>,
    pub polarization_p: f64,
    pub theta_sh: f64,
    pub lambda_sf_m: f64,
    pub lambda_j_m: Option<f64>,
    pub lambda_phi_m: Option<f64>,
    pub gamma_e_per_ts: f64,
    pub saturation_magnetization_apm: f64,
    pub relative_tolerance: f64,
    pub absolute_tolerance: f64,
    pub maximum_iterations: u32,
    pub charge_dirichlet: Vec<(u32, f64)>,
    pub spin_dirichlet: Vec<(u32, [f64; 3])>,
}

#[derive(Debug, Clone)]
pub(crate) struct NativeFemSteadyTransportResult {
    pub electric_potential_v: Vec<f64>,
    pub charge_current_density_xyz_apm2: Vec<[f64; 3]>,
    pub spin_potential_xyz_v: Vec<[f64; 3]>,
    pub spin_current_tensor_row_major_qia_apm2: Vec<[f64; 9]>,
    pub torque_xyz_per_s: Vec<[f64; 3]>,
    pub charge_iterations: u32,
    pub charge_relative_residual: f64,
    pub net_boundary_current_a: f64,
    pub current_density_volume_average_apm2: [f64; 3],
    pub spin_iterations: u32,
    pub spin_relative_residual: f64,
    pub boundary_spin_flux_a: [f64; 3],
    pub reaction_integral_a: [f64; 3],
    pub angular_momentum_balance_apm2: [f64; 3],
    pub torque_volume_average_per_s: [f64; 3],
    pub torque_l2_per_s: f64,
    pub diagnostics: Value,
    pub constitutive_version: String,
    pub operator_version: String,
    pub physical_residual_version: String,
    pub resolved_execution: String,
    pub resolved_interface: String,
}

#[derive(Debug, Clone)]
pub(crate) struct NativeFemChargePotentialSnapshot {
    pub electric_potential_v: Vec<f64>,
    pub stable_vertex_ids: Vec<u64>,
    pub vertex_positions_xyz_m: Vec<[f64; 3]>,
    pub stable_vertex_id_version: String,
    pub source_view_identity_digest: String,
}

fn validate_charge_potential_snapshot(
    snapshot: &NativeFemChargePotentialSnapshot,
    expected_ids: &[u64],
    expected_positions: &[[f64; 3]],
    expected_source_digest: &str,
) -> Result<(), RunError> {
    if expected_ids.is_empty()
        || snapshot.electric_potential_v.len() != expected_ids.len()
        || snapshot.stable_vertex_ids.as_slice() != expected_ids
        || snapshot.vertex_positions_xyz_m.as_slice() != expected_positions
        || expected_positions.len() != expected_ids.len()
        || snapshot.stable_vertex_id_version != "stable_mesh_vertex_u64.v1"
        || snapshot.source_view_identity_digest != expected_source_digest
        || expected_source_digest.len() != 64
        || !expected_source_digest
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        || snapshot.electric_potential_v.iter().any(|value| !value.is_finite())
        || snapshot.vertex_positions_xyz_m.iter().flatten().any(|value| !value.is_finite())
        || snapshot.stable_vertex_ids.iter().copied().collect::<std::collections::HashSet<_>>().len()
            != expected_ids.len()
    {
        return Err(RunError {
            message: "native FEM charge snapshot has invalid values, vertex ordering or RT0 source identity".into(),
        });
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct NativeFemSteadyTransportRt0Result {
    pub charge_potential_snapshot: NativeFemChargePotentialSnapshot,
    pub prepared_closed_loop_source_snapshot: Option<PreparedClosedLoopAcceptedSnapshot>,
    pub rt0_dof_values: Vec<f64>,
    pub canonical_face_records: Vec<([u64; 3], f64)>,
    pub max_element_divergence_a: f64,
    pub max_internal_face_jump_a: f64,
    pub net_outer_flux_a: f64,
    pub electrode_balance_relative: f64,
    pub max_closure_interface_mismatch_a: f64,
    pub scaled_kkt_residual: f64,
    pub correction_norm_mw: f64,
    pub operator_version: String,
    pub fe_space: String,
    pub flux_unit: String,
    pub canonical_face_digest: String,
    pub balance_certificate_digest: String,
    pub view_identity_digest: String,
    pub diagnostics: Value,
    pub oersted_h_xyz_apm: Option<Vec<f64>>,
    pub oersted_operator_version: Option<String>,
    pub oersted_source_view_identity_digest: Option<String>,
    pub oersted_source_target_pairs: Option<u64>,
    pub oersted_refined_pairs: Option<u64>,
    pub oersted_unconverged_pair_count: Option<u64>,
    pub oersted_maximum_pair_error_apm: Option<f64>,
    pub oersted_diagnostics: Option<Value>,
    pub oersted_quadrature_snapshot: Option<DirectOerstedSnapshot>,
    pub oersted_surface_snapshot: Option<SurfaceRt0Snapshot>,
}

pub(crate) struct NativeFemSteadyTransportBundle {
    pub artifacts: Vec<AuxiliaryArtifact>,
    pub field_snapshots: Vec<FieldSnapshot>,
    pub provenance: Vec<TransportExecutionProvenance>,
    /// Optional field derived from the solved FEM charge current.  This is
    /// kept outside `FemPlanIR` until charge has converged, so a stale or
    /// prescribed current cannot be mistaken for the solved source.
    pub oersted_field_xyz: Option<Vec<f64>>,
}

struct NativeFemOerstedField {
    field: Vec<f64>,
    operator_version: String,
    source_view_identity_digest: String,
    source_target_pairs: Option<u64>,
    refined_pairs: Option<u64>,
    unconverged_pair_count: Option<u64>,
    maximum_pair_error_apm: Option<f64>,
    diagnostics: Value,
    quadrature_snapshot: Option<DirectOerstedSnapshot>,
}

pub(crate) fn execute_native_fem_steady_transport_plans(
    plan: &FemPlanIR,
) -> Result<Option<NativeFemSteadyTransportBundle>, RunError> {
    if plan.spin_transport_plans.is_empty() {
        return Ok(None);
    }
    let prepared = preflight_transport_plans(plan)?;
    let mut records = Vec::with_capacity(plan.spin_transport_plans.len());
    let mut provenance = Vec::with_capacity(plan.spin_transport_plans.len());
    let mut field_snapshots = Vec::new();
    let mut oersted_field_xyz: Option<Vec<f64>> = None;
    let mut aggregate_oersted_source_kinds = Vec::new();
    let mut steady_source_stages = SteadySourceStageCoordinator::default();
    let oersted_method = match plan.oersted_realization {
        Some(fullmag_ir::OerstedRealization::FemVectorPotential) => {
            NativeFemSteadyTransportOerstedMethod::FemVectorPotential
        }
        Some(fullmag_ir::OerstedRealization::DirectTetraQuadrature)
        | Some(fullmag_ir::OerstedRealization::BiotSavartMidpoint)
        | None => NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature,
        Some(fullmag_ir::OerstedRealization::InfiniteCylinder) => {
            return Err(RunError {
                message: "FEM steady transport Oersted does not support infinite_cylinder realization".into(),
            });
        }
    };
    if oersted_method == NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature {
        let oersted_evaluation_count = prepared
            .iter()
            .filter(|prepared| {
                prepared
                    .resolved
                    .fem_cpu_double
                    .as_ref()
                    .is_some_and(|descriptor| descriptor.oersted_source_bound)
            })
            .count();
        preflight_direct_oersted_pair_budget_for_evaluations(
            plan.mesh.cell_count(),
            plan.mesh.nodes.len(),
            oersted_evaluation_count,
        )?;
    }
    for prepared in prepared {
        let resolved = prepared.resolved;
        let stage_cache_key = validate_stage_cache_plan(resolved)?;
        let oersted_targets = resolved
            .fem_cpu_double
            .as_ref()
            .filter(|descriptor| descriptor.oersted_source_bound)
            .map(|_| -> Result<&[[f64; 3]], RunError> { Ok(match oersted_method {
                NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature => {
                    plan.mesh.nodes.as_slice()
                }
                NativeFemSteadyTransportOerstedMethod::FemVectorPotential => &[][..],
                NativeFemSteadyTransportOerstedMethod::AnalyticRt0Surface => return Err(RunError { message: "RT0 surface requires prepared closed-loop inspection".into() }),
            }) }).transpose()?;
        let rt0_view = if let Some(view) = resolved
            .fem_cpu_double
            .as_ref()
            .and_then(|descriptor| descriptor.conservative_current_view.as_ref())
        {
            Some(solve_native_fem_steady_transport_rt0(
                &prepared.request,
                view,
                oersted_method,
                oersted_targets,
            )?)
        } else {
            None
        };
        let result = solve_native_fem_steady_transport(&prepared.request)?;
        let mut transport_provenance = prepared.provenance;
        let mut module_oersted_field_xyz = None;
        if let Some(rt0) = rt0_view.as_ref() {
            transport_provenance.conservative_current_view_identity_digest =
                Some(rt0.view_identity_digest.clone());
            transport_provenance.conservative_current_balance_certificate_digest =
                Some(rt0.balance_certificate_digest.clone());
            if let Some(key) = stage_cache_key.as_ref() {
                steady_source_stages.begin_attempt()?;
                let initial_observation =
                    steady_source_stages.observe_stage(key, &rt0.view_identity_digest)?;
                if initial_observation == stage_cache::CacheObservation::Miss {
                    steady_source_stages
                        .publish_solve(key.clone(), rt0.view_identity_digest.clone())?;
                }
                // Bind the first RHS explicitly. A future native stage
                // callback must repeat this identity check before reusing the
                // immutable source; a changed key cannot cross the boundary.
                let observation =
                    steady_source_stages.observe_stage(key, &rt0.view_identity_digest)?;
                steady_source_stages.accept_attempt()?;
                transport_provenance.stage_cache_policy = Some(STEADY_SOURCE_CACHE_POLICY.into());
                transport_provenance.stage_cache_key_digest = Some(key.digest());
                transport_provenance.stage_cache_last_observation =
                    Some(format!("{observation:?}").to_ascii_lowercase());
                transport_provenance.stage_cache_hit_count =
                    Some(steady_source_stages.cache().hits());
                transport_provenance.stage_cache_miss_count =
                    Some(steady_source_stages.cache().misses());
                transport_provenance.stage_cache_invalidation_count =
                    Some(steady_source_stages.cache().invalidations());
            }
        }
        if let Some(descriptor) = resolved.fem_cpu_double.as_ref() {
            if descriptor.oersted_source_bound {
                if let Some(rt0) = rt0_view.as_ref() {
                    let field = rt0.oersted_h_xyz_apm.as_ref().ok_or_else(|| RunError {
                        message: format!(
                            "FEM conservative RT0 source '{}' did not publish the selected Oersted field (view_identity_digest={})",
                            resolved.current_source_id, rt0.view_identity_digest
                        ),
                    })?;
                    if field.len() != plan.mesh.nodes.len() * 3 {
                        return Err(RunError {
                            message: format!(
                                "FEM OE-F1 field length {} does not match {} target mesh nodes",
                                field.len(),
                                plan.mesh.nodes.len()
                            ),
                        });
                    }
                    if field.iter().any(|value| !value.is_finite()) {
                        return Err(RunError {
                            message: "FEM OE-F1 field contains a non-finite value".into(),
                        });
                    }
                    let field_sha256 = sha256_f64_slice(field);
                    let source_kind = match oersted_method {
                        NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature => {
                            "fem_conservative_current_rt0_view.v1"
                        }
                        NativeFemSteadyTransportOerstedMethod::FemVectorPotential => {
                            "fem_conservative_current_rt0_vector_potential.v1"
                        }
                        NativeFemSteadyTransportOerstedMethod::AnalyticRt0Surface => return Err(RunError { message: "RT0 surface requires prepared closed-loop inspection".into() }),
                    };
                    transport_provenance.oersted_source_kind = Some(source_kind.into());
                    transport_provenance.oersted_field_sha256 = Some(field_sha256);
                    module_oersted_field_xyz = Some(field.clone());
                    aggregate_oersted_source_kinds.push(source_kind.to_string());
                    add_flat_field(
                        oersted_field_xyz.get_or_insert_with(|| vec![0.0; field.len()]),
                        field,
                    )?;
                } else {
                    if oersted_method == NativeFemSteadyTransportOerstedMethod::FemVectorPotential {
                        return Err(RunError {
                            message: format!(
                                "FEM OE-F2 source '{}' has no immutable RT0 view; refusing midpoint fallback",
                                resolved.current_source_id
                            ),
                        });
                    }
                    let field = solved_current_midpoint_biot_savart_field(
                        &plan.mesh,
                        &descriptor.charge_domain.element_mask,
                        &result.charge_current_density_xyz_apm2,
                    )?;
                    let field_sha256 = sha256_f64_slice(&field);
                    let current_sha256 = sha256_vec3_slice(&result.charge_current_density_xyz_apm2);
                    let mesh_source_sha256 =
                        sha256_mesh_source(&plan.mesh, &descriptor.charge_domain.element_mask)?;
                    transport_provenance.oersted_source_kind =
                        Some("solved_current_h1_nodal_midpoint_reference".into());
                    transport_provenance.oersted_source_current_sha256 = Some(current_sha256);
                    transport_provenance.oersted_mesh_source_sha256 = Some(mesh_source_sha256);
                    transport_provenance.oersted_field_sha256 = Some(field_sha256);
                    module_oersted_field_xyz = Some(field.clone());
                    aggregate_oersted_source_kinds
                        .push("solved_current_h1_nodal_midpoint_reference".to_string());
                    add_flat_field(
                        oersted_field_xyz.get_or_insert_with(|| vec![0.0; field.len()]),
                        &field,
                    )?;
                }
            }
        }
        field_snapshots.extend(transport_field_snapshots(
            resolved,
            &result,
            field_snapshots.len() as u64 + 1,
        )?);
        let result_payload = serde_json::json!({
                "electric_potential_v": result.electric_potential_v,
                "charge_current_density_xyz_apm2": result.charge_current_density_xyz_apm2,
                "spin_potential_xyz_v": result.spin_potential_xyz_v,
                "spin_current_tensor_row_major_qia_apm2": result.spin_current_tensor_row_major_qia_apm2,
                "torque_xyz_per_s": result.torque_xyz_per_s,
                "charge_iterations": result.charge_iterations,
                "charge_relative_residual": result.charge_relative_residual,
                "net_boundary_current_a": result.net_boundary_current_a,
                "current_density_volume_average_apm2": result.current_density_volume_average_apm2,
                "spin_iterations": result.spin_iterations,
                "spin_relative_residual": result.spin_relative_residual,
                "boundary_spin_flux_a": result.boundary_spin_flux_a,
                "reaction_integral_a": result.reaction_integral_a,
                "angular_momentum_balance_apm2": result.angular_momentum_balance_apm2,
                "torque_volume_average_per_s": result.torque_volume_average_per_s,
                "torque_l2_per_s": result.torque_l2_per_s,
                "diagnostics": result.diagnostics,
                "constitutive_version": result.constitutive_version,
                "operator_version": result.operator_version,
                "physical_residual_version": result.physical_residual_version,
                "resolved_execution": result.resolved_execution,
                "resolved_interface": result.resolved_interface,
            });
        let descriptor_payload = serde_json::to_value(&resolved.fem_cpu_double)
            .map_err(|error| RunError { message: format!("serialize transport descriptor identity: {error}") })?;
        let transport_identity = artifact_identity::actual_transport_identity(
            &prepared.request, &resolved.module_id, &resolved.current_source_id,
            &descriptor_payload, &result_payload,
        )?;
        records.push(serde_json::json!({
            "transport_identity": transport_identity,
            "module_id": resolved.module_id,
            "current_source_id": resolved.current_source_id,
            "requested_execution": resolved.requested_execution,
            "resolved_execution": {
                "discretization": resolved.resolved_discretization,
                "device": resolved.resolved_device,
                "precision": resolved.resolved_precision,
            },
            "capabilities": resolved.capabilities,
            "inserted_default_boundaries": resolved.inserted_default_boundaries,
            "descriptor": resolved.fem_cpu_double,
            "stage_cache": stage_cache_key.as_ref().map(|key| serde_json::json!({
                "policy": STEADY_SOURCE_CACHE_POLICY,
                "key_digest": key.digest(),
                "rhs_reuse": "same immutable source view for every magnetic RHS",
                "rejected_step": "does_not_publish",
                "final_refresh": "required_if_key_changes",
                "hit_count": steady_source_stages.cache().hits(),
                "miss_count": steady_source_stages.cache().misses(),
                "invalidation_count": steady_source_stages.cache().invalidations(),
            })),
            "oersted": module_oersted_field_xyz.as_ref().map(|field| {
                let operator = rt0_view
                    .as_ref()
                    .and_then(|view| view.oersted_operator_version.as_deref());
                let direct_rt0 = operator == Some(fullmag_ir::ANTENNA_DIRECT_OERSTED_OPERATOR_VERSION);
                let vector_potential =
                    operator == Some(fullmag_ir::ANTENNA_VECTOR_POTENTIAL_OPERATOR_VERSION);
                serde_json::json!({
                    "source_kind": if vector_potential {
                        "fem_conservative_current_rt0_vector_potential.v1"
                    } else if direct_rt0 {
                        "fem_conservative_current_rt0_view.v1"
                    } else {
                        "solved_current_h1_nodal_midpoint_reference"
                    },
                    "realization": if vector_potential {
                        "fem_vector_potential_hcurl_h1"
                    } else if direct_rt0 {
                        "direct_tetra_quadrature"
                    } else {
                        "biot_savart_midpoint"
                    },
                    "location": "node",
                    "component_order": "xyz",
                    "field_xyz": field,
                    "field_sha256": sha256_f64_slice(field),
                    "source_current_sha256": transport_provenance.oersted_source_current_sha256.clone(),
                    "mesh_source_sha256": transport_provenance.oersted_mesh_source_sha256.clone(),
                    "operator_version": rt0_view.as_ref().and_then(|view| view.oersted_operator_version.clone()),
                    "source_view_identity_digest": rt0_view.as_ref().and_then(|view| view.oersted_source_view_identity_digest.clone()),
                    "source_target_pairs": rt0_view.as_ref().and_then(|view| view.oersted_source_target_pairs),
                    "refined_pairs": rt0_view.as_ref().and_then(|view| view.oersted_refined_pairs),
                    "unconverged_pair_count": rt0_view.as_ref().and_then(|view| view.oersted_unconverged_pair_count),
                    "maximum_pair_error_apm": rt0_view.as_ref().and_then(|view| view.oersted_maximum_pair_error_apm),
                    "diagnostics": rt0_view.as_ref().and_then(|view| view.oersted_diagnostics.clone()),
                })
            }),
            "conservative_current_rt0": rt0_view.as_ref().map(|view| {
                serde_json::json!({
                    "source_kind": "fem_conservative_current_rt0_view.v1",
                    "operator_version": view.operator_version,
                    "fe_space": view.fe_space,
                    "flux_unit": view.flux_unit,
                    "rt0_dof_values": view.rt0_dof_values,
                    "canonical_face_records": view.canonical_face_records.iter().map(|(ids, flux)| serde_json::json!({"face_vertex_ids": ids, "flux_a": flux})).collect::<Vec<_>>(),
                    "max_element_divergence_a": view.max_element_divergence_a,
                    "max_internal_face_jump_a": view.max_internal_face_jump_a,
                    "net_outer_flux_a": view.net_outer_flux_a,
                    "electrode_balance_relative": view.electrode_balance_relative,
                    "max_closure_interface_mismatch_a": view.max_closure_interface_mismatch_a,
                    "scaled_kkt_residual": view.scaled_kkt_residual,
                    "correction_norm_mw": view.correction_norm_mw,
                    "canonical_face_digest": view.canonical_face_digest,
                    "balance_certificate_digest": view.balance_certificate_digest,
                    "view_identity_digest": view.view_identity_digest,
                    "diagnostics": view.diagnostics,
                })
            }),
            "result": result_payload
        }));
        provenance.push(transport_provenance);
    }
    let aggregate_oersted = oersted_field_xyz.as_ref().map(|field| {
        let direct_rt0 = aggregate_oersted_source_kinds
            .iter()
            .all(|kind| kind == "fem_conservative_current_rt0_view.v1");
        let vector_potential = aggregate_oersted_source_kinds
            .iter()
            .all(|kind| kind == "fem_conservative_current_rt0_vector_potential.v1");
        let mixed_sources = aggregate_oersted_source_kinds
            .iter()
            .any(|kind| kind != aggregate_oersted_source_kinds.first().unwrap_or(kind));
        serde_json::json!({
            "source_kind": if mixed_sources {
                "mixed"
            } else if vector_potential {
                "fem_conservative_current_rt0_vector_potential.v1"
            } else if direct_rt0 {
                "fem_conservative_current_rt0_view.v1"
            } else {
                "solved_current_h1_nodal_midpoint_reference"
            },
            "realization": if mixed_sources {
                "mixed"
            } else if vector_potential {
                "fem_vector_potential_hcurl_h1"
            } else if direct_rt0 {
                "direct_tetra_quadrature"
            } else {
                "biot_savart_midpoint"
            },
            "location": "node",
            "component_order": "xyz",
            "field_xyz": field,
            "field_sha256": sha256_f64_slice(field),
            "source_kinds": aggregate_oersted_source_kinds,
        })
    });
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "schema": "fullmag.fem.steady_spin_transport.v2",
        "component_order": "row_major_Q_ia",
        "flow_axes": ["x", "y", "z"],
        "spin_axes": ["x", "y", "z"],
        "location": "node",
        "modules": records,
        "oersted": aggregate_oersted,
    }))
    .map_err(|error| RunError {
        message: format!("serialize FEM steady transport artifact: {error}"),
    })?;
    let artifacts = vec![AuxiliaryArtifact {
        relative_path: "transport/fem_steady_spin_transport.json".into(),
        bytes,
    }];
    Ok(Some(NativeFemSteadyTransportBundle {
        artifacts,
        field_snapshots,
        provenance,
        oersted_field_xyz,
    }))
}

fn sha256_f64_slice(values: &[f64]) -> String {
    let mut hasher = Sha256::new();
    for value in values {
        hasher.update(value.to_le_bytes());
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn sha256_vec3_slice(values: &[[f64; 3]]) -> String {
    let mut hasher = Sha256::new();
    for value in values {
        for component in value {
            hasher.update(component.to_le_bytes());
        }
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn sha256_mesh_source(mesh: &MeshIR, source_element_mask: &[bool]) -> Result<String, RunError> {
    let payload = serde_json::to_vec(&(
        &mesh.mesh_name,
        &mesh.nodes,
        &mesh.cells,
        &mesh.element_markers,
        &mesh.facets,
        &mesh.boundary_markers,
        source_element_mask,
    ))
    .map_err(|error| RunError {
        message: format!("serialize FEM Oersted mesh source identity: {error}"),
    })?;
    let digest = Sha256::digest(payload);
    let digest = match &mesh.quadratic_geometry {
        Some(geometry) => geometry.topology_digest(digest),
        None => digest,
    };
    Ok(format!("sha256:{digest:x}"))
}

fn add_flat_field(target: &mut [f64], source: &[f64]) -> Result<(), RunError> {
    if target.len() != source.len() {
        return Err(RunError {
            message: "FEM solved-current Oersted fields have inconsistent node counts".into(),
        });
    }
    for (left, right) in target.iter_mut().zip(source) {
        *left += *right;
    }
    Ok(())
}

/// Bounded FEM reference realization used by the current transport lane.
/// The charge solve publishes a nodal H1 current projection; this helper
/// averages that field over each active tet4 and evaluates a regularized
/// midpoint Biot--Savart quadrature at every mesh node.  It is intentionally
/// separate from the future conservative RT0/H(curl) OE-F1/OE-F2 lanes.
///
/// The inner target loop is parallelized with rayon when the problem is large
/// enough to amortize thread-pool overhead.
pub(crate) fn solved_current_midpoint_biot_savart_field(
    mesh: &MeshIR,
    source_element_mask: &[bool],
    nodal_current_density: &[[f64; 3]],
) -> Result<Vec<f64>, RunError> {
    solved_current_midpoint_biot_savart_field_masked(
        mesh,
        source_element_mask,
        nodal_current_density,
        None,
    )
}

/// Variant of `solved_current_midpoint_biot_savart_field` that skips
/// non-magnetic (airbox) nodes when `target_node_mask` is `Some(mask)`,
/// leaving unrequested nodes at `[0.0, 0.0, 0.0]`.
pub(crate) fn solved_current_midpoint_biot_savart_field_masked(
    mesh: &MeshIR,
    source_element_mask: &[bool],
    nodal_current_density: &[[f64; 3]],
    target_node_mask: Option<&[bool]>,
) -> Result<Vec<f64>, RunError> {
    if source_element_mask.len() != mesh.cell_count() {
        return Err(RunError {
            message: "FEM solved-current Oersted source mask does not match mesh elements".into(),
        });
    }
    if let Some(mask) = target_node_mask {
        if mask.len() != mesh.nodes.len() {
            return Err(RunError {
                message: "FEM solved-current Oersted target node mask does not match mesh nodes"
                    .into(),
            });
        }
    }
    if nodal_current_density.len() != mesh.nodes.len()
        || nodal_current_density
            .iter()
            .flatten()
            .any(|value| !value.is_finite())
    {
        return Err(RunError {
            message: "FEM solved-current Oersted nodal current is missing or non-finite".into(),
        });
    }

    // Pre-compute per-element source data: centroid, average current, volume,
    // and regularization radius. This avoids recomputing element geometry in
    // the inner target loop and enables rayon parallelization of the target loop.
    struct SourceElement {
        centroid: [f64; 3],
        current: [f64; 3],
        volume: f64,
        regularization_sq: f64,
    }
    let prefactor = 1.0 / (4.0 * PI);
    let mut sources = Vec::new();
    for (element_index, active) in source_element_mask.iter().copied().enumerate() {
        if !active {
            continue;
        }
        if mesh.cells.types.get(element_index) != Some(&FemCellTypeIR::Tet4) {
            return Err(RunError {
                message: format!(
                    "FEM solved-current midpoint Oersted requires tet4 source elements; element {element_index} is not tet4"
                ),
            });
        }
        let element = mesh
            .cells
            .item_nodes(element_index)
            .ok_or_else(|| RunError {
                message: format!(
                "FEM solved-current midpoint Oersted referenced missing element {element_index}"
            ),
            })?;
        if element.len() != 4 {
            return Err(RunError {
                message: format!(
                    "FEM solved-current midpoint Oersted element {element_index} has {} nodes, expected 4",
                    element.len()
                ),
            });
        }
        let mut current = [0.0; 3];
        let mut centroid = [0.0; 3];
        for node in element {
            let node_index = *node as usize;
            let position = mesh.nodes.get(node_index).ok_or_else(|| RunError {
                message: format!(
                    "FEM solved-current midpoint Oersted element {element_index} references missing node {node}"
                ),
            })?;
            let current_node = nodal_current_density[node_index];
            for axis in 0..3 {
                current[axis] += current_node[axis] * 0.25;
                centroid[axis] += position[axis] * 0.25;
            }
        }
        let p0 = mesh.nodes[element[0] as usize];
        let p1 = mesh.nodes[element[1] as usize];
        let p2 = mesh.nodes[element[2] as usize];
        let p3 = mesh.nodes[element[3] as usize];
        let d1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let d2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let d3 = [p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]];
        let cross = [
            d2[1] * d3[2] - d2[2] * d3[1],
            d2[2] * d3[0] - d2[0] * d3[2],
            d2[0] * d3[1] - d2[1] * d3[0],
        ];
        let volume = (d1[0] * cross[0] + d1[1] * cross[1] + d1[2] * cross[2]).abs() / 6.0;
        if !volume.is_finite() || volume <= 0.0 {
            continue;
        }
        let regularization_radius = ((3.0 * volume) / (4.0 * PI)).cbrt();
        sources.push(SourceElement {
            centroid,
            current,
            volume,
            regularization_sq: regularization_radius * regularization_radius,
        });
    }

    // Parallel target evaluation: each target node accumulates contributions
    // from all active source elements. When `target_node_mask` is provided,
    // non-magnetic airbox nodes are skipped in O(1) and written as [0.0; 3].
    use rayon::prelude::*;
    let nodes = &mesh.nodes;
    let eval_node = |node_index: usize, point: &[f64; 3]| -> [f64; 3] {
        if let Some(mask) = target_node_mask {
            if !mask[node_index] {
                return [0.0_f64; 3];
            }
        }
        let mut h = [0.0_f64; 3];
        for src in &sources {
            let displacement = [
                point[0] - src.centroid[0],
                point[1] - src.centroid[1],
                point[2] - src.centroid[2],
            ];
            let radius_sq: f64 = displacement.iter().map(|v| v * v).sum();
            let denominator = (radius_sq + src.regularization_sq).powf(1.5).max(1.0e-30);
            let coefficient = prefactor * src.volume / denominator;
            h[0] += coefficient
                * (src.current[1] * displacement[2] - src.current[2] * displacement[1]);
            h[1] += coefficient
                * (src.current[2] * displacement[0] - src.current[0] * displacement[2]);
            h[2] += coefficient
                * (src.current[0] * displacement[1] - src.current[1] * displacement[0]);
        }
        h
    };
    let field: Vec<[f64; 3]> = if nodes.len() > 64 && sources.len() > 4 {
        nodes
            .par_iter()
            .enumerate()
            .map(|(idx, point)| eval_node(idx, point))
            .collect()
    } else {
        nodes
            .iter()
            .enumerate()
            .map(|(idx, point)| eval_node(idx, point))
            .collect()
    };
    // Flatten [f64; 3] per node into interleaved xyz.
    let flat: Vec<f64> = field.into_iter().flat_map(|h| h).collect();
    Ok(flat)
}

struct FlatBuffers {
    mesh: super::PackedNativeMesh,
    magnetization: Vec<f64>,
    charge_attributes: Vec<u32>,
    charge_values: Vec<f64>,
    spin_attributes: Vec<u32>,
    spin_values: Vec<f64>,
}

fn preflight(request: &NativeFemSteadyTransportRequest) -> Result<(), RunError> {
    if request.execution != NativeFemSteadyTransportExecution::CpuDouble {
        return Err(RunError {
            message: "FEM steady spin transport GPU is unavailable; strict requests fail before provenance".to_string(),
        });
    }
    if request.interface != NativeFemSteadyTransportInterface::TransparentConformingH1 {
        return Err(RunError {
            message: "FEM mixing/SML transport requires the unavailable broken-H1 mortar realization and fails before provenance".to_string(),
        });
    }
    let expected_versions = match request.constitutive_model {
        NativeFemSteadyTransportConstitutiveModel::OneWay => {
            (CONSTITUTIVE_VERSION, OPERATOR_VERSION)
        }
        NativeFemSteadyTransportConstitutiveModel::ReciprocalM2 => {
            (M2_CONSTITUTIVE_VERSION, M2_OPERATOR_VERSION)
        }
    };
    if request.constitutive_version != expected_versions.0
        || request.operator_version != expected_versions.1
        || request.physical_residual_version != PHYSICAL_RESIDUAL_VERSION
    {
        return Err(RunError {
            message: "unsupported FEM steady transport constitutive/operator/residual version"
                .to_string(),
        });
    }
    if !request.mesh.periodic_boundary_pairs.is_empty()
        || !request.mesh.periodic_node_pairs.is_empty()
    {
        return Err(RunError {
            message: "PeriodicSpin is unsupported by the FEM conforming-H1 M1 runtime".to_string(),
        });
    }
    if request.mesh.element_markers.len() != request.mesh.cell_count() {
        return Err(RunError {
            message: format!(
                "FEM steady transport element marker count {} differs from element count {}",
                request.mesh.element_markers.len(),
                request.mesh.cell_count()
            ),
        });
    }
    if request.mesh.cell_count() != request.charge_conductivity_spm_per_element.len() {
        return Err(RunError {
            message: "FEM steady transport requires one charge conductivity per tetrahedron"
                .to_string(),
        });
    }
    if request.mesh.nodes.len() != request.magnetization.len() {
        return Err(RunError {
            message: "FEM steady transport magnetization length must equal mesh node count"
                .to_string(),
        });
    }
    if request.mesh.facet_count() != request.mesh.boundary_markers.len() {
        return Err(RunError {
            message: "FEM steady transport boundary face/marker counts differ".to_string(),
        });
    }
    if request.gauge == NativeFemSteadyTransportGauge::BoundaryReference
        && request.charge_dirichlet.is_empty()
    {
        return Err(RunError {
            message: "boundary-reference charge gauge requires at least one voltage electrode"
                .to_string(),
        });
    }
    if request.gauge == NativeFemSteadyTransportGauge::ZeroMeanPotential
        && !request.charge_dirichlet.is_empty()
    {
        return Err(RunError {
            message: "zero-mean charge gauge conflicts with voltage electrodes".to_string(),
        });
    }
    if request.constitutive_model == NativeFemSteadyTransportConstitutiveModel::ReciprocalM2
        && request.gauge != NativeFemSteadyTransportGauge::BoundaryReference
    {
        return Err(RunError {
            message: "reciprocal FEM M2 requires a Dirichlet charge reference".to_string(),
        });
    }
    if request.absolute_tolerance != 0.0 {
        return Err(RunError {
            message: "FEM steady transport currently requires absolute_tolerance=0".to_string(),
        });
    }
    match request.constitutive_model {
        NativeFemSteadyTransportConstitutiveModel::OneWay => {
            if request.sigma_parallel_spm.is_some()
                || request.sigma_perpendicular_spm.is_some()
                || request.sigma_ahe_spm.is_some()
            {
                return Err(RunError {
                    message: "one-way FEM transport must not carry reciprocal charge coefficients"
                        .to_string(),
                });
            }
        }
        NativeFemSteadyTransportConstitutiveModel::ReciprocalM2 => {
            let (Some(sigma_parallel), Some(sigma_perpendicular), Some(sigma_ahe)) = (
                request.sigma_parallel_spm,
                request.sigma_perpendicular_spm,
                request.sigma_ahe_spm,
            ) else {
                return Err(RunError {
                    message: "reciprocal FEM M2 requires sigma_parallel, sigma_perpendicular, and sigma_AHE"
                        .to_string(),
                });
            };
            if !sigma_parallel.is_finite()
                || sigma_parallel <= 0.0
                || !sigma_perpendicular.is_finite()
                || sigma_perpendicular <= 0.0
                || !sigma_ahe.is_finite()
            {
                return Err(RunError {
                    message: "reciprocal FEM M2 charge coefficients must be finite with positive symmetric conductivities"
                        .to_string(),
                });
            }
            let minimum = sigma_parallel.min(sigma_perpendicular);
            for sigma in &request.charge_conductivity_spm_per_element {
                if minimum * request.sigma_s_spm
                    - request.polarization_p * request.polarization_p * sigma * sigma
                    <= 0.0
                {
                    return Err(RunError {
                        message:
                            "reciprocal FEM M2 material violates the positive Schur complement"
                                .to_string(),
                    });
                }
            }
        }
    }
    Ok(())
}

fn flatten(request: &NativeFemSteadyTransportRequest) -> FlatBuffers {
    FlatBuffers {
        mesh: super::PackedNativeMesh::new(&request.mesh),
        magnetization: request.magnetization.iter().flatten().copied().collect(),
        charge_attributes: request
            .charge_dirichlet
            .iter()
            .map(|entry| entry.0)
            .collect(),
        charge_values: request
            .charge_dirichlet
            .iter()
            .map(|entry| entry.1)
            .collect(),
        spin_attributes: request.spin_dirichlet.iter().map(|entry| entry.0).collect(),
        spin_values: request
            .spin_dirichlet
            .iter()
            .flat_map(|entry| entry.1)
            .collect(),
    }
}

fn const_ptr<T>(values: &[T]) -> *const T {
    if values.is_empty() {
        ptr::null()
    } else {
        values.as_ptr()
    }
}

fn chars(chars: &[std::os::raw::c_char]) -> String {
    unsafe { CStr::from_ptr(chars.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

fn c_string(value: &str, label: &str) -> Result<CString, RunError> {
    CString::new(value).map_err(|_| RunError {
        message: format!("FEM RT0 {label} contains NUL"),
    })
}

fn triples(values: Vec<f64>) -> Vec<[f64; 3]> {
    values
        .chunks_exact(3)
        .map(|chunk| [chunk[0], chunk[1], chunk[2]])
        .collect()
}

fn tensors(values: Vec<f64>) -> Vec<[f64; 9]> {
    values
        .chunks_exact(9)
        .map(|chunk| {
            let mut tensor = [0.0; 9];
            tensor.copy_from_slice(chunk);
            tensor
        })
        .collect()
}

pub(crate) fn solve_native_fem_steady_transport(
    request: &NativeFemSteadyTransportRequest,
) -> Result<NativeFemSteadyTransportResult, RunError> {
    preflight(request)?;
    let flat = flatten(request);
    let constitutive =
        CString::new(request.constitutive_version.as_str()).map_err(|_| RunError {
            message: "FEM steady transport constitutive_version contains NUL".to_string(),
        })?;
    let operator = CString::new(request.operator_version.as_str()).map_err(|_| RunError {
        message: "FEM steady transport operator_version contains NUL".to_string(),
    })?;
    let residual =
        CString::new(request.physical_residual_version.as_str()).map_err(|_| RunError {
            message: "FEM steady transport physical_residual_version contains NUL".to_string(),
        })?;

    let node_count = request.mesh.nodes.len();
    let mut electric_potential = vec![0.0; node_count];
    let mut charge_current = vec![0.0; 3 * node_count];
    let mut spin_potential = vec![0.0; 3 * node_count];
    let mut spin_current = vec![0.0; 9 * node_count];
    let mut torque = vec![0.0; 3 * node_count];

    let base_request = ffi::fullmag_fem_steady_transport_request_v1 {
        abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION,
        reserved_flags: 0,
        struct_size: std::mem::size_of::<ffi::fullmag_fem_steady_transport_request_v1>() as u64,
        execution_lane: ffi::fullmag_fem_steady_transport_execution_lane::FULLMAG_FEM_STEADY_TRANSPORT_CPU_DOUBLE,
        interface_model: ffi::fullmag_fem_steady_transport_interface_model::FULLMAG_FEM_STEADY_TRANSPORT_TRANSPARENT_CONFORMING_H1,
        charge_gauge: match request.gauge {
            NativeFemSteadyTransportGauge::BoundaryReference => ffi::fullmag_fem_steady_transport_charge_gauge::FULLMAG_FEM_STEADY_TRANSPORT_BOUNDARY_REFERENCE,
            NativeFemSteadyTransportGauge::ZeroMeanPotential => ffi::fullmag_fem_steady_transport_charge_gauge::FULLMAG_FEM_STEADY_TRANSPORT_ZERO_MEAN_POTENTIAL,
        },
        constitutive_version: constitutive.as_ptr(),
        operator_version: operator.as_ptr(),
        physical_residual_version: residual.as_ptr(),
        mesh: flat.mesh.descriptor(&request.mesh),
        charge_conductivity_spm_per_element: const_ptr(&request.charge_conductivity_spm_per_element),
        charge_conductivity_spm_per_element_len: request.charge_conductivity_spm_per_element.len() as u64,
        magnetization_xyz: const_ptr(&flat.magnetization),
        magnetization_xyz_len: flat.magnetization.len() as u64,
        sigma_s_spm: request.sigma_s_spm,
        polarization_p: request.polarization_p,
        theta_sh: request.theta_sh,
        lambda_sf_m: request.lambda_sf_m,
        has_lambda_j: i32::from(request.lambda_j_m.is_some()),
        lambda_j_m: request.lambda_j_m.unwrap_or(0.0),
        has_lambda_phi: i32::from(request.lambda_phi_m.is_some()),
        lambda_phi_m: request.lambda_phi_m.unwrap_or(0.0),
        gamma_e_per_ts: request.gamma_e_per_ts,
        saturation_magnetization_apm: request.saturation_magnetization_apm,
        relative_tolerance: request.relative_tolerance,
        absolute_tolerance: request.absolute_tolerance,
        maximum_iterations: request.maximum_iterations,
        charge_dirichlet_boundary_attributes: const_ptr(&flat.charge_attributes),
        charge_dirichlet_values_v: const_ptr(&flat.charge_values),
        charge_dirichlet_count: flat.charge_attributes.len() as u64,
        spin_dirichlet_boundary_attributes: const_ptr(&flat.spin_attributes),
        spin_dirichlet_values_v: const_ptr(&flat.spin_values),
        spin_dirichlet_count: flat.spin_attributes.len() as u64,
    };
    let mut ffi_result = ffi::fullmag_fem_steady_transport_result_v1 {
        abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION,
        reserved_flags: 0,
        struct_size: std::mem::size_of::<ffi::fullmag_fem_steady_transport_result_v1>() as u64,
        electric_potential_v: electric_potential.as_mut_ptr(),
        electric_potential_v_len: electric_potential.len() as u64,
        charge_current_density_xyz_apm2: charge_current.as_mut_ptr(),
        charge_current_density_xyz_apm2_len: charge_current.len() as u64,
        spin_potential_xyz_v: spin_potential.as_mut_ptr(),
        spin_potential_xyz_v_len: spin_potential.len() as u64,
        spin_current_tensor_row_major_qia_apm2: spin_current.as_mut_ptr(),
        spin_current_tensor_row_major_qia_apm2_len: spin_current.len() as u64,
        torque_xyz_per_s: torque.as_mut_ptr(),
        torque_xyz_len: torque.len() as u64,
        charge_converged: 0,
        charge_iterations: 0,
        charge_relative_residual: f64::NAN,
        net_boundary_current_a: f64::NAN,
        current_density_volume_average_apm2: [f64::NAN; 3],
        spin_converged: 0,
        spin_iterations: 0,
        spin_relative_residual: f64::NAN,
        boundary_spin_flux_a: [f64::NAN; 3],
        reaction_integral_a: [f64::NAN; 3],
        angular_momentum_balance_apm2: [f64::NAN; 3],
        torque_volume_average_per_s: [f64::NAN; 3],
        torque_l2_per_s: f64::NAN,
        error_message: [0; 256],
        diagnostics_json: [0; 1024],
    };

    let status = match request.constitutive_model {
        NativeFemSteadyTransportConstitutiveModel::OneWay => unsafe {
            ffi::fullmag_fem_solve_steady_transport_v1(&base_request, &mut ffi_result)
        },
        NativeFemSteadyTransportConstitutiveModel::ReciprocalM2 => {
            let m2_request = ffi::fullmag_fem_steady_transport_m2_request_v1 {
                base: base_request,
                sigma_parallel_spm: request
                    .sigma_parallel_spm
                    .expect("M2 preflight validates sigma_parallel_spm"),
                sigma_perpendicular_spm: request
                    .sigma_perpendicular_spm
                    .expect("M2 preflight validates sigma_perpendicular_spm"),
                sigma_ahe_spm: request
                    .sigma_ahe_spm
                    .expect("M2 preflight validates sigma_ahe_spm"),
            };
            unsafe { ffi::fullmag_fem_solve_steady_transport_m2_v1(&m2_request, &mut ffi_result) }
        }
    };
    if status != ffi::FULLMAG_FEM_OK {
        return Err(RunError {
            message: chars(&ffi_result.error_message),
        });
    }
    if ffi_result.charge_converged == 0 || ffi_result.spin_converged == 0 {
        return Err(RunError {
            message: "native FEM steady transport returned success without converged solves"
                .to_string(),
        });
    }
    let diagnostics_text = chars(&ffi_result.diagnostics_json);
    let diagnostics = serde_json::from_str(&diagnostics_text).map_err(|error| RunError {
        message: format!("invalid native FEM steady transport diagnostics JSON: {error}"),
    })?;

    Ok(NativeFemSteadyTransportResult {
        electric_potential_v: electric_potential,
        charge_current_density_xyz_apm2: triples(charge_current),
        spin_potential_xyz_v: triples(spin_potential),
        spin_current_tensor_row_major_qia_apm2: tensors(spin_current),
        torque_xyz_per_s: triples(torque),
        charge_iterations: ffi_result.charge_iterations,
        charge_relative_residual: ffi_result.charge_relative_residual,
        net_boundary_current_a: ffi_result.net_boundary_current_a,
        current_density_volume_average_apm2: ffi_result.current_density_volume_average_apm2,
        spin_iterations: ffi_result.spin_iterations,
        spin_relative_residual: ffi_result.spin_relative_residual,
        boundary_spin_flux_a: ffi_result.boundary_spin_flux_a,
        reaction_integral_a: ffi_result.reaction_integral_a,
        angular_momentum_balance_apm2: ffi_result.angular_momentum_balance_apm2,
        torque_volume_average_per_s: ffi_result.torque_volume_average_per_s,
        torque_l2_per_s: ffi_result.torque_l2_per_s,
        diagnostics,
        constitutive_version: request.constitutive_version.clone(),
        operator_version: request.operator_version.clone(),
        physical_residual_version: request.physical_residual_version.clone(),
        resolved_execution: "fem_cpu_double".to_string(),
        resolved_interface: "transparent_conforming_h1".to_string(),
    })
}

/// Execute the append-only closure-aware FEM transport ABI.  This wrapper
/// owns every pointed-to buffer for the duration of the call and returns the
/// immutable RT0 view metadata.  When target points are supplied, the
/// append-only OE-F1 ABI evaluates direct Biot--Savart on that same view; it
/// never projects the legacy H1 current into RT0.
pub(crate) fn solve_native_fem_steady_transport_rt0(
    request: &NativeFemSteadyTransportRequest,
    view: &ResolvedFemConservativeCurrentViewIR,
    oersted_method: NativeFemSteadyTransportOerstedMethod,
    target_points: Option<&[[f64; 3]]>,
) -> Result<NativeFemSteadyTransportRt0Result, RunError> {
    if oersted_method == NativeFemSteadyTransportOerstedMethod::AnalyticRt0Surface {
        return Err(RunError { message: "RT0 surface is unavailable outside prepared closed-loop inspection".into() });
    }
    // Single-entry cache keyed by the complete canonical solve inputs so that
    // setup (`execute_native_fem_steady_transport_plans`) followed immediately
    // by `StageOerstedProvider`'s initial unit-envelope solve avoids duplicating
    // the exact same RT0 charge + Oersted evaluation.
    let cache_key = rt0_solve_cache_key(request, view, oersted_method, target_points);
    if let Some(cache_key) = cache_key {
        if let Some(cached) = rt0_setup_cache().lock().ok().and_then(|guard| {
            guard
                .as_ref()
                .filter(|(key, _)| *key == cache_key)
                .map(|(_, result)| result.clone())
        }) {
            return Ok(cached);
        }
    }
    let result = solve_rt0_common(Rt0NumericInput::legacy(request), Rt0InputView {
        stable_vertex_ids: &view.stable_vertex_ids, boundary_faces: &view.boundary_faces,
        identity: Some(&view.identity), pins: Some(&view.pins), closure: &view.closure,
        algebraic_relative_tolerance:view.algebraic_relative_tolerance,physical_relative_gate:view.physical_relative_gate,
        physical_absolute_gate_a:view.physical_absolute_gate_a,reference_mpi_gather_broadcast:view.reference_mpi_gather_broadcast,
    }, oersted_method,target_points,None,None,None,None,None,None)?;
    if let Some(cache_key) = cache_key {
        if let Ok(mut guard) = rt0_setup_cache().lock() {
            *guard = Some((cache_key, result.clone()));
        }
    }
    Ok(result)
}

fn rt0_setup_cache(
) -> &'static std::sync::Mutex<Option<([u8; 32], NativeFemSteadyTransportRt0Result)>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<Option<([u8; 32], NativeFemSteadyTransportRt0Result)>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

fn rt0_solve_cache_key(
    request: &NativeFemSteadyTransportRequest,
    view: &ResolvedFemConservativeCurrentViewIR,
    oersted_method: NativeFemSteadyTransportOerstedMethod,
    target_points: Option<&[[f64; 3]]>,
) -> Option<[u8; 32]> {
    let view_bytes = serde_json::to_vec(view).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(b"fem_rt0_setup_cache.v2");
    hasher.update(match oersted_method {
        NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature => &[1u8][..],
        NativeFemSteadyTransportOerstedMethod::FemVectorPotential => &[2u8][..],
        NativeFemSteadyTransportOerstedMethod::AnalyticRt0Surface => &[3u8][..],
    });
    hasher.update(match request.gauge {
        NativeFemSteadyTransportGauge::BoundaryReference => &[1u8][..],
        NativeFemSteadyTransportGauge::ZeroMeanPotential => &[2u8][..],
    });
    hasher.update(request.relative_tolerance.to_le_bytes());
    hasher.update(request.absolute_tolerance.to_le_bytes());
    hasher.update(request.maximum_iterations.to_le_bytes());
    hasher.update((request.mesh.nodes.len() as u64).to_le_bytes());
    for node in &request.mesh.nodes {
        for c in node {
            hasher.update(c.to_le_bytes());
        }
    }
    hasher.update((request.mesh.cells.nodes.len() as u64).to_le_bytes());
    for &idx in &request.mesh.cells.nodes {
        hasher.update(idx.to_le_bytes());
    }
    hasher.update((request.mesh.element_markers.len() as u64).to_le_bytes());
    for &marker in &request.mesh.element_markers {
        hasher.update(marker.to_le_bytes());
    }
    hasher.update((request.mesh.boundary_markers.len() as u64).to_le_bytes());
    for &marker in &request.mesh.boundary_markers {
        hasher.update(marker.to_le_bytes());
    }
    for &sigma in &request.charge_conductivity_spm_per_element {
        hasher.update(sigma.to_le_bytes());
    }
    for &(attr, val) in &request.charge_dirichlet {
        hasher.update(attr.to_le_bytes());
        hasher.update(val.to_le_bytes());
    }
    hasher.update((view_bytes.len() as u64).to_le_bytes());
    hasher.update(&view_bytes);
    match target_points {
        None => hasher.update([0u8]),
        Some(points) => {
            hasher.update([1u8]);
            hasher.update((points.len() as u64).to_le_bytes());
            for pt in points {
                for c in pt {
                    hasher.update(c.to_le_bytes());
                }
            }
        }
    }
    let digest = hasher.finalize();
    Some(match &request.mesh.quadratic_geometry {
        Some(geometry) => geometry.topology_digest(digest),
        None => digest,
    }.into())
}
#[derive(Debug, Clone, Default)]
pub(crate) struct NativeFemSurfaceRt0Profile {
    pub available: bool,
    pub accounting_issue: bool,
    pub operator_wall_time_ns: u64,
    pub native_call_wall_ns: Option<u64>,
    pub phase_wall_time_ns: [u64; 9],
}

pub(crate) fn solve_native_fem_prepared_closed_loop_classified(
    request:&NativeFemPreparedClosedLoopChargeRequest,input:&fullmag_ir::ResolvedAntennaClosedLoopCurrentInputIR,
    binding:&PreparedClosedLoopRuntimeBinding,target_points:Option<&[[f64;3]]>,
    native_failure:Option<&mut Option<crate::antenna_field_solution::closed_loop_execution::KnownNativeCallFailure>>,
    surface_profile:Option<&mut NativeFemSurfaceRt0Profile>,
    observer:Option<&crate::AntennaOperationProgressObserver<'_>>,
)->Result<NativeFemSteadyTransportRt0Result,RunError>{
    let (method, direct_budget, surface_policy) = match input.stage.oersted_realization {
        fullmag_ir::AntennaOerstedRealizationIR::DirectTetraQuadrature => {
            let budget = fullmag_ir::antenna_closed_loop_direct_budget(&input.stage.solver_policy)
                .ok_or_else(|| RunError { message: "unsupported prepared closed-loop direct solver policy".into() })?;
            let policy = input.direct_field_policy.as_ref().ok_or_else(|| RunError { message: "prepared direct field policy absent".into() })?;
            if policy.policy_version != budget.policy_version
                || policy.maximum_source_target_pairs != budget.maximum_source_target_pairs
                || policy.base_quadrature_order != fullmag_ir::ANTENNA_DIRECT_OERSTED_BASE_QUADRATURE_ORDER
                || policy.maximum_subdivision_depth != fullmag_ir::ANTENNA_DIRECT_OERSTED_MAX_SUBDIVISION_DEPTH
                || policy.absolute_tolerance_apm.to_bits() != fullmag_ir::ANTENNA_DIRECT_OERSTED_ABSOLUTE_TOLERANCE_APM.to_bits()
                || policy.relative_tolerance.to_bits() != fullmag_ir::ANTENNA_DIRECT_OERSTED_RELATIVE_TOLERANCE.to_bits()
                || policy.relative_scale_floor_apm.to_bits() != 0.0_f64.to_bits()
            {
                return Err(RunError { message: "prepared closed-loop direct policy differs from the selected budget".into() });
            }
            if let Some(points) = target_points {
                let pairs = preflight_direct_oersted_pair_budget_with_limit(
                    request.mesh.cell_count(), points.len(), budget.maximum_source_target_pairs, budget.policy_version,
                )?;
                if policy.source_target_pairs != pairs {
                    return Err(RunError { message: "prepared closed-loop source-target pair pin differs".into() });
                }
            }
            if input.surface_field_policy.is_some() || input.stage.surface_field_policy.is_some() {
                return Err(RunError { message: "direct method cannot carry surface policy".into() });
            }
            (NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature, Some(budget), None)
        }
        fullmag_ir::AntennaOerstedRealizationIR::AnalyticRt0Surface => {
            let policy = input.surface_field_policy.as_ref().ok_or_else(|| RunError { message: "prepared surface field policy absent".into() })?;
            if input.direct_field_policy.is_some() || input.stage.surface_field_policy.as_ref() != Some(policy)
                || !policy.validation_errors("surface_field_policy").is_empty() {
                return Err(RunError { message: "prepared surface field policy binding invalid".into() });
            }
            let points = target_points.filter(|points| !points.is_empty()).ok_or_else(|| RunError { message: "prepared surface requires nonempty ordered targets".into() })?;
            let source_count = u64::try_from(request.mesh.cell_count()).map_err(|_| RunError { message: "surface source count overflow".into() })?;
            let pairs = source_count.checked_mul(points.len() as u64).ok_or_else(|| RunError { message: "surface pair count overflow".into() })?;
            if source_count == 0 || source_count > policy.limits.per_target[0] || pairs > policy.limits.total[0] {
                return Err(RunError { message: "prepared surface exceeds explicit total or per-target pair limit".into() });
            }
            (NativeFemSteadyTransportOerstedMethod::AnalyticRt0Surface, None, Some(policy))
        }
        _ => return Err(RunError { message: "prepared closed-loop method is unsupported".into() }),
    };
    if surface_profile.is_some() && method != NativeFemSteadyTransportOerstedMethod::AnalyticRt0Surface {
        return Err(RunError { message: "operation profiling requires the analytic RT0 surface method".into() });
    }
    let prepared=prepared_closed_loop::PreparedRequestBuffer::new(input,binding,request)?;
    solve_rt0_common(Rt0NumericInput{mesh:&request.mesh,charge_conductivity_spm_per_element:&request.charge_conductivity_spm_per_element,gauge:request.gauge,relative_tolerance:request.relative_tolerance,absolute_tolerance:request.absolute_tolerance,maximum_iterations:request.maximum_iterations,legacy:None},Rt0InputView{stable_vertex_ids:&input.source.stable_vertex_ids,boundary_faces:&input.boundary_roles,
        identity:None,pins:None,closure:&input.source.closure,algebraic_relative_tolerance:input.algebraic_relative_tolerance,
        physical_relative_gate:input.physical_relative_gate,physical_absolute_gate_a:input.physical_absolute_gate_a,
        reference_mpi_gather_broadcast:false},method,target_points,Some(prepared),direct_budget,surface_policy,native_failure,surface_profile,observer)
}
unsafe extern "C" fn antenna_operation_progress_callback(
    user_data: *mut std::ffi::c_void,
    raw: *const ffi::fullmag_fem_antenna_operation_progress_v1,
) {
    // This trampoline only validates and copies POD. The caller's observer
    // owns a bounded latest-value channel, never store transactions or JSON.
    if user_data.is_null() || raw.is_null() { return; }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let observer = unsafe {
            &*(user_data as *const Option<&crate::AntennaOperationProgressObserver<'_>>)
        };
        let raw = unsafe { &*raw };
        if raw.abi_version != 1 || raw.reserved_flags != 0 || raw.reserved != 0
            || raw.struct_size != std::mem::size_of_val(raw) as u64 { return; }
        let phase = match raw.phase {
            0 => crate::AntennaOperationPhase::PreparingSource,
            1 => crate::AntennaOperationPhase::SolvingPotential,
            2 => crate::AntennaOperationPhase::ReconstructingCurrent,
            3 => crate::AntennaOperationPhase::EvaluatingField,
            4 => crate::AntennaOperationPhase::ValidatingResult,
            5 => crate::AntennaOperationPhase::PublishingResult,
            _ => return,
        };
        crate::antenna_operation_progress::notify(*observer, crate::AntennaOperationProgress {
            phase, completed_targets: raw.completed_targets, total_targets: raw.total_targets,
            source_cells: raw.source_cells, elapsed_seconds: raw.elapsed_seconds,
        });
    }));
}
struct Rt0NumericInput<'a>{mesh:&'a MeshIR,charge_conductivity_spm_per_element:&'a [f64],gauge:NativeFemSteadyTransportGauge,relative_tolerance:f64,absolute_tolerance:f64,maximum_iterations:u32,legacy:Option<&'a NativeFemSteadyTransportRequest>}
impl<'a> Rt0NumericInput<'a>{fn legacy(r:&'a NativeFemSteadyTransportRequest)->Self{Self{mesh:&r.mesh,charge_conductivity_spm_per_element:&r.charge_conductivity_spm_per_element,gauge:r.gauge,relative_tolerance:r.relative_tolerance,absolute_tolerance:r.absolute_tolerance,maximum_iterations:r.maximum_iterations,legacy:Some(r)}}}
struct Rt0InputView<'a> {
    stable_vertex_ids:&'a [u64], boundary_faces:&'a [fullmag_ir::ConservativeCurrentBoundaryFaceIR],
    identity:Option<&'a fullmag_ir::ConservativeCurrentIdentityIR>,pins:Option<&'a fullmag_ir::ConservativeCurrentPinsIR>,
    closure:&'a ConservativeCurrentClosureIR,algebraic_relative_tolerance:f64,physical_relative_gate:f64,
    physical_absolute_gate_a:f64,reference_mpi_gather_broadcast:bool,
}
fn solve_rt0_common(request:Rt0NumericInput<'_>,view:Rt0InputView<'_>,oersted_method:NativeFemSteadyTransportOerstedMethod,
    target_points:Option<&[[f64;3]]>, mut prepared:Option<prepared_closed_loop::PreparedRequestBuffer<'_>>,
    direct_budget:Option<fullmag_ir::AntennaClosedLoopDirectBudgetIR>,
    surface_policy:Option<&fullmag_ir::AntennaSurfaceFieldPolicyIR>,
    native_failure:Option<&mut Option<crate::antenna_field_solution::closed_loop_execution::KnownNativeCallFailure>>,
    mut surface_profile:Option<&mut NativeFemSurfaceRt0Profile>,
    observer:Option<&crate::AntennaOperationProgressObserver<'_>>) -> Result<NativeFemSteadyTransportRt0Result,RunError> {
    let surface = oersted_method == NativeFemSteadyTransportOerstedMethod::AnalyticRt0Surface;
    if surface && (prepared.is_none() || surface_policy.is_none() || target_points.is_none_or(|points| points.is_empty())) {
        return Err(RunError { message: "RT0 surface requires prepared closed-loop inspection, explicit policy and targets".into() });
    }
    let coincident = matches!(view.closure, ConservativeCurrentClosureIR::ClosedGeometry { operator_version, .. }
        if operator_version == "fem_closed_current_geometry.v2");
    if surface && !coincident { return Err(RunError { message: "RT0 surface requires coincident cut v2".into() }); }
    if coincident && (request.gauge != NativeFemSteadyTransportGauge::ZeroMeanPotential ||
            request.legacy.is_some_and(|r|!r.charge_dirichlet.is_empty() || !r.spin_dirichlet.is_empty()) ||
            request.relative_tolerance > 1.0e-12 || view.algebraic_relative_tolerance > 1.0e-12 ||
            view.physical_relative_gate > 1.0e-10 || view.physical_absolute_gate_a > 1.0e-18 ||
            (!surface && oersted_method != NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature)) {
        return Err(RunError { message: "coincident cut v2 requires zero-mean CPU-double charge, no terminal actuators, preregistered gates and prepared direct/surface RT0 Oersted".into() });
    }
    let (lead_cell_count, lead_nodes, lead_ids) = match view.closure {
        ConservativeCurrentClosureIR::ExternalLead {
            lead_mesh, lead_stable_vertex_ids, ..
        } => (lead_mesh.cell_count(), lead_mesh.nodes.as_slice(), lead_stable_vertex_ids.as_slice()),
        ConservativeCurrentClosureIR::ClosedGeometry { .. } => (0, &[][..], &[][..]),
    };
    let rt0_cell_count = request.mesh.cell_count().checked_add(lead_cell_count)
        .ok_or_else(|| RunError { message: "combined RT0 cell count overflows".into() })?;
    if matches!(
        oersted_method,
        NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature
    ) {
        if let Some(target_points) = target_points {
            if let Some(budget) = direct_budget {
                preflight_direct_oersted_pair_budget_with_limit(rt0_cell_count, target_points.len(),
                    budget.maximum_source_target_pairs, budget.policy_version)?;
            } else {
                preflight_direct_oersted_pair_budget(rt0_cell_count, target_points.len())?;
            }
        }
    }
    // The legacy H1 preflight rejects periodic topology because its old ABI
    // cannot represent a source cut.  The RT0 extension carries that closure
    // explicitly, so only remove the legacy rejection while retaining every
    // other validation gate.
    if let Some(legacy)=request.legacy {
        let mut preflight_request=legacy.clone();
        if matches!(view.closure,ConservativeCurrentClosureIR::ClosedGeometry{..}){preflight_request.mesh.periodic_boundary_pairs.clear();preflight_request.mesh.periodic_node_pairs.clear();}
        preflight(&preflight_request)?;
        if legacy.constitutive_model!=NativeFemSteadyTransportConstitutiveModel::OneWay{return Err(RunError{message:"public FEM RT0 accepts one-way transport only".into()});}
    }
    if request.mesh.nodes.len() != view.stable_vertex_ids.len() {
        return Err(RunError {
            message: "FEM RT0 stable vertex identity count differs from the resolved mesh".into(),
        });
    }
    let flat = request.legacy.map(flatten);
    let packed_mesh = super::PackedNativeMesh::new(&request.mesh);
    let constitutive = c_string(request.legacy.map_or(CONSTITUTIVE_VERSION,|r|r.constitutive_version.as_str()), "constitutive_version")?;
    let operator = c_string(request.legacy.map_or(OPERATOR_VERSION,|r|r.operator_version.as_str()), "operator_version")?;
    let residual = c_string(
        request.legacy.map_or(PHYSICAL_RESIDUAL_VERSION,|r|r.physical_residual_version.as_str()),
        "physical_residual_version",
    )?;
    let base = ffi::fullmag_fem_steady_transport_request_v1 {
        abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION,
        reserved_flags: 0,
        struct_size: std::mem::size_of::<ffi::fullmag_fem_steady_transport_request_v1>() as u64,
        execution_lane: ffi::fullmag_fem_steady_transport_execution_lane::FULLMAG_FEM_STEADY_TRANSPORT_CPU_DOUBLE,
        interface_model: ffi::fullmag_fem_steady_transport_interface_model::FULLMAG_FEM_STEADY_TRANSPORT_TRANSPARENT_CONFORMING_H1,
        charge_gauge: match request.gauge {
            NativeFemSteadyTransportGauge::BoundaryReference => ffi::fullmag_fem_steady_transport_charge_gauge::FULLMAG_FEM_STEADY_TRANSPORT_BOUNDARY_REFERENCE,
            NativeFemSteadyTransportGauge::ZeroMeanPotential => ffi::fullmag_fem_steady_transport_charge_gauge::FULLMAG_FEM_STEADY_TRANSPORT_ZERO_MEAN_POTENTIAL,
        },
        constitutive_version: constitutive.as_ptr(),
        operator_version: operator.as_ptr(),
        physical_residual_version: residual.as_ptr(),
        mesh: packed_mesh.descriptor(&request.mesh),
        charge_conductivity_spm_per_element: const_ptr(&request.charge_conductivity_spm_per_element),
        charge_conductivity_spm_per_element_len: request.charge_conductivity_spm_per_element.len() as u64,
        magnetization_xyz: flat.as_ref().map_or(ptr::null(),|f|const_ptr(&f.magnetization)),
        magnetization_xyz_len: flat.as_ref().map_or(0,|f|f.magnetization.len() as u64),
        sigma_s_spm: request.legacy.map_or(0.0,|r|r.sigma_s_spm),
        polarization_p: request.legacy.map_or(0.0,|r|r.polarization_p),
        theta_sh: request.legacy.map_or(0.0,|r|r.theta_sh),
        lambda_sf_m: request.legacy.map_or(0.0,|r|r.lambda_sf_m),
        has_lambda_j: i32::from(request.legacy.is_some_and(|r|r.lambda_j_m.is_some())),
        lambda_j_m: request.legacy.and_then(|r|r.lambda_j_m).unwrap_or(0.0),
        has_lambda_phi: i32::from(request.legacy.is_some_and(|r|r.lambda_phi_m.is_some())),
        lambda_phi_m: request.legacy.and_then(|r|r.lambda_phi_m).unwrap_or(0.0),
        gamma_e_per_ts: request.legacy.map_or(0.0,|r|r.gamma_e_per_ts),
        saturation_magnetization_apm: request.legacy.map_or(0.0,|r|r.saturation_magnetization_apm),
        relative_tolerance: request.relative_tolerance,
        absolute_tolerance: request.absolute_tolerance,
        maximum_iterations: request.maximum_iterations,
        charge_dirichlet_boundary_attributes: flat.as_ref().map_or(ptr::null(),|f|const_ptr(&f.charge_attributes)),
        charge_dirichlet_values_v: flat.as_ref().map_or(ptr::null(),|f|const_ptr(&f.charge_values)),
        charge_dirichlet_count: flat.as_ref().map_or(0,|f|f.charge_attributes.len() as u64),
        spin_dirichlet_boundary_attributes: flat.as_ref().map_or(ptr::null(),|f|const_ptr(&f.spin_attributes)),
        spin_dirichlet_values_v: flat.as_ref().map_or(ptr::null(),|f|const_ptr(&f.spin_values)),
        spin_dirichlet_count: flat.as_ref().map_or(0,|f|f.spin_attributes.len() as u64),
    };

    let identity_text = view.identity.map(|i| vec![i.source_module_id.as_str(), i.source_state_revision.as_str(), i.source_field_digest.as_str(), i.conductivity_digest.as_str(), i.mesh_revision.as_str(), i.topology_revision.as_str(), i.geometry_digest.as_str(), i.envelope_revision.as_str(), i.envelope_digest.as_str()]).unwrap_or_default();
    let identity_strings = identity_text.iter().map(|v| c_string(v,"accepted identity")).collect::<Result<Vec<_>,_>>()?;
    let identity_ptr = |i: usize| identity_strings.get(i).map_or(ptr::null(),|s| s.as_ptr());
    let identity = ffi::fullmag_fem_steady_transport_rt0_identity_v1 {
        source_module_id: identity_ptr(0), source_state_revision: identity_ptr(1), source_field_digest: identity_ptr(2), conductivity_digest: identity_ptr(3), mesh_revision: identity_ptr(4), topology_revision: identity_ptr(5), geometry_digest: identity_ptr(6), envelope_revision: identity_ptr(7), envelope_digest: identity_ptr(8),
        evaluated_envelope_multiplier: view.identity.map_or(0.0,|i|i.evaluated_envelope_multiplier), evaluation_time_s: view.identity.map_or(0.0,|i|i.evaluation_time_s), stage_identity: view.identity.map_or(0,|i|i.stage_identity),
    };
    let pins_text = view.pins.map(|p|vec![p.required_source_state_revision.as_str(),p.required_source_field_digest.as_str(),p.required_mesh_revision.as_str(),p.required_topology_revision.as_str()]).unwrap_or_default();
    let pins_strings = pins_text.iter().map(|v|c_string(v,"accepted pins")).collect::<Result<Vec<_>,_>>()?;
    let pin_ptr = |i: usize| pins_strings.get(i).map_or(ptr::null(),|s|s.as_ptr());
    let pins = ffi::fullmag_fem_steady_transport_rt0_identity_v1 {
        source_state_revision:pin_ptr(0),source_field_digest:pin_ptr(1),mesh_revision:pin_ptr(2),topology_revision:pin_ptr(3),..identity
    };
    let stable_version = c_string("stable_mesh_vertex_u64.v1", "stable identity version")?;
    let stable_vertex_identities =
        ffi::fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1 {
            version: stable_version.as_ptr(),
            local_to_stable_vertex_ids: const_ptr(&view.stable_vertex_ids),
            local_to_stable_vertex_ids_len: view.stable_vertex_ids.len() as u64,
        };

    let boundary_circuits = view
        .boundary_faces
        .iter()
        .map(|face| {
            face.circuit_id
                .as_deref()
                .map(|id| c_string(id, "boundary circuit_id"))
                .transpose()
        })
        .collect::<Result<Vec<Option<CString>>, _>>()?;
    let boundary_faces = view
        .boundary_faces
        .iter()
        .zip(boundary_circuits.iter())
        .map(
            |(face, circuit)| ffi::fullmag_fem_steady_transport_rt0_boundary_face_v1 {
                face_vertex_ids: face.face_vertex_ids,
                role: match face.role {
                    ConservativeCurrentBoundaryRoleIR::InsulatingOuter => {
                        ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_BOUNDARY_INSULATING_OUTER
                    }
                    ConservativeCurrentBoundaryRoleIR::SourceCut => {
                        ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_BOUNDARY_SOURCE_CUT
                    }
                    ConservativeCurrentBoundaryRoleIR::ClosureInterface => {
                        ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_BOUNDARY_CLOSURE_INTERFACE
                    }
                },
                circuit_id: circuit.as_ref().map_or_else(
                    || {
                        if prepared.is_some()
                            && matches!(face.role, ConservativeCurrentBoundaryRoleIR::InsulatingOuter)
                        {
                            // Prepared v2 hashes an absent insulating circuit as empty text.
                            b"\0".as_ptr().cast()
                        } else {
                            ptr::null()
                        }
                    },
                    |value| value.as_ptr(),
                ),
            },
        )
        .collect::<Vec<_>>();

    let mut closed_source_cuts = Vec::new();
    let mut closed_source_cut_pairs = Vec::new();
    let mut closure_strings = Vec::new();

    let (closure_kind, closed_descriptor, external_descriptor, _external_lead_storage) = match view.closure {
        ConservativeCurrentClosureIR::ClosedGeometry {
            operator_version,
            revision,
            digest,
            source_cuts,
        } => {
            closure_strings.reserve(3 + source_cuts.len());
            closure_strings.push(c_string(operator_version, "closure operator_version")?);
            closure_strings.push(c_string(revision, "closure revision")?);
            closure_strings.push(c_string(digest, "closure digest")?);
            for cut in source_cuts {
                let cut_id = c_string(&cut.id, "source cut id")?;
                let pairs = cut
                    .face_pairs
                    .iter()
                    .map(
                        |pair| ffi::fullmag_fem_steady_transport_rt0_source_cut_face_pair_v1 {
                            minus_face_vertex_ids: pair.minus_face_vertex_ids,
                            plus_face_vertex_ids: pair.plus_face_vertex_ids,
                        },
                    )
                    .collect::<Vec<_>>();
                closed_source_cut_pairs.push(pairs);
                let pair_buffer = closed_source_cut_pairs.last().expect("just pushed");
                closed_source_cuts.push(ffi::fullmag_fem_steady_transport_rt0_source_cut_v1 {
                    id: cut_id.as_ptr(),
                    translation_m: cut.translation_m,
                    potential_drop_v: cut.potential_drop_v,
                    face_pairs: const_ptr(pair_buffer),
                    face_pair_count: pair_buffer.len() as u64,
                });
                closure_strings.push(cut_id);
            }
            let source_cut_closure =
                ffi::fullmag_fem_steady_transport_rt0_closed_geometry_closure_v1 {
                    operator_version: closure_strings[0].as_ptr(),
                    revision: closure_strings[1].as_ptr(),
                    digest: closure_strings[2].as_ptr(),
                    source_cuts: const_ptr(&closed_source_cuts),
                    source_cut_count: closed_source_cuts.len() as u64,
                };
            (
                ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_CLOSURE_CLOSED_GEOMETRY,
                Some(source_cut_closure),
                None,
                None,
            )
        }
        ConservativeCurrentClosureIR::ExternalLead {
            operator_version,
            revision,
            digest,
            drive_id,
            outer_electrode_potential_drop_v,
            lead_mesh,
            lead_conductivity_spm_per_element,
            lead_stable_vertex_ids,
            interface_pairs,
            minus_outer_electrode_face_vertex_ids,
            plus_outer_electrode_face_vertex_ids,
            lead_conductivity_digest,
        } => {
            closure_strings.reserve(5);
            closure_strings.push(c_string(operator_version, "closure operator_version")?);
            closure_strings.push(c_string(revision, "closure revision")?);
            closure_strings.push(c_string(digest, "closure digest")?);
            closure_strings.push(c_string(drive_id, "drive_id")?);
            closure_strings.push(c_string(
                lead_conductivity_digest,
                "lead conductivity digest",
            )?);
            let lead_packed = super::PackedNativeMesh::new(lead_mesh);
            let lead_conductivity = lead_conductivity_spm_per_element.clone();
            let lead_version = c_string("stable_mesh_vertex_u64.v1", "lead identity version")?;
            let lead_interface_pairs: Vec<ffi::fullmag_fem_steady_transport_rt0_interface_pair_v1> = interface_pairs
                .iter()
                .map(
                    |(device, lead)| ffi::fullmag_fem_steady_transport_rt0_interface_pair_v1 {
                        transport_face_vertex_ids: *device,
                        lead_face_vertex_ids: *lead,
                    },
                )
                .collect();
            let lead_minus_electrodes: Vec<u64> = minus_outer_electrode_face_vertex_ids
                .iter()
                .flatten()
                .copied()
                .collect();
            let lead_plus_electrodes: Vec<u64> = plus_outer_electrode_face_vertex_ids
                .iter()
                .flatten()
                .copied()
                .collect();
            let lead_mesh_desc = lead_packed.descriptor(lead_mesh);
            let lead_identity = ffi::fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1 {
                version: lead_version.as_ptr(),
                local_to_stable_vertex_ids: const_ptr(lead_stable_vertex_ids),
                local_to_stable_vertex_ids_len: lead_stable_vertex_ids.len() as u64,
            };
            let lead = ffi::fullmag_fem_steady_transport_rt0_external_lead_closure_v1 {
                operator_version: closure_strings[0].as_ptr(),
                revision: closure_strings[1].as_ptr(),
                digest: closure_strings[2].as_ptr(),
                drive_id: closure_strings[3].as_ptr(),
                outer_electrode_potential_drop_v: *outer_electrode_potential_drop_v,
                lead_mesh: lead_mesh_desc,
                lead_conductivity_spm_per_element: const_ptr(&lead_conductivity),
                lead_conductivity_spm_per_element_len: lead_conductivity.len() as u64,
                lead_stable_vertex_identities: lead_identity,
                interface_pairs: const_ptr(&lead_interface_pairs),
                interface_pair_count: lead_interface_pairs.len() as u64,
                minus_outer_electrode_face_vertex_ids: const_ptr(&lead_minus_electrodes),
                minus_outer_electrode_face_count: (lead_minus_electrodes.len() / 3) as u64,
                plus_outer_electrode_face_vertex_ids: const_ptr(&lead_plus_electrodes),
                plus_outer_electrode_face_count: (lead_plus_electrodes.len() / 3) as u64,
                lead_conductivity_digest: closure_strings[4].as_ptr(),
            };
            (
                ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_CLOSURE_EXTERNAL_LEAD,
                None,
                Some(lead),
                Some((
                    lead_packed,
                    lead_conductivity,
                    lead_version,
                    lead_interface_pairs,
                    lead_minus_electrodes,
                    lead_plus_electrodes,
                )),
            )
        }
    };

    let request_ffi = ffi::fullmag_fem_steady_transport_rt0_request_v1 {
        abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_ABI_VERSION,
        reserved_flags: 0,
        struct_size: std::mem::size_of::<ffi::fullmag_fem_steady_transport_rt0_request_v1>() as u64,
        base,
        closure_kind,
        reserved_closure: 0,
        identity,
        pins,
        stable_vertex_identities,
        boundary_faces: const_ptr(&boundary_faces),
        boundary_face_count: boundary_faces.len() as u64,
        closed_geometry: closed_descriptor
            .as_ref()
            .map_or(ptr::null(), |value| value),
        external_lead: external_descriptor
            .as_ref()
            .map_or(ptr::null(), |value| value),
        algebraic_relative_tolerance: view.algebraic_relative_tolerance,
        physical_relative_gate: view.physical_relative_gate,
        physical_absolute_gate_a: view.physical_absolute_gate_a,
        reference_mpi_gather_broadcast: i32::from(view.reference_mpi_gather_broadcast),
    };
    // RT0 is built on the combined device + volumetric-lead mesh for an
    // external closure.  Sizing from the device mesh alone truncates both the
    // DOF vector and canonical face records before the native adapter can
    // publish a valid result.  Four faces per tet is a conservative upper
    // bound; shared faces only reduce the actual RT0 dimension.
    let capacity = rt0_cell_count.checked_mul(4).ok_or_else(|| RunError {
        message: "combined RT0 face capacity overflows".into(),
    })?.max(1);
    let charge_node_count = request.mesh.nodes.len().checked_add(lead_nodes.len())
        .ok_or_else(|| RunError { message: "combined charge node count overflows".into() })?;
    let charge_xyz_count = charge_node_count.checked_mul(3).ok_or_else(|| RunError {
        message: "combined charge coordinate capacity overflows".into(),
    })?;
    let expected_charge_ids = view.stable_vertex_ids.iter().chain(lead_ids).copied().collect::<Vec<_>>();
    let expected_charge_positions = request.mesh.nodes.iter().chain(lead_nodes).copied().collect::<Vec<_>>();
    let mut charge_potential_v = vec![f64::NAN; charge_node_count];
    let mut charge_stable_ids = vec![0; charge_node_count];
    let mut charge_vertex_xyz = vec![f64::NAN; charge_xyz_count];
    let mut charge_snapshot_ffi = ffi::fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 {
        abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_CHARGE_SNAPSHOT_ABI_VERSION,
        reserved_flags: 0,
        struct_size: std::mem::size_of::<ffi::fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1>() as u64,
        electric_potential_v: charge_potential_v.as_mut_ptr(),
        electric_potential_v_capacity: charge_node_count as u64,
        electric_potential_v_len: 0,
        stable_vertex_ids: charge_stable_ids.as_mut_ptr(),
        stable_vertex_ids_capacity: charge_node_count as u64,
        stable_vertex_ids_len: 0,
        vertex_xyz_m: charge_vertex_xyz.as_mut_ptr(),
        vertex_xyz_m_capacity: charge_xyz_count as u64,
        vertex_xyz_m_len: 0,
        stable_vertex_id_version: [0; 96],
        source_view_identity_digest: [0; 65],
        error_message: [0; 256],
    };
    let mut rt0_dof_values = vec![0.0; capacity];
    let mut canonical_face_records = vec![
            ffi::fullmag_fem_steady_transport_rt0_face_flux_record_v1 {
                face_vertex_ids: [0; 3],
                flux_a: f64::NAN,
            };
            capacity
        ];
    let mut result_ffi = ffi::fullmag_fem_steady_transport_rt0_result_v1 {
        abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_ABI_VERSION,
        reserved_flags: 0,
        struct_size: std::mem::size_of::<ffi::fullmag_fem_steady_transport_rt0_result_v1>() as u64,
        rt0_dof_values: rt0_dof_values.as_mut_ptr(),
        rt0_dof_values_capacity: rt0_dof_values.len() as u64,
        rt0_dof_values_len: 0,
        canonical_face_records: canonical_face_records.as_mut_ptr(),
        canonical_face_records_capacity: canonical_face_records.len() as u64,
        canonical_face_records_len: 0,
        converged: 0,
        max_element_divergence_a: f64::NAN,
        max_internal_face_jump_a: f64::NAN,
        net_outer_flux_a: f64::NAN,
        electrode_balance_relative: f64::NAN,
        max_closure_interface_mismatch_a: f64::NAN,
        scaled_kkt_residual: f64::NAN,
        correction_norm_mw: f64::NAN,
        operator_version: [0; 96],
        fe_space: [0; 32],
        flux_unit: [0; 16],
        canonical_face_digest: [0; 65],
        balance_certificate_digest: [0; 65],
        view_identity_digest: [0; 65],
        error_message: [0; 256],
        diagnostics_json: [0; 1024],
    };
    let mut source_snapshot_buffer = if coincident { Some(SourceSnapshotBuffer::new(rt0_cell_count, request.mesh.nodes.len())?) } else { None };
    let mut direct_oersted_result_ffi = None;
    let mut vector_potential_result_ffi = None;
    let mut surface_result_ffi = None;
    let native_observer = observer.map(|_| ffi::fullmag_fem_antenna_operation_observer_v1 {
        abi_version: 1, reserved_flags: 0,
        struct_size: std::mem::size_of::<ffi::fullmag_fem_antenna_operation_observer_v1>() as u64,
        callback: Some(antenna_operation_progress_callback),
        user_data: (&observer as *const Option<&crate::AntennaOperationProgressObserver<'_>>).cast_mut().cast(),
    });
    let status = match oersted_method {
        NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature => {
            if let Some(target_points) = target_points {
                let target_points_xyz = target_points.iter().flatten().copied().collect::<Vec<_>>();
                if target_points_xyz.iter().any(|value| !value.is_finite()) {
                    return Err(RunError {
                        message: "FEM OE-F1 target points contain a non-finite value".into(),
                    });
                }
                let mut h_xyz_apm = vec![f64::NAN; target_points_xyz.len()];
                let mut snapshot_buffer = SnapshotBuffer::new(target_points.len())?;
                let oersted_request = ffi::fullmag_fem_steady_transport_rt0_oersted_request_v1 {
                    abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_ABI_VERSION,
                    reserved_flags: 0,
                    struct_size: std::mem::size_of::<
                        ffi::fullmag_fem_steady_transport_rt0_oersted_request_v1,
                    >() as u64,
                    rt0: request_ffi,
                    target_points_xyz: const_ptr(&target_points_xyz),
                    target_points_xyz_len: target_points_xyz.len() as u64,
                    base_quadrature_order: fullmag_ir::ANTENNA_DIRECT_OERSTED_BASE_QUADRATURE_ORDER,
                    maximum_subdivision_depth: fullmag_ir::ANTENNA_DIRECT_OERSTED_MAX_SUBDIVISION_DEPTH,
                    absolute_tolerance_apm: fullmag_ir::ANTENNA_DIRECT_OERSTED_ABSOLUTE_TOLERANCE_APM,
                    relative_tolerance: fullmag_ir::ANTENNA_DIRECT_OERSTED_RELATIVE_TOLERANCE,
                    maximum_source_target_pairs: direct_budget.map_or(DIRECT_OERSTED_MAX_SOURCE_TARGET_PAIRS, |budget| budget.maximum_source_target_pairs),
                };
                let mut outer_result = ffi::fullmag_fem_steady_transport_rt0_oersted_result_v1 {
                    abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_ABI_VERSION,
                    reserved_flags: 0,
                    struct_size: std::mem::size_of::<
                        ffi::fullmag_fem_steady_transport_rt0_oersted_result_v1,
                    >() as u64,
                    rt0: result_ffi,
                    h_xyz_apm: h_xyz_apm.as_mut_ptr(),
                    h_xyz_apm_capacity: h_xyz_apm.len() as u64,
                    h_xyz_apm_len: 0,
                    source_target_pairs: 0,
                    refined_pairs: 0,
                    unconverged_pair_count: 0,
                    maximum_pair_error_apm: f64::NAN,
                    operator_version: [0; 96],
                    source_view_identity_digest: [0; 65],
                    error_message: [0; 256],
                    diagnostics_json: [0; 1024],
                };
                let status = unsafe {
                    if let Some(prepared) = prepared.as_mut() {
                        let source=source_snapshot_buffer.as_ref().ok_or_else(||RunError{message:"prepared source buffer absent".into()})?;
                        prepared.attach(source);
                        let rt0=prepared.descriptor(&oersted_request.rt0);
                        let request=ffi::fullmag_fem_prepared_closed_loop_oersted_request_v2{abi_version:2,reserved_flags:0,struct_size:std::mem::size_of::<ffi::fullmag_fem_prepared_closed_loop_oersted_request_v2>() as u64,rt0,
                            target_points_xyz:oersted_request.target_points_xyz,target_points_xyz_len:oersted_request.target_points_xyz_len,
                            base_quadrature_order:oersted_request.base_quadrature_order,maximum_subdivision_depth:oersted_request.maximum_subdivision_depth,
                            absolute_tolerance_apm:oersted_request.absolute_tolerance_apm,relative_tolerance:oersted_request.relative_tolerance,maximum_source_target_pairs:oersted_request.maximum_source_target_pairs};
                        ffi::fullmag_fem_solve_prepared_closed_loop_rt0_oersted_observed_v1(&request,&mut outer_result,&mut charge_snapshot_ffi,&mut snapshot_buffer.header,&mut prepared.outer, native_observer.as_ref().map_or(std::ptr::null(), |value| value))
                    } else if let Some(source) = source_snapshot_buffer.as_mut() {
                        ffi::fullmag_fem_solve_steady_transport_rt0_oersted_with_source_snapshot_v2(
                            &oersted_request, &mut outer_result, &mut charge_snapshot_ffi,
                            &mut snapshot_buffer.header, &mut source.header,
                        )
                    } else {
                        ffi::fullmag_fem_solve_steady_transport_rt0_oersted_with_snapshots_v1(
                            &oersted_request, &mut outer_result, &mut charge_snapshot_ffi,
                            &mut snapshot_buffer.header,
                        )
                    }
                };
                result_ffi = outer_result.rt0;
                direct_oersted_result_ffi = Some((outer_result, h_xyz_apm, snapshot_buffer));
                status
            } else {
                unsafe {
                    if let Some(prepared)=prepared.as_mut(){
                        let source=source_snapshot_buffer.as_ref().ok_or_else(||RunError{message:"prepared source buffer absent".into()})?;
                        prepared.attach(source);let descriptor=prepared.descriptor(&request_ffi);
                        ffi::fullmag_fem_solve_prepared_closed_loop_rt0_v2(&descriptor,&mut result_ffi,&mut charge_snapshot_ffi,&mut prepared.outer)
                    } else if let Some(source) = source_snapshot_buffer.as_mut() {
                        ffi::fullmag_fem_solve_steady_transport_rt0_with_source_snapshot_v2(
                            &request_ffi, &mut result_ffi, &mut charge_snapshot_ffi, &mut source.header,
                        )
                    } else {
                        ffi::fullmag_fem_solve_steady_transport_rt0_with_charge_snapshot_v1(
                            &request_ffi, &mut result_ffi, &mut charge_snapshot_ffi,
                        )
                    }
                }
            }
        }
        NativeFemSteadyTransportOerstedMethod::AnalyticRt0Surface => {
            if !coincident { return Err(RunError { message: "RT0 surface requires coincident cut v2".into() }); }
            let points = target_points.ok_or_else(|| RunError { message: "surface targets absent".into() })?;
            let flat_points = points.iter().flatten().copied().collect::<Vec<_>>();
            if flat_points.iter().any(|v| !v.is_finite()) { return Err(RunError { message: "surface targets contain nonfinite coordinates".into() }); }
            let policy = surface_policy.ok_or_else(|| RunError { message: "surface policy absent".into() })?;
            let mut buffer = SurfaceSnapshotBuffer::new(policy, points.len(), result_ffi)?;
            let prepared = prepared.as_mut().ok_or_else(|| RunError { message: "surface prepared source absent".into() })?;
            let source = source_snapshot_buffer.as_ref().ok_or_else(|| RunError { message: "surface source buffer absent".into() })?;
            prepared.attach(source);
            let surface_request = ffi::fullmag_fem_prepared_closed_loop_rt0_surface_request_v1 {
                abi_version:1, reserved_flags:0,
                struct_size:std::mem::size_of::<ffi::fullmag_fem_prepared_closed_loop_rt0_surface_request_v1>() as u64,
                rt0:prepared.descriptor(&request_ffi), target_points_xyz:flat_points.as_ptr(),
                target_points_xyz_len:flat_points.len() as u64, options:buffer.options(),
            };
            let status = if let Some(profile) = surface_profile.as_deref_mut() {
                let mut native_profile = ffi::fullmag_fem_surface_rt0_profile_result_v1 {
                    abi_version: ffi::FULLMAG_FEM_SURFACE_RT0_PROFILE_ABI_VERSION,
                    reserved_flags: 0,
                    struct_size: std::mem::size_of::<ffi::fullmag_fem_surface_rt0_profile_result_v1>() as u64,
                    ..Default::default()
                };
                // The profile is a separate, disjoint fixed buffer. The native
                // call fills it on controlled refusal as well as success.
                let started = std::time::Instant::now();
                let status = unsafe {
                    if let Some(observer) = native_observer.as_ref() {
                        ffi::fullmag_fem_solve_prepared_closed_loop_rt0_surface_observed_v1(
                            &surface_request, &mut buffer.header, &mut charge_snapshot_ffi, &mut prepared.outer,
                            &mut native_profile, observer)
                    } else {
                        ffi::fullmag_fem_solve_prepared_closed_loop_rt0_surface_profiled_v1(
                            &surface_request, &mut buffer.header, &mut charge_snapshot_ffi, &mut prepared.outer,
                            &mut native_profile)
                    }
                };
                profile.native_call_wall_ns = Some(started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64);
                if native_profile.abi_version != ffi::FULLMAG_FEM_SURFACE_RT0_PROFILE_ABI_VERSION
                    || native_profile.reserved_flags != 0
                    || native_profile.struct_size != std::mem::size_of::<ffi::fullmag_fem_surface_rt0_profile_result_v1>() as u64
                    || native_profile.available > 1 || native_profile.accounting_issue > 1 {
                    return Err(RunError { message: "native surface profile ABI mismatch".into() });
                }
                profile.available = native_profile.available == 1;
                profile.accounting_issue = native_profile.accounting_issue == 1;
                profile.operator_wall_time_ns = native_profile.operator_wall_time_ns;
                profile.phase_wall_time_ns = native_profile.phase_wall_time_ns;
                status
            } else if let Some(observer) = native_observer.as_ref() {
                unsafe { ffi::fullmag_fem_solve_prepared_closed_loop_rt0_surface_observed_v1(
                    &surface_request, &mut buffer.header, &mut charge_snapshot_ffi, &mut prepared.outer,
                    std::ptr::null_mut(), observer) }
            } else {
                unsafe { ffi::fullmag_fem_solve_prepared_closed_loop_rt0_surface_v1(
                    &surface_request, &mut buffer.header, &mut charge_snapshot_ffi, &mut prepared.outer) }
            };
            result_ffi = buffer.header.rt0;
            surface_result_ffi = Some(buffer);
            status
        }
        NativeFemSteadyTransportOerstedMethod::FemVectorPotential => {
            if target_points.is_some() {
                let nd_capacity = rt0_cell_count.checked_mul(6).ok_or_else(|| RunError {
                    message: "combined OE-F2 edge capacity overflows".into(),
                })?.max(1);
                let h1_capacity = charge_node_count.max(1);
                let rt_capacity = capacity;
                let mut a_dofs_t_m = vec![0.0; nd_capacity];
                let mut gauge_dofs_apm = vec![0.0; h1_capacity];
                let mut compatible_b_dofs_t = vec![0.0; rt_capacity];
                let mut compatible_h_dofs_apm = vec![0.0; rt_capacity];
                let mut nodal_h_xyz_apm = vec![f64::NAN; charge_xyz_count];
                let boundary_gauge_variant =
                    c_string(fullmag_ir::ANTENNA_VECTOR_POTENTIAL_BOUNDARY_GAUGE, "boundary_gauge_variant")?;
                let vector_potential_request =
                    ffi::fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1 {
                        abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_VECTOR_POTENTIAL_ABI_VERSION,
                        reserved_flags: 0,
                        struct_size: std::mem::size_of::<
                            ffi::fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1,
                        >() as u64,
                        rt0: request_ffi,
                        mu0_si: fullmag_ir::ANTENNA_VECTOR_POTENTIAL_MU0_SI,
                        relative_tolerance: fullmag_ir::ANTENNA_VECTOR_POTENTIAL_RELATIVE_TOLERANCE,
                        maximum_nd_dofs: fullmag_ir::ANTENNA_VECTOR_POTENTIAL_MAX_ND_DOFS,
                        maximum_h1_dofs: fullmag_ir::ANTENNA_VECTOR_POTENTIAL_MAX_H1_DOFS,
                        boundary_gauge_variant: boundary_gauge_variant.as_ptr(),
                    };
                let mut vector_potential_result =
                    ffi::fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1 {
                        abi_version: ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_VECTOR_POTENTIAL_ABI_VERSION,
                        reserved_flags: 0,
                        struct_size: std::mem::size_of::<
                            ffi::fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                        >() as u64,
                        rt0: result_ffi,
                        a_dofs_t_m: a_dofs_t_m.as_mut_ptr(),
                        a_dofs_t_m_capacity: a_dofs_t_m.len() as u64,
                        a_dofs_t_m_len: 0,
                        gauge_dofs_apm: gauge_dofs_apm.as_mut_ptr(),
                        gauge_dofs_apm_capacity: gauge_dofs_apm.len() as u64,
                        gauge_dofs_apm_len: 0,
                        compatible_b_dofs_t: compatible_b_dofs_t.as_mut_ptr(),
                        compatible_b_dofs_t_capacity: compatible_b_dofs_t.len() as u64,
                        compatible_b_dofs_t_len: 0,
                        compatible_h_dofs_apm: compatible_h_dofs_apm.as_mut_ptr(),
                        compatible_h_dofs_apm_capacity: compatible_h_dofs_apm.len() as u64,
                        compatible_h_dofs_apm_len: 0,
                        converged: 0,
                        harmonic_count: 0,
                        essential_nd_dof_count: 0,
                        essential_h1_dof_count: 0,
                        first_block_residual: f64::NAN,
                        constraint_residual: f64::NAN,
                        weak_ampere_residual: f64::NAN,
                        compatible_divergence_residual: f64::NAN,
                        source_pairing_norm: f64::NAN,
                        operator_version: [0; 96],
                        source_view_identity_digest: [0; 65],
                        boundary_gauge_variant: [0; 64],
                        error_message: [0; 256],
                        diagnostics_json: [0; 1024],
                        nodal_h_xyz_apm: nodal_h_xyz_apm.as_mut_ptr(),
                        nodal_h_xyz_apm_capacity: nodal_h_xyz_apm.len() as u64,
                        nodal_h_xyz_apm_len: 0,
                    };
                let status = unsafe {
                    ffi::fullmag_fem_solve_steady_transport_rt0_oersted_vector_potential_with_charge_snapshot_v1(
                        &vector_potential_request,
                        &mut vector_potential_result,
                        &mut charge_snapshot_ffi,
                    )
                };
                result_ffi = vector_potential_result.rt0;
                vector_potential_result_ffi = Some((vector_potential_result, nodal_h_xyz_apm));
                status
            } else {
                unsafe {
                    ffi::fullmag_fem_solve_steady_transport_rt0_with_charge_snapshot_v1(
                        &request_ffi, &mut result_ffi, &mut charge_snapshot_ffi,
                    )
                }
            }
        }
    };
    if status != ffi::FULLMAG_FEM_OK {
        if prepared.is_some()
            && matches!(oersted_method, NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature | NativeFemSteadyTransportOerstedMethod::AnalyticRt0Surface)
        {
            if let Some(native_failure) = native_failure {
                *native_failure = crate::antenna_field_solution::closed_loop_execution::known_native_call_failure(status);
            }
        }
        let error_message = vector_potential_result_ffi
            .as_ref()
            .map(|(result, _)| chars(&result.error_message))
            .filter(|message| !message.is_empty())
            .or_else(|| {
                direct_oersted_result_ffi
                    .as_ref()
                    .map(|(result, _, _)| chars(&result.error_message))
                    .filter(|message| !message.is_empty())
            })
            .or_else(|| surface_result_ffi.as_ref().map(|buffer| chars(&buffer.header.error_message)).filter(|message| !message.is_empty()))
            .unwrap_or_else(|| chars(&result_ffi.error_message));
        return Err(RunError {
            message: error_message,
        });
    }
    if result_ffi.converged == 0
        || result_ffi.rt0_dof_values_len > rt0_dof_values.len() as u64
        || result_ffi.canonical_face_records_len > canonical_face_records.len() as u64
    {
        return Err(RunError {
            message: "native FEM RT0 returned a non-converged or out-of-range result".into(),
        });
    }
    if charge_snapshot_ffi.electric_potential_v_len != charge_node_count as u64
        || charge_snapshot_ffi.stable_vertex_ids_len != charge_node_count as u64
        || charge_snapshot_ffi.vertex_xyz_m_len != charge_xyz_count as u64
    {
        return Err(RunError {
            message: "native FEM charge snapshot returned incomplete V/IDs/xyz lengths".into(),
        });
    }
    let charge_potential_snapshot = NativeFemChargePotentialSnapshot {
        electric_potential_v: charge_potential_v,
        stable_vertex_ids: charge_stable_ids,
        vertex_positions_xyz_m: charge_vertex_xyz.chunks_exact(3)
            .map(|point| [point[0], point[1], point[2]]).collect(),
        stable_vertex_id_version: chars(&charge_snapshot_ffi.stable_vertex_id_version),
        source_view_identity_digest: chars(&charge_snapshot_ffi.source_view_identity_digest),
    };
    validate_charge_potential_snapshot(
        &charge_potential_snapshot, &expected_charge_ids, &expected_charge_positions,
        &chars(&result_ffi.view_identity_digest),
    )?;
    let diagnostics_text = chars(&result_ffi.diagnostics_json);
    let diagnostics = serde_json::from_str(&diagnostics_text).map_err(|error| RunError {
        message: format!("invalid native FEM RT0 diagnostics JSON: {error}"),
    })?;
    let finite = |label: &str, value: f64| -> Result<f64, RunError> {
        if value.is_finite() {
            Ok(value)
        } else {
            Err(RunError {
                message: format!("native FEM RT0 returned non-finite {label}"),
            })
        }
    };
    let canonical_face_records = canonical_face_records
        .into_iter()
        .take(result_ffi.canonical_face_records_len as usize)
        .map(|record| (record.face_vertex_ids, record.flux_a))
        .collect::<Vec<_>>();
    if let (Some(prepared),Some(buffer))=(prepared.as_ref(),source_snapshot_buffer.as_mut()){buffer.header=prepared.outer.source;}
    let mut closed_loop_source_snapshot = source_snapshot_buffer.map(|buffer| {
        if prepared.is_some(){buffer.finish_expected(request.mesh,view.closure,view.stable_vertex_ids,&chars(&result_ffi.view_identity_digest),&charge_potential_snapshot.electric_potential_v,&canonical_face_records,1336)}
        else{buffer.finish(request.mesh,view.closure,view.stable_vertex_ids,&chars(&result_ffi.view_identity_digest),&charge_potential_snapshot.electric_potential_v,&canonical_face_records)}
    }).transpose()?;
    let prepared_closed_loop_source_snapshot=prepared.map(|buffer|buffer.finish(
        closed_loop_source_snapshot.take().ok_or_else(||RunError{message:"prepared accepted source absent".into()})?,
        &charge_potential_snapshot.electric_potential_v,&canonical_face_records,&chars(&result_ffi.balance_certificate_digest))).transpose()?;
    let mut oersted_surface_snapshot = None;
    let oersted = if let Some(buffer) = surface_result_ffi {
        let source = prepared_closed_loop_source_snapshot.as_ref().ok_or_else(|| RunError { message: "accepted surface source absent".into() })?;
        let (field, snapshot) = buffer.finish(target_points.ok_or_else(|| RunError { message: "surface targets absent".into() })?, source, &chars(&result_ffi.view_identity_digest))?;
        oersted_surface_snapshot = Some(snapshot);
        Some(field)
    } else if let Some((oersted_result, mut h_xyz_apm, snapshot_buffer)) = direct_oersted_result_ffi {
        if oersted_result.h_xyz_apm_len != h_xyz_apm.len() as u64
            || oersted_result.h_xyz_apm_capacity != h_xyz_apm.len() as u64
            || oersted_result.h_xyz_apm != h_xyz_apm.as_mut_ptr()
            || oersted_result.abi_version != ffi::FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_ABI_VERSION
            || oersted_result.reserved_flags != 0
            || oersted_result.struct_size != std::mem::size_of::<ffi::fullmag_fem_steady_transport_rt0_oersted_result_v1>() as u64
            || h_xyz_apm.iter().any(|value| !value.is_finite())
        {
            return Err(RunError {
                message: "native FEM OE-F1 returned an invalid H field buffer".into(),
            });
        }
        let source_view_identity_digest = chars(&oersted_result.source_view_identity_digest);
        if source_view_identity_digest != chars(&result_ffi.view_identity_digest) {
            return Err(RunError {
                message: "native FEM OE-F1 source view digest differs from the RT0 result".into(),
            });
        }
        let operator_version = chars(&oersted_result.operator_version);
        if operator_version != fullmag_ir::ANTENNA_DIRECT_OERSTED_OPERATOR_VERSION {
            return Err(RunError {
                message: format!(
                    "native FEM OE-F1 returned unexpected operator version '{operator_version}'"
                ),
            });
        }
        validate_direct_oersted_convergence(
            oersted_result.unconverged_pair_count,
            oersted_result.maximum_pair_error_apm,
        )?;
        let points = target_points.ok_or_else(|| RunError {
            message: "native FEM OE-F1 snapshot has no authored target points".into(),
        })?;
        let quadrature_snapshot = if let Some(budget) = direct_budget {
            snapshot_buffer.finish_with_budget(&oersted_result, points, &h_xyz_apm,
                rt0_cell_count, &source_view_identity_digest, budget)?
        } else {
            snapshot_buffer.finish(&oersted_result, points, &h_xyz_apm,
                rt0_cell_count, &source_view_identity_digest)?
        };
        let diagnostics = quadrature_snapshot.diagnostics();
        Some(NativeFemOerstedField {
            field: h_xyz_apm,
            operator_version,
            source_view_identity_digest,
            source_target_pairs: Some(oersted_result.source_target_pairs),
            refined_pairs: Some(oersted_result.refined_pairs),
            unconverged_pair_count: Some(oersted_result.unconverged_pair_count),
            maximum_pair_error_apm: Some(oersted_result.maximum_pair_error_apm),
            diagnostics,
            quadrature_snapshot: Some(quadrature_snapshot),
        })
    } else if let Some((oersted_result, nodal_h_xyz_apm)) = vector_potential_result_ffi {
        if oersted_result.nodal_h_xyz_apm_len != nodal_h_xyz_apm.len() as u64
            || oersted_result.nodal_h_xyz_apm_len > oersted_result.nodal_h_xyz_apm_capacity
            || nodal_h_xyz_apm.iter().any(|value| !value.is_finite())
        {
            return Err(RunError {
                message: "native FEM OE-F2 returned an invalid nodal H field buffer".into(),
            });
        }
        let source_view_identity_digest = chars(&oersted_result.source_view_identity_digest);
        if source_view_identity_digest != chars(&result_ffi.view_identity_digest) {
            return Err(RunError {
                message: "native FEM OE-F2 source view digest differs from the RT0 result".into(),
            });
        }
        let operator_version = chars(&oersted_result.operator_version);
        if operator_version != fullmag_ir::ANTENNA_VECTOR_POTENTIAL_OPERATOR_VERSION {
            return Err(RunError {
                message: format!(
                    "native FEM OE-F2 returned unexpected operator version '{operator_version}'"
                ),
            });
        }
        let diagnostics_text = chars(&oersted_result.diagnostics_json);
        let diagnostics = serde_json::from_str(&diagnostics_text).map_err(|error| RunError {
            message: format!("invalid native FEM OE-F2 diagnostics JSON: {error}"),
        })?;
        Some(NativeFemOerstedField {
            field: nodal_h_xyz_apm,
            operator_version,
            source_view_identity_digest,
            source_target_pairs: None,
            refined_pairs: None,
            unconverged_pair_count: None,
            maximum_pair_error_apm: None,
            diagnostics,
            quadrature_snapshot: None,
        })
    } else {
        None
    };
    Ok(NativeFemSteadyTransportRt0Result {
        charge_potential_snapshot,
        prepared_closed_loop_source_snapshot,
        rt0_dof_values: rt0_dof_values
            .into_iter()
            .take(result_ffi.rt0_dof_values_len as usize)
            .map(|value| finite("RT0 DOF", value))
            .collect::<Result<_, _>>()?,
        canonical_face_records,
        max_element_divergence_a: finite(
            "element divergence",
            result_ffi.max_element_divergence_a,
        )?,
        max_internal_face_jump_a: finite(
            "internal face jump",
            result_ffi.max_internal_face_jump_a,
        )?,
        net_outer_flux_a: finite("outer flux", result_ffi.net_outer_flux_a)?,
        electrode_balance_relative: finite(
            "electrode balance",
            result_ffi.electrode_balance_relative,
        )?,
        max_closure_interface_mismatch_a: finite(
            "closure interface mismatch",
            result_ffi.max_closure_interface_mismatch_a,
        )?,
        scaled_kkt_residual: finite("scaled KKT residual", result_ffi.scaled_kkt_residual)?,
        correction_norm_mw: finite("correction norm", result_ffi.correction_norm_mw)?,
        operator_version: chars(&result_ffi.operator_version),
        fe_space: chars(&result_ffi.fe_space),
        flux_unit: chars(&result_ffi.flux_unit),
        canonical_face_digest: chars(&result_ffi.canonical_face_digest),
        balance_certificate_digest: chars(&result_ffi.balance_certificate_digest),
        view_identity_digest: chars(&result_ffi.view_identity_digest),
        diagnostics,
        oersted_h_xyz_apm: oersted.as_ref().map(|value| value.field.clone()),
        oersted_operator_version: oersted.as_ref().map(|value| value.operator_version.clone()),
        oersted_source_view_identity_digest: oersted
            .as_ref()
            .map(|value| value.source_view_identity_digest.clone()),
        oersted_source_target_pairs: oersted.as_ref().and_then(|value| value.source_target_pairs),
        oersted_refined_pairs: oersted.as_ref().and_then(|value| value.refined_pairs),
        oersted_unconverged_pair_count: oersted
            .as_ref()
            .and_then(|value| value.unconverged_pair_count),
        oersted_maximum_pair_error_apm: oersted
            .as_ref()
            .and_then(|value| value.maximum_pair_error_apm),
        oersted_diagnostics: oersted.as_ref().map(|value| value.diagnostics.clone()),
        oersted_quadrature_snapshot: oersted.and_then(|value| value.quadrature_snapshot),
        oersted_surface_snapshot,
    })
}

fn validate_direct_oersted_convergence(
    unconverged_pair_count: u64,
    maximum_pair_error_apm: f64,
) -> Result<(), RunError> {
    if !maximum_pair_error_apm.is_finite() {
        return Err(RunError {
            message: "native FEM OE-F1 returned a non-finite pair error".into(),
        });
    }
    if unconverged_pair_count != 0 {
        return Err(RunError {
            message: format!(
                "native FEM OE-F1 did not converge for {unconverged_pair_count} source-target pairs (maximum pair error {maximum_pair_error_apm:.17e} A/m)"
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::descriptor::materialize_native_fem_steady_transport_request;
    use super::provenance::transport_provenance;
    use super::*;
    use fullmag_ir::{
        BackendTarget, ChargePotentialGaugeIR, ChargeSolverPolicyIR, ExecutionDevice,
        ExecutionMode, ExecutionPrecision, FdmPlanIR, GridDimensions,
        LinearTransportSolverPolicyIR, ReciprocalNonlinearSolverPolicyIR,
        RequestedTransportExecutionIR, ResolvedChargeBoundaryConditionIR,
        ResolvedChargeBoundaryFaceIR, ResolvedFdmCoupledSpinTransportIR,
        ResolvedFdmSpinTransportIR, ResolvedFemSpinTransportIR, ResolvedReciprocalMaterialIR,
        ResolvedSpinBoundaryConditionIR, ResolvedSpinBoundaryFaceIR, ResolvedSpinReactionLengthsIR,
        ResolvedSpinTransportPlanIR, SpinSolverPolicyIR, StructuredBoundaryFaceIR,
        TransportCouplingIR,
    };
    use std::collections::HashMap;

    #[test]
    fn direct_oersted_adapter_rejects_unconverged_pairs() {
        assert!(validate_direct_oersted_convergence(0, 1.0e-9).is_ok());
        let error = validate_direct_oersted_convergence(2, 1.0e-3).unwrap_err();
        assert!(error.message.contains("2 source-target pairs"));
        assert!(validate_direct_oersted_convergence(0, f64::NAN).is_err());
    }

    fn request() -> NativeFemSteadyTransportRequest {
        NativeFemSteadyTransportRequest {
            mesh: MeshIR::from_legacy_tet4(
                "tet".to_string(),
                vec![
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                vec![[0, 1, 2, 3]],
                vec![1],
                vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
                vec![1, 1, 1, 1],
                vec![],
                vec![],
                HashMap::new(),
            ),
            execution: NativeFemSteadyTransportExecution::CpuDouble,
            interface: NativeFemSteadyTransportInterface::TransparentConformingH1,
            gauge: NativeFemSteadyTransportGauge::BoundaryReference,
            constitutive_model: NativeFemSteadyTransportConstitutiveModel::OneWay,
            constitutive_version: CONSTITUTIVE_VERSION.to_string(),
            operator_version: OPERATOR_VERSION.to_string(),
            physical_residual_version: PHYSICAL_RESIDUAL_VERSION.to_string(),
            charge_conductivity_spm_per_element: vec![4.0],
            magnetization: vec![[0.0, 0.0, 1.0]; 4],
            sigma_s_spm: 5.0,
            sigma_parallel_spm: None,
            sigma_perpendicular_spm: None,
            sigma_ahe_spm: None,
            polarization_p: 0.2,
            theta_sh: 0.1,
            lambda_sf_m: 0.5,
            lambda_j_m: Some(0.4),
            lambda_phi_m: Some(0.6),
            gamma_e_per_ts: 1.760_859_630_23e11,
            saturation_magnetization_apm: 8.0e5,
            relative_tolerance: 1.0e-10,
            absolute_tolerance: 0.0,
            maximum_iterations: 500,
            charge_dirichlet: vec![(1, 1.0)],
            spin_dirichlet: vec![],
        }
    }

    pub(crate) fn resolved_plan() -> ResolvedSpinTransportPlanIR {
        let charge_solver = ChargeSolverPolicyIR {
            engine: "cg".into(),
            linear: LinearTransportSolverPolicyIR {
                relative_tolerance: 1.0e-10,
                absolute_tolerance: 0.0,
                max_iterations: 500,
            },
            physical_residual_version: "charge_balance_integrated_l2.v1".into(),
            operator_version: "fem_charge_conforming_h1_p1.transparent.v1".into(),
        };
        let spin_solver = SpinSolverPolicyIR {
            engine: "gmres".into(),
            linear: LinearTransportSolverPolicyIR {
                relative_tolerance: 1.0e-10,
                absolute_tolerance: 0.0,
                max_iterations: 500,
            },
            physical_residual_version: PHYSICAL_RESIDUAL_VERSION.into(),
            operator_version: OPERATOR_VERSION.into(),
            default_external_boundary: "spin_insulating".into(),
            reciprocal_nonlinear: None,
        };
        let region = fullmag_ir::RegionRefIR {
            object_id: "strip".into(),
            region_id: None,
        };
        let charge_definition = fullmag_ir::ChargeTransportDefinitionIR {
            domain: vec![region.clone()],
            materials: vec![fullmag_ir::ChargeTransportMaterialAssignmentIR {
                region: region.clone(),
                material: fullmag_ir::ChargeTransportMaterialIR {
                    sigma_spm: 4.0,
                    sigma_parallel_spm: None,
                    sigma_perpendicular_spm: None,
                    sigma_ahe_spm: None,
                },
            }],
            boundaries: vec![],
            gauge: ChargePotentialGaugeIR::DirichletReference,
            solver: charge_solver.clone(),
            conservative_current_view: None,
            conservative_current_source: None,
            external_lead_preparation: None,
            structured_current_closure: None,
        };
        ResolvedSpinTransportPlanIR {
            module_id: "spin".into(),
            current_source_id: "charge".into(),
            resolved_coupling: TransportCouplingIR::OneWay,
            requested_execution: RequestedTransportExecutionIR {
                discretization: BackendTarget::Auto,
                device: ExecutionDevice::Auto,
                precision: ExecutionPrecision::Double,
                execution_mode: ExecutionMode::Strict,
            },
            resolved_discretization: BackendTarget::Fem,
            resolved_device: ExecutionDevice::Cpu,
            resolved_precision: ExecutionPrecision::Double,
            resolved_execution_mode: ExecutionMode::Strict,
            constitutive_version: CONSTITUTIVE_VERSION.into(),
            operator_version: OPERATOR_VERSION.into(),
            physical_residual_version: PHYSICAL_RESIDUAL_VERSION.into(),
            capabilities: vec![
                "transport.charge.ohmic".into(),
                "transport.spin.steady_drift_diffusion".into(),
                "transport.spin.direct_she".into(),
                "transport.coupling.one_way".into(),
            ],
            inserted_default_boundaries: vec!["all_unassigned_external_surfaces".into()],
            fdm_object_cells: Default::default(),
            fdm_cpu_double: None,
            fdm_gpu_double: None,
            fdm_cpu_double_reciprocal: None,
            fdm_cpu_double_transient: None,
            fem_cpu_double: Some(ResolvedFemSpinTransportIR {
                descriptor_schema: "fullmag.fem.spin_transport_descriptor.v1".into(),
                charge_definition,
                time_envelope: None,
                charge_domain: fullmag_ir::ResolvedFemTransportDomainIR {
                    regions: vec![region.clone()],
                    element_mask: vec![true],
                },
                spin_domain: fullmag_ir::ResolvedFemTransportDomainIR {
                    regions: vec![region],
                    element_mask: vec![true],
                },
                charge_insulating_boundaries: vec![],
                spin_insulating_boundaries: vec![fullmag_ir::ResolvedFemBoundaryMarkerSetIR {
                    id: "default:spin_insulating".into(),
                    boundary_attributes: vec![1],
                }],
                interfaces: vec![],
                torque_target: None,
                charge_conductivity_spm_per_element: vec![4.0],
                charge_gauge: ChargePotentialGaugeIR::DirichletReference,
                charge_solver,
                charge_dirichlet: vec![(1, 1.0)],
                spin_dirichlet: vec![],
                sigma_s_spm: 5.0,
                reciprocal_material: None,
                polarization_p: 0.2,
                theta_sh: 0.1,
                lambda_sf_m: 0.5,
                lambda_j_m: Some(0.4),
                lambda_phi_m: Some(0.6),
                saturation_magnetization_apm: 8.0e5,
                gamma_e_rad_per_s_t: 1.760_859_630_23e11,
                spin_solver,
                resolved_charge_engine: "cg".into(),
                resolved_spin_engine: "gmres".into(),
                interface_law: "transparent".into(),
                interface_realization: "transparent_conforming_h1".into(),
                stage_coupling: "none".into(),
                capability_status: "reference_executable".into(),
                implementation_state: "executable".into(),
                validation_state: "algebra_validated".into(),
                validation_scope: "fem_cpu_double_conforming_h1_p1_transparent_m1".into(),
                oersted_source_bound: false,
                conservative_current_view: None,
            }),
            fem_tier2_broken_h1: None,
            fdm_multilayer_tier2: None,
        }
    }

    fn resolved_m2_plan() -> ResolvedSpinTransportPlanIR {
        let mut plan = resolved_plan();
        plan.resolved_coupling = TransportCouplingIR::Bidirectional;
        plan.constitutive_version = M2_CONSTITUTIVE_VERSION.into();
        plan.operator_version = M2_OPERATOR_VERSION.into();
        plan.capabilities = vec![
            "transport.charge.magnetoresistive".into(),
            "transport.spin.steady_drift_diffusion".into(),
            "transport.spin.direct_she".into(),
            "transport.spin.inverse_she".into(),
            "transport.coupling.bidirectional".into(),
        ];
        let descriptor = plan.fem_cpu_double.as_mut().expect("FEM descriptor");
        descriptor.descriptor_schema = "fullmag.fem.spin_transport_descriptor.m2.v1".into();
        descriptor.charge_definition.materials[0]
            .material
            .sigma_parallel_spm = Some(4.4);
        descriptor.charge_definition.materials[0]
            .material
            .sigma_perpendicular_spm = Some(4.0);
        descriptor.charge_definition.materials[0]
            .material
            .sigma_ahe_spm = Some(0.2);
        descriptor.charge_definition.solver.engine = "block_gmres".into();
        descriptor.charge_definition.solver.operator_version = M2_OPERATOR_VERSION.into();
        descriptor
            .charge_definition
            .solver
            .physical_residual_version = PHYSICAL_RESIDUAL_VERSION.into();
        descriptor.charge_solver = descriptor.charge_definition.solver.clone();
        descriptor.reciprocal_material = Some(fullmag_ir::ResolvedReciprocalMaterialIR {
            sigma_spm: 4.0,
            sigma_spin_spm: 5.0,
            sigma_parallel_spm: 4.4,
            sigma_perpendicular_spm: 4.0,
            sigma_ahe_spm: 0.2,
            polarization_p: 0.2,
            theta_sh: 0.1,
        });
        descriptor.spin_solver.operator_version = M2_OPERATOR_VERSION.into();
        descriptor.resolved_charge_engine = "gmres".into();
        descriptor.validation_scope = "fem_cpu_double_conforming_h1_p1_reciprocal_m2".into();
        plan
    }

    fn common_direct_she_fdm_plan(nz: usize) -> FdmPlanIR {
        let cells = nz;
        let descriptor = ResolvedFdmSpinTransportIR {
            descriptor_schema: "fullmag.fdm.spin_transport_descriptor.v1".into(),
            realization: fullmag_ir::FdmCpuTransportRealizationIR::RustReferenceV1,
            enclosing_execution_mode: fullmag_ir::ExecutionMode::Strict,
            time_envelope: None,
            transport_active_mask: vec![true; cells],
            magnetic_active_mask: vec![true; cells],
            charge_active_cells: vec![true; cells],
            charge_conductivity_spm: vec![3.0; cells],
            charge_boundaries: vec![
                ResolvedChargeBoundaryFaceIR {
                    source_id: "x_min".into(),
                    face: StructuredBoundaryFaceIR::XMin,
                    condition: ResolvedChargeBoundaryConditionIR::Voltage { potential_v: 0.5 },
                },
                ResolvedChargeBoundaryFaceIR {
                    source_id: "x_max".into(),
                    face: StructuredBoundaryFaceIR::XMax,
                    condition: ResolvedChargeBoundaryConditionIR::Voltage { potential_v: -0.5 },
                },
                ResolvedChargeBoundaryFaceIR {
                    source_id: "y_min".into(),
                    face: StructuredBoundaryFaceIR::YMin,
                    condition: ResolvedChargeBoundaryConditionIR::Insulating,
                },
                ResolvedChargeBoundaryFaceIR {
                    source_id: "y_max".into(),
                    face: StructuredBoundaryFaceIR::YMax,
                    condition: ResolvedChargeBoundaryConditionIR::Insulating,
                },
                ResolvedChargeBoundaryFaceIR {
                    source_id: "z_min".into(),
                    face: StructuredBoundaryFaceIR::ZMin,
                    condition: ResolvedChargeBoundaryConditionIR::Insulating,
                },
                ResolvedChargeBoundaryFaceIR {
                    source_id: "z_max".into(),
                    face: StructuredBoundaryFaceIR::ZMax,
                    condition: ResolvedChargeBoundaryConditionIR::Insulating,
                },
            ],
            specified_current_faces: Vec::new(),
            structured_current_closure: None,
            charge_gauge: ChargePotentialGaugeIR::DirichletReference,
            charge_solver: ChargeSolverPolicyIR {
                engine: "cg".into(),
                linear: LinearTransportSolverPolicyIR {
                    relative_tolerance: 1.0e-11,
                    absolute_tolerance: 1.0e-14,
                    max_iterations: 2000,
                },
                physical_residual_version: "charge_balance_integrated_l2.v1".into(),
                operator_version: "fv_charge_harmonic_v1".into(),
            },
            spin_active_cells: vec![true; cells],
            spin_conductivity_spm: vec![2.0; cells],
            polarization_p: vec![0.0; cells],
            theta_sh: vec![0.1; cells],
            reactions: vec![
                ResolvedSpinReactionLengthsIR {
                    spin_flip_m: Some(0.2),
                    exchange_m: None,
                    dephasing_m: None,
                };
                cells
            ],
            region_ids: vec![0; cells],
            spin_boundaries: vec![
                ResolvedSpinBoundaryFaceIR {
                    source_id: "spin_x_min".into(),
                    face: StructuredBoundaryFaceIR::XMin,
                    condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
                },
                ResolvedSpinBoundaryFaceIR {
                    source_id: "spin_x_max".into(),
                    face: StructuredBoundaryFaceIR::XMax,
                    condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
                },
                ResolvedSpinBoundaryFaceIR {
                    source_id: "spin_y_min".into(),
                    face: StructuredBoundaryFaceIR::YMin,
                    condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
                },
                ResolvedSpinBoundaryFaceIR {
                    source_id: "spin_y_max".into(),
                    face: StructuredBoundaryFaceIR::YMax,
                    condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
                },
                ResolvedSpinBoundaryFaceIR {
                    source_id: "spin_z_min".into(),
                    face: StructuredBoundaryFaceIR::ZMin,
                    condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
                },
                ResolvedSpinBoundaryFaceIR {
                    source_id: "spin_z_max".into(),
                    face: StructuredBoundaryFaceIR::ZMax,
                    condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
                },
            ],
            interfaces: vec![],
            torque_target_masks: vec![],
            torque_target_cells: vec![false; cells],
            saturation_magnetization_apm: vec![8.0e5; cells],
            gamma_e_rad_per_s_t: 1.760_859_630_23e11,
            spin_solver: SpinSolverPolicyIR {
                engine: "gmres".into(),
                linear: LinearTransportSolverPolicyIR {
                    relative_tolerance: 1.0e-11,
                    absolute_tolerance: 1.0e-14,
                    max_iterations: 2000,
                },
                physical_residual_version: PHYSICAL_RESIDUAL_VERSION.into(),
                operator_version: "fv_spin_upwind_v1".into(),
                default_external_boundary: "spin_insulating".into(),
                reciprocal_nonlinear: None,
            },
            torque_formula_version: None,
            oersted_source_bound: false,
        };
        FdmPlanIR {
            grid: GridDimensions {
                cells: [1, 1, nz as u32],
            },
            cell_size: [1.0, 0.1, 1.0 / nz as f64],
            active_mask: Some(vec![true; cells]),
            initial_magnetization: vec![[0.0, 0.0, 1.0]; cells],
            spin_transport_plans: vec![ResolvedSpinTransportPlanIR {
                module_id: "spin".into(),
                current_source_id: "charge".into(),
                resolved_coupling: TransportCouplingIR::OneWay,
                requested_execution: RequestedTransportExecutionIR {
                    discretization: BackendTarget::Fdm,
                    device: ExecutionDevice::Cpu,
                    precision: ExecutionPrecision::Double,
                    execution_mode: ExecutionMode::Strict,
                },
                resolved_discretization: BackendTarget::Fdm,
                resolved_device: ExecutionDevice::Cpu,
                resolved_precision: ExecutionPrecision::Double,
                resolved_execution_mode: ExecutionMode::Strict,
                constitutive_version: "transport_constitutive.one_way.fullmag.v1".into(),
                operator_version: "fv_spin_upwind_v1".into(),
                physical_residual_version: PHYSICAL_RESIDUAL_VERSION.into(),
                capabilities: vec!["transport.spin.direct_she".into()],
                inserted_default_boundaries: vec![],
                fdm_object_cells: Default::default(),
                fdm_cpu_double: Some(descriptor),
                fdm_gpu_double: None,
                fdm_cpu_double_reciprocal: None,
                fdm_cpu_double_transient: None,
                fem_cpu_double: None,
                fem_tier2_broken_h1: None,
                fdm_multilayer_tier2: None,
            }],
            ..FdmPlanIR::default()
        }
    }

    fn common_direct_she_fem_mesh(nz: usize) -> MeshIR {
        let node = |x: usize, y: usize, z: usize| -> u32 { (z * 4 + y * 2 + x) as u32 };
        let mut nodes = Vec::with_capacity((nz + 1) * 4);
        for z in 0..=nz {
            for y in 0..=1 {
                for x in 0..=1 {
                    nodes.push([x as f64, 0.1 * y as f64, z as f64 / nz as f64]);
                }
            }
        }
        let mut elements = Vec::with_capacity(nz * 6);
        let mut element_markers = Vec::with_capacity(nz * 6);
        let mut boundary_faces = Vec::with_capacity(nz * 8 + 4);
        let mut boundary_markers = Vec::with_capacity(nz * 8 + 4);
        for z in 0..nz {
            let a = node(0, 0, z);
            let b = node(1, 0, z);
            let c = node(1, 1, z);
            let d = node(0, 1, z);
            let e = node(0, 0, z + 1);
            let f = node(1, 0, z + 1);
            let g = node(1, 1, z + 1);
            let h = node(0, 1, z + 1);
            elements.extend([
                [a, b, c, g],
                [a, c, d, g],
                [a, d, h, g],
                [a, h, e, g],
                [a, e, f, g],
                [a, f, b, g],
            ]);
            element_markers.extend((0..6).map(|_| 1));

            let mut add_face = |face: [u32; 3], marker: u32| {
                boundary_faces.push(face);
                boundary_markers.push(marker);
            };
            if z == 0 {
                add_face([a, b, c], 3);
                add_face([a, c, d], 3);
            }
            if z + 1 == nz {
                add_face([e, f, g], 3);
                add_face([e, g, h], 3);
            }
            add_face([a, d, h], 1);
            add_face([a, h, e], 1);
            add_face([b, c, g], 2);
            add_face([b, g, f], 2);
            add_face([a, e, f], 3);
            add_face([a, f, b], 3);
            add_face([c, d, g], 3);
            add_face([d, h, g], 3);
        }
        MeshIR::from_legacy_tet4(
            "direct-she-common-limit".into(),
            nodes,
            elements,
            element_markers,
            boundary_faces,
            boundary_markers,
            vec![],
            vec![],
            HashMap::new(),
        )
    }

    fn common_reciprocal_m2_fdm_plan(nz: usize) -> FdmPlanIR {
        let cells = nz;
        let descriptor = ResolvedFdmCoupledSpinTransportIR {
            descriptor_schema: "fullmag.fdm.coupled_spin_transport_descriptor.v2".into(),
            time_envelope: None,
            active_cells: vec![true; cells],
            magnetic_active_mask: vec![true; cells],
            reciprocal_materials: vec![
                ResolvedReciprocalMaterialIR {
                    sigma_spm: 4.0,
                    sigma_spin_spm: 5.0,
                    sigma_parallel_spm: 6.0,
                    sigma_perpendicular_spm: 3.0,
                    sigma_ahe_spm: 0.0,
                    polarization_p: 0.25,
                    theta_sh: 0.0,
                };
                cells
            ],
            reactions: vec![
                ResolvedSpinReactionLengthsIR {
                    spin_flip_m: Some(0.3),
                    exchange_m: None,
                    dephasing_m: None,
                };
                cells
            ],
            region_ids: vec![0; cells],
            charge_boundaries: vec![
                ResolvedChargeBoundaryFaceIR {
                    source_id: "z_min".into(),
                    face: StructuredBoundaryFaceIR::ZMin,
                    condition: ResolvedChargeBoundaryConditionIR::Voltage { potential_v: 1.0 },
                },
                ResolvedChargeBoundaryFaceIR {
                    source_id: "z_max".into(),
                    face: StructuredBoundaryFaceIR::ZMax,
                    condition: ResolvedChargeBoundaryConditionIR::Voltage { potential_v: 0.0 },
                },
                ResolvedChargeBoundaryFaceIR {
                    source_id: "x_min".into(),
                    face: StructuredBoundaryFaceIR::XMin,
                    condition: ResolvedChargeBoundaryConditionIR::Insulating,
                },
                ResolvedChargeBoundaryFaceIR {
                    source_id: "x_max".into(),
                    face: StructuredBoundaryFaceIR::XMax,
                    condition: ResolvedChargeBoundaryConditionIR::Insulating,
                },
                ResolvedChargeBoundaryFaceIR {
                    source_id: "y_min".into(),
                    face: StructuredBoundaryFaceIR::YMin,
                    condition: ResolvedChargeBoundaryConditionIR::Insulating,
                },
                ResolvedChargeBoundaryFaceIR {
                    source_id: "y_max".into(),
                    face: StructuredBoundaryFaceIR::YMax,
                    condition: ResolvedChargeBoundaryConditionIR::Insulating,
                },
            ],
            spin_boundaries: vec![
                ResolvedSpinBoundaryFaceIR {
                    source_id: "z_min".into(),
                    face: StructuredBoundaryFaceIR::ZMin,
                    condition: ResolvedSpinBoundaryConditionIR::SpecifiedPotential {
                        value_v: [0.0, 0.0, 0.2],
                    },
                },
                ResolvedSpinBoundaryFaceIR {
                    source_id: "z_max".into(),
                    face: StructuredBoundaryFaceIR::ZMax,
                    condition: ResolvedSpinBoundaryConditionIR::SpecifiedPotential {
                        value_v: [0.0, 0.0, 0.0],
                    },
                },
                ResolvedSpinBoundaryFaceIR {
                    source_id: "x_min".into(),
                    face: StructuredBoundaryFaceIR::XMin,
                    condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
                },
                ResolvedSpinBoundaryFaceIR {
                    source_id: "x_max".into(),
                    face: StructuredBoundaryFaceIR::XMax,
                    condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
                },
                ResolvedSpinBoundaryFaceIR {
                    source_id: "y_min".into(),
                    face: StructuredBoundaryFaceIR::YMin,
                    condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
                },
                ResolvedSpinBoundaryFaceIR {
                    source_id: "y_max".into(),
                    face: StructuredBoundaryFaceIR::YMax,
                    condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
                },
            ],
            interfaces: vec![],
            torque_target_cells: vec![false; cells],
            saturation_magnetization_apm: vec![8.0e5; cells],
            gamma_e_rad_per_s_t: 1.760_859_630_23e11,
            linear_solver: LinearTransportSolverPolicyIR {
                relative_tolerance: 1.0e-11,
                absolute_tolerance: 1.0e-14,
                max_iterations: 2_000,
            },
            nonlinear_solver: ReciprocalNonlinearSolverPolicyIR {
                gmres_restart: 40,
                max_picard_iterations: 4,
                relative_update_tolerance: 1.0e-9,
                eta_transport: 0.25,
            },
            operator_version: "fdm_coupled_charge_spin_fv_block_gmres.v1".into(),
            physical_residual_version: PHYSICAL_RESIDUAL_VERSION.into(),
            constitutive_version: M2_CONSTITUTIVE_VERSION.into(),
            torque_formula_version: None,
            oersted_source_bound: false,
        };
        FdmPlanIR {
            grid: GridDimensions {
                cells: [1, 1, nz as u32],
            },
            cell_size: [1.0, 0.1, 1.0 / nz as f64],
            active_mask: Some(vec![true; cells]),
            initial_magnetization: vec![[0.0, 0.0, 1.0]; cells],
            spin_transport_plans: vec![ResolvedSpinTransportPlanIR {
                module_id: "spin".into(),
                current_source_id: "charge".into(),
                resolved_coupling: TransportCouplingIR::Bidirectional,
                requested_execution: RequestedTransportExecutionIR {
                    discretization: BackendTarget::Fdm,
                    device: ExecutionDevice::Cpu,
                    precision: ExecutionPrecision::Double,
                    execution_mode: ExecutionMode::Strict,
                },
                resolved_discretization: BackendTarget::Fdm,
                resolved_device: ExecutionDevice::Cpu,
                resolved_precision: ExecutionPrecision::Double,
                resolved_execution_mode: ExecutionMode::Strict,
                constitutive_version: M2_CONSTITUTIVE_VERSION.into(),
                operator_version: "fdm_coupled_charge_spin_fv_block_gmres.v1".into(),
                physical_residual_version: PHYSICAL_RESIDUAL_VERSION.into(),
                capabilities: vec![
                    "transport.charge.magnetoresistive".into(),
                    "transport.spin.steady_drift_diffusion".into(),
                    "transport.coupling.bidirectional".into(),
                ],
                inserted_default_boundaries: vec![],
                fdm_object_cells: Default::default(),
                fdm_cpu_double: None,
                fdm_gpu_double: None,
                fdm_cpu_double_reciprocal: Some(descriptor),
                fdm_cpu_double_transient: None,
                fem_cpu_double: None,
                fem_tier2_broken_h1: None,
                fdm_multilayer_tier2: None,
            }],
            ..FdmPlanIR::default()
        }
    }

    fn common_reciprocal_m2_3d_fdm_plan(nxy: usize, nz: usize) -> FdmPlanIR {
        let mut plan = common_reciprocal_m2_fdm_plan(nz);
        let cells = nxy * nxy * nz;
        plan.grid.cells = [nxy as u32, nxy as u32, nz as u32];
        plan.cell_size = [1.0 / nxy as f64, 1.0 / nxy as f64, 1.0 / nz as f64];
        plan.active_mask = Some(vec![true; cells]);
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; cells];

        let descriptor = plan.spin_transport_plans[0]
            .fdm_cpu_double_reciprocal
            .as_mut()
            .expect("reciprocal FDM descriptor");
        descriptor.active_cells = vec![true; cells];
        descriptor.reciprocal_materials = vec![
            ResolvedReciprocalMaterialIR {
                sigma_spm: 4.0,
                sigma_spin_spm: 5.0,
                sigma_parallel_spm: 6.0,
                sigma_perpendicular_spm: 3.0,
                sigma_ahe_spm: 0.2,
                polarization_p: 0.25,
                theta_sh: 0.1,
            };
            cells
        ];
        descriptor.reactions = vec![
            ResolvedSpinReactionLengthsIR {
                spin_flip_m: Some(0.3),
                exchange_m: None,
                dephasing_m: None,
            };
            cells
        ];
        descriptor.region_ids = vec![0; cells];
        descriptor.torque_target_cells = vec![false; cells];
        descriptor.saturation_magnetization_apm = vec![8.0e5; cells];
        descriptor.linear_solver.relative_tolerance = 1.0e-13;
        descriptor.linear_solver.absolute_tolerance = 1.0e-12;
        descriptor.nonlinear_solver.max_picard_iterations = 12;
        descriptor.nonlinear_solver.relative_update_tolerance = 1.0e-8;
        plan
    }

    fn common_reciprocal_m2_fem_mesh(nz: usize) -> MeshIR {
        let node = |x: usize, y: usize, z: usize| -> u32 { (z * 4 + y * 2 + x) as u32 };
        let mut nodes = Vec::with_capacity((nz + 1) * 4);
        for z in 0..=nz {
            for y in 0..=1 {
                for x in 0..=1 {
                    nodes.push([x as f64, 0.1 * y as f64, z as f64 / nz as f64]);
                }
            }
        }
        let mut elements = Vec::with_capacity(nz * 6);
        let mut element_markers = Vec::with_capacity(nz * 6);
        let mut boundary_faces = Vec::with_capacity(nz * 8 + 4);
        let mut boundary_markers = Vec::with_capacity(nz * 8 + 4);
        for z in 0..nz {
            let a = node(0, 0, z);
            let b = node(1, 0, z);
            let c = node(1, 1, z);
            let d = node(0, 1, z);
            let e = node(0, 0, z + 1);
            let f = node(1, 0, z + 1);
            let g = node(1, 1, z + 1);
            let h = node(0, 1, z + 1);
            elements.extend([
                [a, b, c, g],
                [a, c, d, g],
                [a, d, h, g],
                [a, h, e, g],
                [a, e, f, g],
                [a, f, b, g],
            ]);
            element_markers.extend((0..6).map(|_| 1));

            let mut add_face = |face: [u32; 3], marker: u32| {
                boundary_faces.push(face);
                boundary_markers.push(marker);
            };
            if z == 0 {
                add_face([a, b, c], 1);
                add_face([a, c, d], 1);
            }
            if z + 1 == nz {
                add_face([e, f, g], 2);
                add_face([e, g, h], 2);
            }
            add_face([a, d, h], 3);
            add_face([a, h, e], 3);
            add_face([b, c, g], 3);
            add_face([b, g, f], 3);
            add_face([a, e, f], 3);
            add_face([a, f, b], 3);
            add_face([c, d, g], 3);
            add_face([d, h, g], 3);
        }
        MeshIR::from_legacy_tet4(
            "reciprocal-m2-common-limit".into(),
            nodes,
            elements,
            element_markers,
            boundary_faces,
            boundary_markers,
            vec![],
            vec![],
            HashMap::new(),
        )
    }

    fn common_reciprocal_m2_3d_fem_mesh(nxy: usize, nz: usize) -> MeshIR {
        let nodes_per_plane = (nxy + 1) * (nxy + 1);
        let node = |x: usize, y: usize, z: usize| -> u32 {
            (z * nodes_per_plane + y * (nxy + 1) + x) as u32
        };
        let mut nodes = Vec::with_capacity((nz + 1) * nodes_per_plane);
        for z in 0..=nz {
            for y in 0..=nxy {
                for x in 0..=nxy {
                    nodes.push([
                        x as f64 / nxy as f64,
                        y as f64 / nxy as f64,
                        z as f64 / nz as f64,
                    ]);
                }
            }
        }
        let mut elements = Vec::with_capacity(nz * nxy * nxy * 6);
        let mut element_markers = Vec::with_capacity(nz * nxy * nxy * 6);
        let mut boundary_faces = Vec::new();
        let mut boundary_markers = Vec::new();
        for z in 0..nz {
            for y in 0..nxy {
                for x in 0..nxy {
                    let a = node(x, y, z);
                    let b = node(x + 1, y, z);
                    let c = node(x + 1, y + 1, z);
                    let d = node(x, y + 1, z);
                    let e = node(x, y, z + 1);
                    let f = node(x + 1, y, z + 1);
                    let g = node(x + 1, y + 1, z + 1);
                    let h = node(x, y + 1, z + 1);
                    elements.extend([
                        [a, b, c, g],
                        [a, c, d, g],
                        [a, d, h, g],
                        [a, h, e, g],
                        [a, e, f, g],
                        [a, f, b, g],
                    ]);
                    element_markers.extend((0..6).map(|_| 1));

                    let mut add_face = |face: [u32; 3], marker: u32| {
                        boundary_faces.push(face);
                        boundary_markers.push(marker);
                    };
                    if z == 0 {
                        add_face([a, b, c], 1);
                        add_face([a, c, d], 1);
                    }
                    if z + 1 == nz {
                        add_face([e, f, g], 2);
                        add_face([e, g, h], 2);
                    }
                    if x == 0 {
                        add_face([a, d, h], 3);
                        add_face([a, h, e], 3);
                    }
                    if x + 1 == nxy {
                        add_face([b, c, g], 3);
                        add_face([b, g, f], 3);
                    }
                    if y == 0 {
                        add_face([a, e, f], 3);
                        add_face([a, f, b], 3);
                    }
                    if y + 1 == nxy {
                        add_face([c, d, g], 3);
                        add_face([d, h, g], 3);
                    }
                }
            }
        }
        MeshIR::from_legacy_tet4(
            "reciprocal-m2-3d-common-limit".into(),
            nodes,
            elements,
            element_markers,
            boundary_faces,
            boundary_markers,
            vec![],
            vec![],
            HashMap::new(),
        )
    }

    #[test]
    fn reciprocal_m2_common_si_limit_matches_fdm_and_fem_reference_profiles() {
        if !crate::native_fem::is_cpu_available() {
            eprintln!(
                "skipping reciprocal M2 FDMâ†”FEM common-limit test: native FEM CPU unavailable"
            );
            return;
        }

        const SIGMA_SPM: f64 = 4.0;
        const SIGMA_SPIN_SPM: f64 = 5.0;
        const SIGMA_PARALLEL_SPM: f64 = 6.0;
        const SIGMA_PERPENDICULAR_SPM: f64 = 3.0;
        const POLARIZATION: f64 = 0.25;
        const LAMBDA_SF_M: f64 = 0.3;
        const SPIN_Z_MIN_V: f64 = 0.2;
        let mut resolution_errors = Vec::new();

        for nz in [8usize, 16, 32] {
            let fdm_plan = common_reciprocal_m2_fdm_plan(nz);
            let mut fdm_workflow =
                crate::fdm::cpu::spin_transport::FdmSpinTransportWorkflow::from_plan(&fdm_plan)
                    .expect("FDM reciprocal M2 common-limit workflow construction")
                    .expect("FDM reciprocal M2 common-limit workflow");
            let fdm_evaluation = fdm_workflow
                .evaluate_stage(&fdm_plan.initial_magnetization, 0.0)
                .expect("FDM reciprocal M2 common-limit solve");
            let fdm_module = &fdm_evaluation.modules[0];

            let fem_mesh = common_reciprocal_m2_fem_mesh(nz);
            let fem_request = NativeFemSteadyTransportRequest {
                mesh: fem_mesh.clone(),
                execution: NativeFemSteadyTransportExecution::CpuDouble,
                interface: NativeFemSteadyTransportInterface::TransparentConformingH1,
                gauge: NativeFemSteadyTransportGauge::BoundaryReference,
                constitutive_model: NativeFemSteadyTransportConstitutiveModel::ReciprocalM2,
                constitutive_version: M2_CONSTITUTIVE_VERSION.into(),
                operator_version: M2_OPERATOR_VERSION.into(),
                physical_residual_version: PHYSICAL_RESIDUAL_VERSION.into(),
                charge_conductivity_spm_per_element: vec![SIGMA_SPM; fem_mesh.cell_count()],
                magnetization: vec![[0.0, 0.0, 1.0]; fem_mesh.nodes.len()],
                sigma_s_spm: SIGMA_SPIN_SPM,
                sigma_parallel_spm: Some(SIGMA_PARALLEL_SPM),
                sigma_perpendicular_spm: Some(SIGMA_PERPENDICULAR_SPM),
                sigma_ahe_spm: Some(0.0),
                polarization_p: POLARIZATION,
                theta_sh: 0.0,
                lambda_sf_m: LAMBDA_SF_M,
                lambda_j_m: None,
                lambda_phi_m: None,
                gamma_e_per_ts: 1.760_859_630_23e11,
                saturation_magnetization_apm: 8.0e5,
                relative_tolerance: 1.0e-11,
                absolute_tolerance: 0.0,
                maximum_iterations: 2_000,
                charge_dirichlet: vec![(1, 1.0), (2, 0.0)],
                spin_dirichlet: vec![(1, [0.0, 0.0, SPIN_Z_MIN_V]), (2, [0.0, 0.0, 0.0])],
            };
            let fem_result = solve_native_fem_steady_transport(&fem_request)
                .expect("FEM reciprocal M2 common-limit solve");

            let plane_average = |values: &[[f64; 3]], plane: usize, component: usize| -> f64 {
                let start = plane * 4;
                values[start..start + 4]
                    .iter()
                    .map(|value| value[component])
                    .sum::<f64>()
                    / 4.0
            };
            let scalar_plane_average = |values: &[f64], plane: usize| -> f64 {
                let start = plane * 4;
                values[start..start + 4].iter().sum::<f64>() / 4.0
            };

            assert!(
                fdm_module.telemetry.spin_scaled_residual < 1.0e-10,
                "FDM reciprocal M2 spin residual is too large at Nz={nz}: {}",
                fdm_module.telemetry.spin_scaled_residual
            );
            assert!(
                fdm_module
                    .telemetry
                    .charge_balance_relative
                    .unwrap_or(f64::INFINITY)
                    < 1.0e-10,
                "FDM reciprocal M2 charge balance is too large at Nz={nz}: {:?}",
                fdm_module.telemetry.charge_balance_relative
            );
            assert!(
                fem_result.charge_relative_residual < 1.0e-10
                    && fem_result.spin_relative_residual < 1.0e-10,
                "FEM reciprocal M2 residual is too large at Nz={nz}: charge={}, spin={}",
                fem_result.charge_relative_residual,
                fem_result.spin_relative_residual
            );

            let mut max_potential_difference: f64 = 0.0;
            let mut max_spin_difference: f64 = 0.0;
            for z in 0..nz {
                let fem_potential = 0.5
                    * (scalar_plane_average(&fem_result.electric_potential_v, z)
                        + scalar_plane_average(&fem_result.electric_potential_v, z + 1));
                let fem_spin = 0.5
                    * (plane_average(&fem_result.spin_potential_xyz_v, z, 2)
                        + plane_average(&fem_result.spin_potential_xyz_v, z + 1, 2));
                max_potential_difference = max_potential_difference
                    .max((fdm_module.potential_volts[z] - fem_potential).abs());
                max_spin_difference = max_spin_difference
                    .max((fdm_module.spin_potential_volts[z][2] - fem_spin).abs());
            }
            eprintln!(
                "M2 reciprocal common SI Nz={nz}: potential={max_potential_difference:e}, spin={max_spin_difference:e}"
            );
            resolution_errors.push((nz, max_potential_difference, max_spin_difference));
        }

        for pair in resolution_errors.windows(2) {
            assert!(
                pair[1].1 < pair[0].1 && pair[1].2 < pair[0].2,
                "reciprocal M2 FDMâ†”FEM profiles must converge under Nz refinement: coarse={:?}, fine={:?}",
                pair[0],
                pair[1]
            );
        }
        assert!(
            resolution_errors.last().unwrap().1 < 1.0e-2
                && resolution_errors.last().unwrap().2 < 1.0e-2,
            "reciprocal M2 FDMâ†”FEM common-limit envelope is too large at fine Nz: {:?}",
            resolution_errors.last().unwrap()
        );
    }

    #[test]
    fn reciprocal_m2_3d_she_ishe_common_limit_matches_fdm_and_fem_profiles() {
        if !crate::native_fem::is_cpu_available() {
            eprintln!(
                "skipping reciprocal M2 3-D SHE/iSHE FDMâ†”FEM test: native FEM CPU unavailable"
            );
            return;
        }

        const SIGMA_SPM: f64 = 4.0;
        const SIGMA_SPIN_SPM: f64 = 5.0;
        const SIGMA_PARALLEL_SPM: f64 = 6.0;
        const SIGMA_PERPENDICULAR_SPM: f64 = 3.0;
        const SIGMA_AHE_SPM: f64 = 0.2;
        const POLARIZATION: f64 = 0.25;
        const THETA_SH: f64 = 0.1;
        const LAMBDA_SF_M: f64 = 0.3;
        let mut cross_errors = Vec::new();

        for (nxy, nz) in [(2usize, 4usize), (4, 8), (8, 16)] {
            let fdm_plan = common_reciprocal_m2_3d_fdm_plan(nxy, nz);
            let mut fdm_workflow =
                crate::fdm::cpu::spin_transport::FdmSpinTransportWorkflow::from_plan(&fdm_plan)
                    .expect("FDM reciprocal M2 3-D workflow construction")
                    .expect("FDM reciprocal M2 3-D workflow");
            let fdm_evaluation = fdm_workflow
                .evaluate_stage(&fdm_plan.initial_magnetization, 0.0)
                .expect("FDM reciprocal M2 3-D solve");
            let fdm_module = &fdm_evaluation.modules[0];

            let fem_mesh = common_reciprocal_m2_3d_fem_mesh(nxy, nz);
            let fem_request = NativeFemSteadyTransportRequest {
                mesh: fem_mesh.clone(),
                execution: NativeFemSteadyTransportExecution::CpuDouble,
                interface: NativeFemSteadyTransportInterface::TransparentConformingH1,
                gauge: NativeFemSteadyTransportGauge::BoundaryReference,
                constitutive_model: NativeFemSteadyTransportConstitutiveModel::ReciprocalM2,
                constitutive_version: M2_CONSTITUTIVE_VERSION.into(),
                operator_version: M2_OPERATOR_VERSION.into(),
                physical_residual_version: PHYSICAL_RESIDUAL_VERSION.into(),
                charge_conductivity_spm_per_element: vec![SIGMA_SPM; fem_mesh.cell_count()],
                magnetization: vec![[1.0, 0.0, 0.0]; fem_mesh.nodes.len()],
                sigma_s_spm: SIGMA_SPIN_SPM,
                sigma_parallel_spm: Some(SIGMA_PARALLEL_SPM),
                sigma_perpendicular_spm: Some(SIGMA_PERPENDICULAR_SPM),
                sigma_ahe_spm: Some(SIGMA_AHE_SPM),
                polarization_p: POLARIZATION,
                theta_sh: THETA_SH,
                lambda_sf_m: LAMBDA_SF_M,
                lambda_j_m: None,
                lambda_phi_m: None,
                gamma_e_per_ts: 1.760_859_630_23e11,
                saturation_magnetization_apm: 8.0e5,
                relative_tolerance: 1.0e-10,
                absolute_tolerance: 0.0,
                maximum_iterations: 2_000,
                charge_dirichlet: vec![(1, 1.0), (2, 0.0)],
                spin_dirichlet: vec![(1, [0.0, 0.0, 0.2]), (2, [0.0, 0.0, 0.0])],
            };
            let fem_result = solve_native_fem_steady_transport(&fem_request)
                .expect("FEM reciprocal M2 3-D solve");

            let cells_per_plane = nxy * nxy;
            let nodes_per_plane = (nxy + 1) * (nxy + 1);
            let fdm_plane_average = |values: &[f64], plane: usize| -> f64 {
                let start = plane * cells_per_plane;
                values[start..start + cells_per_plane].iter().sum::<f64>() / cells_per_plane as f64
            };
            let fdm_spin_plane_average = |plane: usize, component: usize| -> f64 {
                let start = plane * cells_per_plane;
                fdm_module.spin_potential_volts[start..start + cells_per_plane]
                    .iter()
                    .map(|value| value[component])
                    .sum::<f64>()
                    / cells_per_plane as f64
            };
            let fem_plane_average = |values: &[f64], plane: usize| -> f64 {
                let start = plane * nodes_per_plane;
                let weighted_sum = (0..=nxy)
                    .flat_map(|y| (0..=nxy).map(move |x| (x, y)))
                    .map(|(x, y)| {
                        let weight_x = if x == 0 || x == nxy { 1.0 } else { 2.0 };
                        let weight_y = if y == 0 || y == nxy { 1.0 } else { 2.0 };
                        weight_x * weight_y * values[start + y * (nxy + 1) + x]
                    })
                    .sum::<f64>();
                weighted_sum / (4.0 * nxy as f64 * nxy as f64)
            };
            let fem_spin_plane_average = |plane: usize, component: usize| -> f64 {
                let start = plane * nodes_per_plane;
                let weighted_sum = (0..=nxy)
                    .flat_map(|y| (0..=nxy).map(move |x| (x, y)))
                    .map(|(x, y)| {
                        let weight_x = if x == 0 || x == nxy { 1.0 } else { 2.0 };
                        let weight_y = if y == 0 || y == nxy { 1.0 } else { 2.0 };
                        weight_x
                            * weight_y
                            * fem_result.spin_potential_xyz_v[start + y * (nxy + 1) + x][component]
                    })
                    .sum::<f64>();
                weighted_sum / (4.0 * nxy as f64 * nxy as f64)
            };

            assert!(
                fdm_module.telemetry.spin_scaled_residual < 1.0e-9,
                "FDM reciprocal M2 3-D spin residual is too large at nxy={nxy}, Nz={nz}: {}",
                fdm_module.telemetry.spin_scaled_residual
            );
            assert!(
                fdm_module
                    .telemetry
                    .charge_balance_relative
                    .unwrap_or(f64::INFINITY)
                    < 1.0e-9,
                "FDM reciprocal M2 3-D charge balance is too large at nxy={nxy}, Nz={nz}: {:?}",
                fdm_module.telemetry.charge_balance_relative
            );
            assert!(
                fem_result.charge_relative_residual < 1.0e-9
                    && fem_result.spin_relative_residual < 1.0e-9,
                "FEM reciprocal M2 3-D residual is too large at nxy={nxy}, Nz={nz}: charge={}, spin={}",
                fem_result.charge_relative_residual,
                fem_result.spin_relative_residual
            );

            let mut max_potential_difference: f64 = 0.0;
            let mut max_spin_difference: f64 = 0.0;
            for z in 0..nz {
                let fem_potential = 0.5
                    * (fem_plane_average(&fem_result.electric_potential_v, z)
                        + fem_plane_average(&fem_result.electric_potential_v, z + 1));
                max_potential_difference = max_potential_difference
                    .max((fdm_plane_average(&fdm_module.potential_volts, z) - fem_potential).abs());
                for component in 0..3 {
                    let fem_spin = 0.5
                        * (fem_spin_plane_average(z, component)
                            + fem_spin_plane_average(z + 1, component));
                    max_spin_difference = max_spin_difference
                        .max((fdm_spin_plane_average(z, component) - fem_spin).abs());
                }
            }
            eprintln!(
                "M2 reciprocal 3-D SHE/iSHE nxy={nxy}, Nz={nz}: potential={max_potential_difference:e}, spin={max_spin_difference:e}"
            );
            cross_errors.push((nxy, max_potential_difference, max_spin_difference));

            let transverse_spin = fdm_module
                .spin_potential_volts
                .iter()
                .map(|value| value[0].abs().max(value[1].abs()))
                .fold(0.0, f64::max);
            assert!(
                transverse_spin > 1.0e-8,
                "3-D reciprocal SHE/iSHE fixture did not produce a transverse spin response"
            );
        }

        for pair in cross_errors.windows(2) {
            assert!(
                pair[1].2 < pair[0].2,
                "3-D reciprocal M2 FDMâ†”FEM spin profiles must converge under h refinement: coarse={pair:?}"
            );
        }
        let fine = cross_errors.last().expect("3-D cross-backend sweep result");
        assert!(
            fine.1 < cross_errors[0].1 && fine.1 < cross_errors[1].1,
            "3-D reciprocal M2 charge profile did not reach a lower fine-grid cross-backend error: {cross_errors:?}"
        );
        assert!(
            fine.1 < 1.0e-3 && fine.2 < 5.0e-2,
            "3-D reciprocal M2 FDMâ†”FEM common-limit envelope is too large: {fine:?}"
        );
    }

    #[test]
    fn direct_she_common_si_limit_matches_fdm_and_fem_reference_profiles() {
        if !crate::native_fem::is_cpu_available() {
            eprintln!(
                "skipping M1 direct-SHE FDMâ†”FEM common-limit test: native FEM CPU unavailable"
            );
            return;
        }

        const LENGTH_M: f64 = 1.0;
        const SIGMA_SPM: f64 = 3.0;
        const SIGMA_SPIN_SPM: f64 = 2.0;
        const THETA_SH: f64 = 0.1;
        const LAMBDA_SF_M: f64 = 0.2;
        const ELECTRIC_FIELD_V_PER_M: f64 = 1.0;

        let amplitude = 2.0 * THETA_SH * SIGMA_SPM * ELECTRIC_FIELD_V_PER_M * LAMBDA_SF_M
            / (SIGMA_SPIN_SPM * (0.5 * LENGTH_M / LAMBDA_SF_M).cosh());
        let mut resolution_errors = Vec::new();
        for nz in [8usize, 16, 32] {
            let fdm_plan = common_direct_she_fdm_plan(nz);
            let mut fdm_workflow =
                crate::fdm::cpu::spin_transport::FdmSpinTransportWorkflow::from_plan(&fdm_plan)
                    .expect("FDM common-limit workflow construction")
                    .expect("FDM common-limit workflow");
            let fdm_evaluation = fdm_workflow
                .evaluate_stage(&fdm_plan.initial_magnetization, 0.0)
                .expect("FDM direct-SHE common-limit solve");
            let fdm_module = &fdm_evaluation.modules[0];

            let fem_mesh = common_direct_she_fem_mesh(nz);
            let fem_request = NativeFemSteadyTransportRequest {
                mesh: fem_mesh.clone(),
                execution: NativeFemSteadyTransportExecution::CpuDouble,
                interface: NativeFemSteadyTransportInterface::TransparentConformingH1,
                gauge: NativeFemSteadyTransportGauge::BoundaryReference,
                constitutive_model: NativeFemSteadyTransportConstitutiveModel::OneWay,
                constitutive_version: CONSTITUTIVE_VERSION.into(),
                operator_version: OPERATOR_VERSION.into(),
                physical_residual_version: PHYSICAL_RESIDUAL_VERSION.into(),
                charge_conductivity_spm_per_element: vec![SIGMA_SPM; fem_mesh.cell_count()],
                magnetization: vec![[0.0, 0.0, 1.0]; fem_mesh.nodes.len()],
                sigma_s_spm: SIGMA_SPIN_SPM,
                sigma_parallel_spm: None,
                sigma_perpendicular_spm: None,
                sigma_ahe_spm: None,
                polarization_p: 0.0,
                theta_sh: THETA_SH,
                lambda_sf_m: LAMBDA_SF_M,
                lambda_j_m: None,
                lambda_phi_m: None,
                gamma_e_per_ts: 1.760_859_630_23e11,
                saturation_magnetization_apm: 8.0e5,
                relative_tolerance: 1.0e-11,
                absolute_tolerance: 0.0,
                maximum_iterations: 2000,
                charge_dirichlet: vec![(1, 0.5), (2, -0.5)],
                spin_dirichlet: vec![],
            };
            let fem_result = solve_native_fem_steady_transport(&fem_request)
                .expect("FEM direct-SHE common-limit solve");

            let plane_nodes = 4usize;
            let fem_plane_average = |plane: usize| -> f64 {
                let start = plane * plane_nodes;
                fem_result.spin_potential_xyz_v[start..start + plane_nodes]
                    .iter()
                    .map(|value| value[1])
                    .sum::<f64>()
                    / plane_nodes as f64
            };

            assert!(
                (fem_result.current_density_volume_average_apm2[0]
                    - SIGMA_SPM * ELECTRIC_FIELD_V_PER_M)
                    .abs()
                    < 1.0e-9,
                "FEM common-limit charge current has wrong SI value at Nz={nz}: {:?}",
                fem_result.current_density_volume_average_apm2
            );
            assert!(
                fdm_module.telemetry.spin_scaled_residual < 1.0e-10,
                "FDM common-limit spin residual is too large at Nz={nz}: {}",
                fdm_module.telemetry.spin_scaled_residual
            );
            assert!(
                fem_result.spin_relative_residual < 1.0e-10,
                "FEM common-limit spin residual is too large at Nz={nz}: {}",
                fem_result.spin_relative_residual
            );

            let mut max_relative_profile_difference: f64 = 0.0;
            let mut max_fdm_oracle_error: f64 = 0.0;
            let mut max_fem_oracle_error: f64 = 0.0;
            let dz = LENGTH_M / nz as f64;
            for z in 0..nz {
                let coordinate = (z as f64 + 0.5) * dz - 0.5 * LENGTH_M;
                let expected = amplitude * (coordinate / LAMBDA_SF_M).sinh();
                let fdm_value = fdm_module.spin_potential_volts[z][1];
                let fem_value = 0.5 * (fem_plane_average(z) + fem_plane_average(z + 1));
                max_fdm_oracle_error = max_fdm_oracle_error.max((fdm_value - expected).abs());
                max_fem_oracle_error = max_fem_oracle_error.max((fem_value - expected).abs());
                let scale = expected
                    .abs()
                    .max(fdm_value.abs())
                    .max(fem_value.abs())
                    .max(1.0e-12);
                max_relative_profile_difference =
                    max_relative_profile_difference.max((fdm_value - fem_value).abs() / scale);
            }

            assert!(
                max_fdm_oracle_error < 2.0e-3 && max_fem_oracle_error < 2.0e-3,
                "common direct-SHE profiles miss the shared sinh oracle at Nz={nz}: FDM={max_fdm_oracle_error:e}, FEM={max_fem_oracle_error:e}"
            );
            assert!(
                max_relative_profile_difference < 5.0e-2,
                "FDM and FEM direct-SHE profiles differ beyond the common-limit envelope at Nz={nz}: {max_relative_profile_difference:e}"
            );
            assert!(
                fdm_module.spin_potential_volts[nz - 1][1] > 0.0 && fem_plane_average(nz) > 0.0,
                "common direct-SHE sign convention is not positive at the upper z face for Nz={nz}"
            );
            eprintln!(
                "M1 direct-SHE Nz={nz}: FDM oracle={max_fdm_oracle_error:e}, FEM oracle={max_fem_oracle_error:e}, cross={max_relative_profile_difference:e}"
            );
            resolution_errors.push((nz, max_fdm_oracle_error, max_fem_oracle_error));
        }

        for pair in resolution_errors.windows(2) {
            assert!(
                pair[1].1 < pair[0].1 && pair[1].2 < pair[0].2,
                "M1 direct-SHE profiles must converge under Nz refinement: coarse={:?}, fine={:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    #[cfg(feature = "fem-gpu")]
    fn native_m2_solver_publishes_reciprocal_diagnostics() {
        if !crate::native_fem::is_cpu_available() {
            eprintln!("skipping native FEM M2 runtime test: CPU MFEM stack unavailable");
            return;
        }
        let mut m2 = request();
        m2.constitutive_model = NativeFemSteadyTransportConstitutiveModel::ReciprocalM2;
        m2.constitutive_version = M2_CONSTITUTIVE_VERSION.into();
        m2.operator_version = M2_OPERATOR_VERSION.into();
        m2.sigma_parallel_spm = Some(4.0);
        m2.sigma_perpendicular_spm = Some(4.0);
        m2.sigma_ahe_spm = Some(0.0);
        m2.spin_dirichlet = vec![(1, [0.0, 0.0, 0.0])];
        let result =
            solve_native_fem_steady_transport(&m2).expect("native FEM M2 request should execute");
        assert_eq!(
            result.diagnostics["constitutive_model"],
            serde_json::json!("reciprocal_m2")
        );
        assert_eq!(result.constitutive_version, M2_CONSTITUTIVE_VERSION);
        assert_eq!(result.operator_version, M2_OPERATOR_VERSION);
    }

    #[test]
    fn preflight_rejects_short_and_long_element_marker_vectors_before_ffi() {
        for markers in [vec![], vec![1, 1]] {
            let mut malformed = request();
            malformed.mesh.element_markers = markers;

            let error = preflight(&malformed)
                .expect_err("element marker count mismatch must fail before FFI");
            assert!(
                error.message.contains("element marker count"),
                "{}",
                error.message
            );
        }
    }

    #[test]
    fn preflight_rejects_gpu_and_mixing_before_native_call() {
        let mut gpu = request();
        gpu.execution = NativeFemSteadyTransportExecution::GpuDouble;
        assert!(preflight(&gpu)
            .unwrap_err()
            .message
            .contains("before provenance"));

        let mut mixing = request();
        mixing.interface = NativeFemSteadyTransportInterface::MixingBrokenH1;
        assert!(preflight(&mixing)
            .unwrap_err()
            .message
            .contains("broken-H1"));
    }

    #[test]
    fn flatten_preserves_row_major_mesh_and_qia_input_order() {
        let flat = flatten(&request());
        assert_eq!(
            flat.mesh.nodes_xyz,
            vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]
        );
        assert_eq!(flat.mesh.cell_types, vec![ffi::FULLMAG_FEM_CELL_TET4]);
        assert_eq!(
            flat.magnetization,
            vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]
        );
    }

    #[test]
    fn canonical_descriptor_materializes_exact_solver_policy_and_provenance() {
        let fixture = request();
        let resolved = resolved_plan();
        let mapped = materialize_native_fem_steady_transport_request(
            &fixture.mesh,
            &fixture.magnetization,
            &resolved,
        )
        .expect("canonical native request");
        assert_eq!(mapped.charge_conductivity_spm_per_element, [4.0]);
        assert_eq!(mapped.relative_tolerance, 1.0e-10);
        assert_eq!(mapped.maximum_iterations, 500);
        assert_eq!(mapped.charge_dirichlet, [(1, 1.0)]);
        let provenance = transport_provenance(&resolved).expect("transport provenance");
        assert_eq!(provenance.requested_discretization, "auto");
        assert_eq!(provenance.requested_device, "auto");
        assert_eq!(provenance.resolved_discretization, "fem");
        assert_eq!(provenance.resolved_device, "cpu");
        assert_eq!(provenance.resolved_execution_mode, "strict");
        assert_eq!(provenance.runtime_family, "fullmag_fem");
        assert_eq!(provenance.runtime_id, "fullmag_fem_managed");
        assert_eq!(provenance.engine_id, "fem_cpu_native");
        assert_eq!(provenance.charge_solver_engine, "cg");
        assert_eq!(provenance.spin_solver_engine, "gmres");
        assert_eq!(provenance.capability_status, "reference_executable");
        assert_eq!(provenance.implementation_state, "executable");
        assert_eq!(provenance.validation_state, "algebra_validated");
        assert_eq!(
            provenance.validation_scope,
            "fem_cpu_double_conforming_h1_p1_transparent_m1"
        );
        assert_eq!(
            provenance.inserted_default_boundaries,
            ["all_unassigned_external_surfaces"]
        );
        assert!(provenance.fallback.is_none());
        assert!(provenance.degradation.is_none());
        assert!(provenance.oersted_source_kind.is_none());
        assert!(provenance.oersted_source_current_sha256.is_none());
        assert!(provenance.oersted_mesh_source_sha256.is_none());
        assert!(provenance.oersted_field_sha256.is_none());
        assert_eq!(provenance.stage_coupling, "none");
    }

    #[test]
    fn canonical_m2_descriptor_materializes_reciprocal_ffi_request() {
        let fixture = request();
        let resolved = resolved_m2_plan();
        let mapped = materialize_native_fem_steady_transport_request(
            &fixture.mesh,
            &fixture.magnetization,
            &resolved,
        )
        .expect("canonical native M2 request");
        assert_eq!(
            mapped.constitutive_model,
            NativeFemSteadyTransportConstitutiveModel::ReciprocalM2
        );
        assert_eq!(mapped.constitutive_version, M2_CONSTITUTIVE_VERSION);
        assert_eq!(mapped.operator_version, M2_OPERATOR_VERSION);
        assert_eq!(mapped.sigma_parallel_spm, Some(4.4));
        assert_eq!(mapped.sigma_perpendicular_spm, Some(4.0));
        assert_eq!(mapped.sigma_ahe_spm, Some(0.2));
        preflight(&mapped).expect("bounded M2 request preflight");
    }

    #[test]
    fn canonical_current_source_duplicates_and_mutations_fail_preflight() {
        let resolved = resolved_plan();
        let descriptor = resolved.fem_cpu_double.as_ref().unwrap();
        let source = fullmag_ir::CurrentModuleIR::CurrentTransport {
            name: resolved.current_source_id.clone(),
            model: fullmag_ir::CurrentTransportModelIR::OhmicPoisson,
            current_density: None,
            solve_region: None,
            conductivity_s_per_m: None,
            coupling: TransportCouplingIR::OneWay,
            time_envelope: None,
            definition: Some(descriptor.charge_definition.clone()),
        };
        descriptor::validate_bound_current_source_modules(
            &[source.clone(), source.clone()],
            &resolved,
        )
        .expect_err("duplicate canonical source must fail before native execution");

        let mut mutated = source;
        let fullmag_ir::CurrentModuleIR::CurrentTransport {
            definition: Some(definition),
            ..
        } = &mut mutated
        else {
            unreachable!()
        };
        definition.solver.linear.max_iterations += 1;
        descriptor::validate_bound_current_source_modules(&[mutated], &resolved)
            .expect_err("mutated canonical source must fail before native execution");
    }

    #[test]
    fn multiple_transport_modules_fail_before_native_execution() {
        let mut plan = crate::dispatch::test_tiny_fem_plan();
        let first = resolved_plan();
        let mut second = first.clone();
        second.module_id = "spin-2".into();
        second.current_source_id = "charge-2".into();
        let source = |resolved: &ResolvedSpinTransportPlanIR| {
            let descriptor = resolved.fem_cpu_double.as_ref().expect("FEM descriptor");
            fullmag_ir::CurrentModuleIR::CurrentTransport {
                name: resolved.current_source_id.clone(),
                model: fullmag_ir::CurrentTransportModelIR::OhmicPoisson,
                current_density: None,
                solve_region: None,
                conductivity_s_per_m: None,
                coupling: TransportCouplingIR::OneWay,
                time_envelope: None,
                definition: Some(descriptor.charge_definition.clone()),
            }
        };
        plan.current_modules = vec![source(&first), source(&second)];
        plan.spin_transport_plans = vec![first, second];

        let error = match descriptor::preflight_transport_plans(&plan) {
            Ok(_) => panic!("quantity-scoped M1 publication must reject multiple modules"),
            Err(error) => error,
        };
        assert!(
            error.message.contains("exactly one module"),
            "{}",
            error.message
        );
    }

    #[test]
    fn contradictory_resolved_descriptor_fails_before_native_call() {
        let fixture = request();
        let mut resolved = resolved_plan();
        resolved
            .fem_cpu_double
            .as_mut()
            .expect("FEM descriptor")
            .stage_coupling = "llg_stage".into();
        let error = materialize_native_fem_steady_transport_request(
            &fixture.mesh,
            &fixture.magnetization,
            &resolved,
        )
        .expect_err("unproven stage coupling must fail closed");
        assert!(error.message.contains("contradictory resolved descriptor"));
    }

    #[test]
    fn resolved_descriptor_mesh_masks_and_boundary_attributes_fail_closed() {
        assert_descriptor_contradiction("charge mask must cover the native mesh", |plan| {
            plan.fem_cpu_double
                .as_mut()
                .unwrap()
                .charge_domain
                .element_mask[0] = false;
        });
        assert_descriptor_contradiction("spin mask must match the native mesh", |plan| {
            plan.fem_cpu_double
                .as_mut()
                .unwrap()
                .spin_domain
                .element_mask
                .clear();
        });
        assert_descriptor_contradiction("conductivity must match the native mesh", |plan| {
            plan.fem_cpu_double
                .as_mut()
                .unwrap()
                .charge_conductivity_spm_per_element
                .push(4.0);
        });
        assert_descriptor_contradiction(
            "boundary attributes must exist on the native mesh",
            |plan| {
                plan.fem_cpu_double.as_mut().unwrap().charge_dirichlet = vec![(99, 1.0)];
            },
        );
        assert_descriptor_contradiction("torque target must select native mesh elements", |plan| {
            let descriptor = plan.fem_cpu_double.as_mut().unwrap();
            descriptor.torque_target = Some(fullmag_ir::ResolvedFemTorqueTargetIR {
                torque_module_id: "torque".into(),
                target: descriptor.charge_domain.regions[0].clone(),
                element_mask: vec![false],
                formula_version: "drift_diffusion.fullmag.v1".into(),
            });
        });
    }

    fn assert_descriptor_contradiction(
        label: &str,
        mutate: impl FnOnce(&mut ResolvedSpinTransportPlanIR),
    ) {
        let fixture = request();
        let mut resolved = resolved_plan();
        mutate(&mut resolved);
        let error = materialize_native_fem_steady_transport_request(
            &fixture.mesh,
            &fixture.magnetization,
            &resolved,
        )
        .unwrap_err();
        assert!(
            error.message.contains("contradictory resolved descriptor"),
            "{label}: {}",
            error.message
        );
    }

    #[test]
    fn resolved_descriptor_mutations_fail_closed_by_contradiction_class() {
        assert_descriptor_contradiction("reciprocal descriptor/coupling", |plan| {
            plan.resolved_coupling = TransportCouplingIR::Bidirectional;
        });
        assert_descriptor_contradiction("top level constitutive version", |plan| {
            plan.constitutive_version = "transport_constitutive.reciprocal.fullmag.v1".into();
        });
        assert_descriptor_contradiction("embedded spin operator version", |plan| {
            plan.fem_cpu_double
                .as_mut()
                .unwrap()
                .spin_solver
                .operator_version = "other".into();
        });
        assert_descriptor_contradiction("embedded spin residual version", |plan| {
            plan.fem_cpu_double
                .as_mut()
                .unwrap()
                .spin_solver
                .physical_residual_version = "other".into();
        });
        assert_descriptor_contradiction("interface law", |plan| {
            plan.fem_cpu_double.as_mut().unwrap().interface_law = "mixing".into();
        });
        assert_descriptor_contradiction("incompatible shared solver policy", |plan| {
            plan.fem_cpu_double
                .as_mut()
                .unwrap()
                .charge_solver
                .linear
                .max_iterations = 1;
        });
        assert_descriptor_contradiction("execution mode", |plan| {
            plan.requested_execution.execution_mode = ExecutionMode::Extended;
        });
    }

    #[test]
    fn native_result_publishes_canonical_transport_quantity_fields() {
        let resolved = resolved_plan();
        let result = NativeFemSteadyTransportResult {
            electric_potential_v: vec![1.0, 2.0],
            charge_current_density_xyz_apm2: vec![[3.0, 4.0, 5.0]; 2],
            spin_potential_xyz_v: vec![[6.0, 7.0, 8.0]; 2],
            spin_current_tensor_row_major_qia_apm2: vec![[9.0; 9]; 2],
            torque_xyz_per_s: vec![[10.0, 11.0, 12.0]; 2],
            charge_iterations: 1,
            charge_relative_residual: 0.0,
            net_boundary_current_a: 0.0,
            current_density_volume_average_apm2: [0.0; 3],
            spin_iterations: 1,
            spin_relative_residual: 0.0,
            boundary_spin_flux_a: [0.0; 3],
            reaction_integral_a: [0.0; 3],
            angular_momentum_balance_apm2: [0.0; 3],
            torque_volume_average_per_s: [0.0; 3],
            torque_l2_per_s: 0.0,
            diagnostics: serde_json::json!({}),
            constitutive_version: CONSTITUTIVE_VERSION.into(),
            operator_version: OPERATOR_VERSION.into(),
            physical_residual_version: PHYSICAL_RESIDUAL_VERSION.into(),
            resolved_execution: "fem_cpu_double".into(),
            resolved_interface: "transparent_conforming_h1".into(),
        };

        let fields = transport_field_snapshots(&resolved, &result, 1).expect("quantity fields");
        assert_eq!(
            fields
                .iter()
                .map(|field| field.name.as_str())
                .collect::<Vec<_>>(),
            [
                "V_electric",
                "J_charge",
                "spin_potential",
                "spin_current_tensor",
                "torque_stt",
            ]
        );
        assert_eq!(fields[0].component_count, 1);
        assert_eq!(fields[1].component_count, 3);
        assert_eq!(fields[3].component_count, 9);
        assert_eq!(fields[3].component_order, "row_major_Q_ia");
        assert!(fields.iter().all(|field| field.location == "node"));
        assert_eq!(
            fields
                .iter()
                .map(|field| field.revision)
                .collect::<Vec<_>>(),
            [1, 2, 3, 4, 5]
        );
        assert!(fields
            .iter()
            .all(|field| field.scope == "transport_module:spin:full_solve_domain"));
    }

    #[test]
    fn solved_current_midpoint_biot_savart_is_finite_and_reverses_with_current() {
        let mesh = MeshIR::from_legacy_tet4(
            "tet".into(),
            vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            vec![[0, 1, 2, 3]],
            vec![1],
            vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
            vec![1, 1, 1, 1],
            vec![],
            vec![],
            HashMap::new(),
        );
        let current = vec![[1.0, 0.0, 0.0]; 4];
        let field = solved_current_midpoint_biot_savart_field(&mesh, &[true], &current)
            .expect("tet4 midpoint field");
        assert_eq!(field.len(), 12);
        assert!(field.iter().all(|value| value.is_finite()));
        assert!(field[7].abs() > 0.0);

        let reversed = solved_current_midpoint_biot_savart_field(
            &mesh,
            &[true],
            &current
                .iter()
                .map(|value| [-value[0], -value[1], -value[2]])
                .collect::<Vec<_>>(),
        )
        .expect("reversed tet4 midpoint field");
        for (left, right) in field.iter().zip(reversed) {
            assert!((left + right).abs() < 1.0e-14);
        }
    }

    #[test]
    fn solved_current_midpoint_biot_savart_parallel_and_magnetic_mask_match_unmasked() {
        // Construct > 64 nodes and > 4 tet4 elements so the rayon parallel branch executes.
        let mut nodes = Vec::new();
        let mut cells = Vec::new();
        let mut markers = Vec::new();
        let mut current = Vec::new();
        for k in 0..20 {
            let base = (k * 4) as u32;
            let x0 = k as f64 * 0.25;
            nodes.push([x0, 0.0, 0.0]);
            nodes.push([x0 + 0.2, 0.0, 0.0]);
            nodes.push([x0, 0.2, 0.0]);
            nodes.push([x0, 0.0, 0.2]);
            cells.push([base, base + 1, base + 2, base + 3]);
            markers.push(if k < 10 { 1 } else { 0 });
            for _ in 0..4 {
                current.push([1.0 + 0.1 * k as f64, -0.5, 0.25]);
            }
        }
        let mesh = MeshIR::from_legacy_tet4(
            "parallel_mask_tets".into(),
            nodes,
            cells,
            markers,
            vec![],
            vec![],
            vec![],
            vec![],
            HashMap::new(),
        );
        let source_mask = vec![true; 20];
        let full = solved_current_midpoint_biot_savart_field(&mesh, &source_mask, &current)
            .expect("parallel unmasked midpoint Biot-Savart");
        assert_eq!(full.len(), 80 * 3);
        assert!(full.iter().all(|v| v.is_finite()));
        assert!(full.iter().any(|v| v.abs() > 0.0));

        let node_mask: Vec<bool> = (0..80).map(|i| i < 40).collect();
        let masked = solved_current_midpoint_biot_savart_field_masked(
            &mesh,
            &source_mask,
            &current,
            Some(&node_mask),
        )
        .expect("parallel masked midpoint Biot-Savart");
        assert_eq!(masked.len(), full.len());
        for node_idx in 0..80 {
            for axis in 0..3 {
                let idx = node_idx * 3 + axis;
                if node_mask[node_idx] {
                    assert_eq!(masked[idx].to_bits(), full[idx].to_bits());
                } else {
                    assert_eq!(masked[idx], 0.0);
                }
            }
        }
    }

    #[test]
    fn moving_only_an_edge_changes_solver_and_transport_identities() {
        let mut transport = request();
        let (_, view) = external_lead_request_and_view();
        let identities = |req: &NativeFemSteadyTransportRequest| {
            (
                crate::artifacts::solver_mesh_signature(&req.mesh),
                sha256_mesh_source(&req.mesh, &[true]).unwrap(),
                rt0_solve_cache_key(
                    req,
                    &view,
                    NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature,
                    None,
                ).unwrap(),
            )
        };
        let linear = identities(&transport);
        transport.mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR {
            edges: vec![[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
            points_m: vec![
                [0.625, 0.0, 0.0],
                [0.0, 0.5, 0.0],
                [0.0, 0.0, 0.5],
                [0.5, 0.5, 0.0],
                [0.5, 0.0, 0.5],
                [0.0, 0.5, 0.5],
            ],
        });
        let curved = identities(&transport);
        transport.mesh.quadratic_geometry.as_mut().unwrap().points_m[0][0] = 0.6;
        let moved = identities(&transport);
        for other in [&linear, &moved] {
            assert_ne!(curved.0, other.0);
            assert_ne!(curved.1, other.1);
            assert_ne!(curved.2, other.2);
        }
        transport.mesh.quadratic_geometry = None;
        assert_eq!(identities(&transport), linear);
    }

    #[test]
    fn solved_current_oersted_identity_digests_are_stable_and_source_bound() {
        let mesh = request().mesh;
        let current = vec![[1.0, -2.0, 3.0]; 4];
        let field = vec![0.25, -0.5, 0.75, 1.0, 2.0, 3.0];
        let current_digest = sha256_vec3_slice(&current);
        let field_digest = sha256_f64_slice(&field);
        assert_eq!(current_digest, sha256_vec3_slice(&current));
        assert_eq!(field_digest, sha256_f64_slice(&field));
        assert!(current_digest.starts_with("sha256:"));
        assert!(field_digest.starts_with("sha256:"));

        let active_digest = sha256_mesh_source(&mesh, &[true]).expect("active mesh digest");
        let inactive_digest = sha256_mesh_source(&mesh, &[false]).expect("inactive mesh digest");
        assert_ne!(active_digest, inactive_digest);
    }

    fn unit_cube_parts(x_min: f64) -> (Vec<[f64; 3]>, Vec<[u32; 4]>, Vec<[u32; 3]>) {
        let x_max = x_min + 1.0;
        (
            vec![
                [x_min, 0.0, 0.0],
                [x_max, 0.0, 0.0],
                [x_max, 1.0, 0.0],
                [x_min, 1.0, 0.0],
                [x_min, 0.0, 1.0],
                [x_max, 0.0, 1.0],
                [x_max, 1.0, 1.0],
                [x_min, 1.0, 1.0],
            ],
            vec![
                [0, 1, 2, 6],
                [0, 2, 3, 6],
                [0, 3, 7, 6],
                [0, 7, 4, 6],
                [0, 4, 5, 6],
                [0, 5, 1, 6],
            ],
            vec![
                [0, 2, 1],
                [0, 3, 2],
                [4, 5, 6],
                [4, 6, 7],
                [0, 1, 5],
                [0, 5, 4],
                [3, 7, 6],
                [3, 6, 2],
                [0, 4, 7],
                [0, 7, 3],
                [1, 2, 6],
                [1, 6, 5],
            ],
        )
    }

    fn unit_cube_mesh(name: &str, x_min: f64, marker: u32) -> MeshIR {
        let (nodes, elements, boundary_faces) = unit_cube_parts(x_min);
        MeshIR::from_legacy_tet4(
            name.into(),
            nodes,
            elements,
            vec![marker; 6],
            boundary_faces,
            vec![marker; 12],
            vec![],
            vec![],
            HashMap::new(),
        )
    }

    fn external_lead_mesh() -> MeshIR {
        let (mut nodes, mut elements, mut boundary_faces) = unit_cube_parts(-1.0);
        let (right_nodes, right_elements, right_boundary_faces) = unit_cube_parts(1.0);
        let offset = nodes.len() as u32;
        nodes.extend(right_nodes);
        elements.extend(
            right_elements
                .into_iter()
                .map(|cell| cell.map(|node| node + offset)),
        );
        boundary_faces.extend(
            right_boundary_faces
                .into_iter()
                .map(|face| face.map(|node| node + offset)),
        );
        MeshIR::from_legacy_tet4(
            "external-leads".into(),
            nodes,
            elements,
            vec![1; 6].into_iter().chain(vec![2; 6]).collect(),
            boundary_faces,
            vec![1; 12].into_iter().chain(vec![2; 12]).collect(),
            vec![],
            vec![],
            HashMap::new(),
        )
    }

    pub(crate) fn external_lead_request_and_view() -> (
        NativeFemSteadyTransportRequest,
        fullmag_ir::ResolvedFemConservativeCurrentViewIR,
    ) {
        let mut transport = request();
        transport.mesh = unit_cube_mesh("device", 0.0, 1);
        transport.charge_conductivity_spm_per_element = vec![1.0; 6];
        transport.magnetization = vec![[0.0, 0.0, 1.0]; 8];
        let stable_vertex_ids = (1_u64..=8).collect::<Vec<_>>();
        let closure_faces = [[1, 5, 8], [1, 4, 8], [2, 3, 7], [2, 6, 7]];
        let mut boundary_faces = vec![
            [1, 2, 3],
            [1, 3, 4],
            [5, 6, 7],
            [5, 7, 8],
            [1, 2, 6],
            [1, 5, 6],
            [4, 7, 8],
            [3, 4, 7],
        ]
        .into_iter()
        .map(
            |face_vertex_ids| fullmag_ir::ConservativeCurrentBoundaryFaceIR {
                face_vertex_ids,
                role: fullmag_ir::ConservativeCurrentBoundaryRoleIR::InsulatingOuter,
                circuit_id: None,
            },
        )
        .collect::<Vec<_>>();
        boundary_faces.extend(closure_faces.into_iter().map(|face_vertex_ids| {
            fullmag_ir::ConservativeCurrentBoundaryFaceIR {
                face_vertex_ids,
                role: fullmag_ir::ConservativeCurrentBoundaryRoleIR::ClosureInterface,
                circuit_id: Some("external-lead-interface".into()),
            }
        }));
        let view = fullmag_ir::ResolvedFemConservativeCurrentViewIR {
            stable_vertex_ids,
            boundary_faces,
            identity: fullmag_ir::ConservativeCurrentIdentityIR {
                source_module_id: "charge".into(),
                source_state_revision: "state-1".into(),
                source_field_digest: "field-1".into(),
                conductivity_digest: "sigma-device-1".into(),
                mesh_revision: "mesh-1".into(),
                topology_revision: "topology-1".into(),
                geometry_digest: "geometry-1".into(),
                envelope_revision: "envelope-1".into(),
                envelope_digest: "envelope-digest-1".into(),
                evaluated_envelope_multiplier: 1.0,
                evaluation_time_s: 0.0,
                stage_identity: 1,
            },
            pins: fullmag_ir::ConservativeCurrentPinsIR {
                required_source_state_revision: "state-1".into(),
                required_source_field_digest: "field-1".into(),
                required_mesh_revision: "mesh-1".into(),
                required_topology_revision: "topology-1".into(),
            },
            closure: fullmag_ir::ConservativeCurrentClosureIR::ExternalLead {
                operator_version: "fem_closed_current_extension.v1".into(),
                revision: "lead-r1".into(),
                digest: "lead-digest-r1".into(),
                drive_id: "coupled-lead-drop".into(),
                outer_electrode_potential_drop_v: -1.0,
                lead_mesh: external_lead_mesh(),
                lead_conductivity_spm_per_element: vec![1.0; 12],
                lead_stable_vertex_ids: (101_u64..=108).chain(201_u64..=208).collect(),
                interface_pairs: vec![
                    ([1, 5, 8], [102, 106, 107]),
                    ([1, 4, 8], [102, 103, 107]),
                    ([2, 3, 7], [201, 204, 208]),
                    ([2, 6, 7], [201, 205, 208]),
                ],
                minus_outer_electrode_face_vertex_ids: vec![[101, 105, 108], [101, 104, 108]],
                plus_outer_electrode_face_vertex_ids: vec![[202, 203, 207], [202, 206, 207]],
                lead_conductivity_digest: "lead-conductivity-1".into(),
            },
            algebraic_relative_tolerance: 1.0e-10,
            physical_relative_gate: 1.0e-8,
            physical_absolute_gate_a: 1.0e-12,
            reference_mpi_gather_broadcast: false,
        };

        (transport, view)
    }

    pub(crate) fn external_lead_stage_plan() -> fullmag_ir::FemPlanIR {
        let (request, view) = external_lead_request_and_view();
        let mut resolved = resolved_plan();
        let descriptor = resolved
            .fem_cpu_double
            .as_mut()
            .expect("FEM CPU descriptor");
        descriptor.charge_definition.conservative_current_view = Some(view.clone());
        descriptor.charge_domain.element_mask = vec![true; request.mesh.cell_count()];
        descriptor.spin_domain.element_mask = vec![true; request.mesh.cell_count()];
        descriptor.charge_conductivity_spm_per_element =
            request.charge_conductivity_spm_per_element.clone();
        descriptor.stage_coupling = "fem_stage_oersted_callback.v1".into();
        descriptor.oersted_source_bound = true;
        descriptor.conservative_current_view = Some(view);
        let source = fullmag_ir::CurrentModuleIR::CurrentTransport {
            name: resolved.current_source_id.clone(),
            model: fullmag_ir::CurrentTransportModelIR::OhmicPoisson,
            current_density: None,
            solve_region: None,
            conductivity_s_per_m: None,
            coupling: TransportCouplingIR::OneWay,
            time_envelope: None,
            definition: Some(descriptor.charge_definition.clone()),
        };

        let mut plan = crate::dispatch::test_tiny_fem_plan();
        plan.mesh_name = request.mesh.mesh_name.clone();
        plan.mesh_source = None;
        plan.mesh = request.mesh;
        plan.initial_magnetization = request.magnetization;
        plan.material.saturation_magnetisation = request.saturation_magnetization_apm;
        plan.enable_exchange = false;
        plan.enable_demag = false;
        plan.external_field = None;
        plan.current_modules = vec![source];
        plan.spin_transport_plans = vec![resolved];
        plan.has_oersted_cylinder = false;
        plan.oersted_field_xyz = None;
        plan.oersted_realization = Some(fullmag_ir::OerstedRealization::BiotSavartMidpoint);
        plan.mfem_device_string = Some("cpu".into());
        plan
    }

    #[test]
    fn gpu_rk_source_requires_explicit_one_way_cpu_transport() {
        use crate::fem::engine::explicit_cpu_oersted_basis;
        let mut plan = external_lead_stage_plan();
        let source = &mut plan.spin_transport_plans[0];
        let descriptor = source.fem_cpu_double.as_mut().unwrap();
        descriptor.polarization_p = 0.0;
        descriptor.theta_sh = 0.0;

        source.requested_execution.device = ExecutionDevice::Cpu;
        assert!(explicit_cpu_oersted_basis(source));
        let mut provenance = transport_provenance(source).unwrap();
        provenance.record_fem_oersted_stage_execution("fem_cpu_native");
        assert_eq!(provenance.stage_coupling, "fem_stage_oersted_callback.v1");
        provenance.record_fem_oersted_stage_execution("fem_native_gpu");
        assert_eq!(provenance.stage_coupling, "fem_gpu_scaled_oersted_basis.v1");
        assert_eq!(provenance.resolved_device, "cpu");
        provenance.stage_coupling = "none".into();
        provenance.record_fem_oersted_stage_execution("fem_native_gpu");
        assert_eq!(provenance.stage_coupling, "none");
        source.requested_execution.device = ExecutionDevice::Auto;
        assert!(!explicit_cpu_oersted_basis(source));
        source.requested_execution.device = ExecutionDevice::Gpu;
        assert!(!explicit_cpu_oersted_basis(source));
        source.requested_execution.device = ExecutionDevice::Cpu;
        source.resolved_device = ExecutionDevice::Gpu;
        assert!(!explicit_cpu_oersted_basis(source));
        source.resolved_device = ExecutionDevice::Cpu;
        source.resolved_coupling = TransportCouplingIR::Bidirectional;
        assert!(!explicit_cpu_oersted_basis(source));
    }

    pub(crate) fn reciprocal_m2_oersted_stage_plan() -> fullmag_ir::FemPlanIR {
        let mut transport = request();
        transport.mesh.boundary_markers = vec![1, 3, 3, 2];
        transport.constitutive_model = NativeFemSteadyTransportConstitutiveModel::ReciprocalM2;
        transport.constitutive_version = M2_CONSTITUTIVE_VERSION.into();
        transport.operator_version = M2_OPERATOR_VERSION.into();
        transport.sigma_parallel_spm = Some(4.4);
        transport.sigma_perpendicular_spm = Some(4.0);
        transport.sigma_ahe_spm = Some(0.2);
        transport.charge_dirichlet = vec![(1, 0.0), (2, 1.0)];

        let mut resolved = resolved_m2_plan();
        let descriptor = resolved.fem_cpu_double.as_mut().expect("FEM M2 descriptor");
        descriptor.charge_domain.element_mask = vec![true];
        descriptor.spin_domain.element_mask = vec![true];
        descriptor.charge_conductivity_spm_per_element =
            transport.charge_conductivity_spm_per_element.clone();
        descriptor.charge_dirichlet = transport.charge_dirichlet.clone();
        descriptor.charge_definition.boundaries = vec![
            fullmag_ir::ChargeBoundaryIR::VoltageElectrode {
                id: "source".into(),
                surfaces: vec![],
                potential_v: 0.0,
            },
            fullmag_ir::ChargeBoundaryIR::VoltageElectrode {
                id: "drain".into(),
                surfaces: vec![],
                potential_v: 1.0,
            },
        ];
        descriptor.charge_definition.solver = descriptor.charge_solver.clone();
        descriptor.stage_coupling = "fem_stage_transport_oersted_callback.v1".into();
        descriptor.oersted_source_bound = true;
        descriptor.torque_target = Some(fullmag_ir::ResolvedFemTorqueTargetIR {
            torque_module_id: "m2-torque".into(),
            target: descriptor.charge_domain.regions[0].clone(),
            element_mask: vec![true],
            formula_version: "drift_diffusion.fullmag.v1".into(),
        });
        let source = fullmag_ir::CurrentModuleIR::CurrentTransport {
            name: resolved.current_source_id.clone(),
            model: fullmag_ir::CurrentTransportModelIR::MagnetoresistivePoisson,
            current_density: None,
            solve_region: None,
            conductivity_s_per_m: None,
            coupling: TransportCouplingIR::Bidirectional,
            time_envelope: None,
            definition: Some(descriptor.charge_definition.clone()),
        };

        let mut plan = crate::dispatch::test_tiny_fem_plan();
        plan.mesh_name = transport.mesh.mesh_name.clone();
        plan.mesh_source = None;
        plan.mesh = transport.mesh;
        plan.initial_magnetization = transport.magnetization;
        plan.material.saturation_magnetisation = transport.saturation_magnetization_apm;
        plan.enable_exchange = false;
        plan.enable_demag = false;
        plan.external_field = None;
        plan.current_modules = vec![source];
        plan.spin_transport_plans = vec![resolved];
        plan.has_oersted_cylinder = false;
        plan.oersted_field_xyz = None;
        plan.oersted_realization = Some(fullmag_ir::OerstedRealization::BiotSavartMidpoint);
        plan.mfem_device_string = Some("cpu".into());
        plan
    }

    #[test]
    fn charge_snapshot_consumer_rejects_inconsistent_combined_payload() {
        let (transport, view) = external_lead_request_and_view();
        let ConservativeCurrentClosureIR::ExternalLead {
            lead_mesh, lead_stable_vertex_ids, ..
        } = &view.closure else { panic!("external lead fixture required") };
        let ids = view.stable_vertex_ids.iter().chain(lead_stable_vertex_ids)
            .copied().collect::<Vec<_>>();
        let positions = transport.mesh.nodes.iter().chain(&lead_mesh.nodes)
            .copied().collect::<Vec<_>>();
        let digest = "ab".repeat(32);
        let accepted = NativeFemChargePotentialSnapshot {
            electric_potential_v: positions.iter().map(|point| -(point[0] + 1.0) / 3.0).collect(),
            stable_vertex_ids: ids.clone(),
            vertex_positions_xyz_m: positions.clone(),
            stable_vertex_id_version: "stable_mesh_vertex_u64.v1".into(),
            source_view_identity_digest: digest.clone(),
        };
        assert_eq!(accepted.electric_potential_v.len(), 24);
        validate_charge_potential_snapshot(&accepted, &ids, &positions, &digest).unwrap();
        for mutation in 0..10 {
            let mut invalid = accepted.clone();
            match mutation {
                0 => { invalid.electric_potential_v.pop(); }
                1 => invalid.stable_vertex_ids.swap(0, 1),
                2 => invalid.stable_vertex_ids[1] = invalid.stable_vertex_ids[0],
                3 => invalid.vertex_positions_xyz_m[0][0] += 1.0,
                4 => invalid.stable_vertex_id_version = "foreign.v1".into(),
                5 => invalid.source_view_identity_digest = "cd".repeat(32),
                6 => invalid.electric_potential_v[23] = f64::NAN,
                7 => invalid.vertex_positions_xyz_m[23][2] = f64::INFINITY,
                8 => { invalid.vertex_positions_xyz_m.pop(); }
                9 => { invalid.electric_potential_v.push(0.0); }
                _ => unreachable!(),
            }
            assert!(validate_charge_potential_snapshot(&invalid, &ids, &positions, &digest).is_err(),
                "mutation {mutation} accepted an inconsistent combined snapshot");
        }
        for invalid_digest in ["AB".repeat(32), format!("sha256:{digest}"), "".into()] {
            let mut invalid = accepted.clone();
            invalid.source_view_identity_digest = invalid_digest.clone();
            assert!(validate_charge_potential_snapshot(&invalid, &ids, &positions, &invalid_digest).is_err());
        }
    }

    #[test]
    fn external_lead_public_rt0_adapter_solves_one_coupled_volumetric_circuit() {
        let (transport, view) = external_lead_request_and_view();

        let result = solve_native_fem_steady_transport_rt0(
            &transport,
            &view,
            NativeFemSteadyTransportOerstedMethod::DirectTetraQuadrature,
            None,
        )
        .expect("public adapter must solve the coupled external-lead circuit");

        assert!(!result.rt0_dof_values.is_empty());
        assert!(result.rt0_dof_values.iter().all(|value| value.is_finite()));
        assert!(result
            .canonical_face_records
            .iter()
            .any(|(face_vertex_ids, _)| face_vertex_ids.iter().any(|id| *id >= 101)));
        assert!(result.max_closure_interface_mismatch_a <= 1.0e-12);
        assert!(result.electrode_balance_relative <= 1.0e-8);
        assert_eq!(
            result.operator_version,
            "fem_conservative_current_rt0_view.v1"
        );
        assert_eq!(result.flux_unit, "A");
        let snapshot = &result.charge_potential_snapshot;
        assert_eq!(snapshot.electric_potential_v.len(), 24);
        assert_eq!(snapshot.source_view_identity_digest, result.view_identity_digest);
        assert_eq!(snapshot.stable_vertex_ids,
            (1_u64..=8).chain(101_u64..=108).chain(201_u64..=208).collect::<Vec<_>>());
        for (potential, position) in snapshot.electric_potential_v.iter()
            .zip(&snapshot.vertex_positions_xyz_m) {
            assert!((potential + (position[0] + 1.0) / 3.0).abs() <= 1.0e-11);
        }
    }

    #[test]
    fn direct_oersted_pair_budget_is_checked_before_native_execution() {
        let allowed = preflight_direct_oersted_pair_budget(1_000, 1_000).unwrap();
        assert_eq!(allowed, DIRECT_OERSTED_MAX_SOURCE_TARGET_PAIRS);

        let error = preflight_direct_oersted_pair_budget(1_001, 1_000).unwrap_err();
        assert!(error.message.contains("source-target pairs"));
        assert!(error
            .message
            .contains("reduce the authored target resolution"));
    }

    #[test]
    fn direct_oersted_pair_budget_is_global_across_evaluations() {
        let allowed = preflight_direct_oersted_pair_budget_for_evaluations(500, 1_000, 2)
            .expect("two evaluations should fit the global boundary");
        assert_eq!(allowed, DIRECT_OERSTED_MAX_SOURCE_TARGET_PAIRS);

        let error =
            preflight_direct_oersted_pair_budget_for_evaluations(500, 1_000, 3).unwrap_err();
        assert!(error.message.contains("global budget"));
        assert!(error.message.contains("1500000 source-target pairs"));
        assert!(error.message.contains("3 evaluations"));
    }

    #[test]
    fn direct_oersted_pair_budget_rejects_empty_source_or_target() {
        for (sources, targets) in [(0, usize::MAX), (1, 0)] {
            let error = preflight_direct_oersted_pair_budget(sources, targets).unwrap_err();
            assert!(error.message.contains("nonempty source tetrahedra and target points"));
        }
        assert_eq!(
            preflight_direct_oersted_pair_budget_for_evaluations(0, 0, 0).unwrap(),
            0
        );
    }

    #[test]
    fn direct_oersted_global_pair_budget_rejects_total_overflow() {
        let error =
            preflight_direct_oersted_pair_budget_for_evaluations(2, 2, usize::MAX).unwrap_err();
        assert!(error.message.contains("global pair count overflows"));
    }

    #[test]
    fn normal_runtime_dispatches_explicit_oe_f1_direct_tetra_and_oe_f2_vector_potential() {
        // 1. On the nontrivial-topology external-lead loop (chi != 1), explicit OE-F1
        //    succeeds with non-zero Biot-Savart quadrature field, while OE-F2 fails closed
        //    on its harmonic-domain topology certificate.
        let mut plan_oe_f1 = external_lead_stage_plan();
        plan_oe_f1.oersted_realization =
            Some(fullmag_ir::OerstedRealization::DirectTetraQuadrature);
        let bundle_oe_f1 = execute_native_fem_steady_transport_plans(&plan_oe_f1)
            .expect("explicit OE-F1 direct_tetra_quadrature must succeed on external-lead loop")
            .expect("transport bundle");
        let h_f1 = bundle_oe_f1
            .oersted_field_xyz
            .as_ref()
            .expect("OE-F1 nodal Oersted field");
        assert!(h_f1.iter().all(|v| v.is_finite()));
        assert!(h_f1.iter().any(|v| v.abs() > 0.0));
        assert_eq!(
            bundle_oe_f1.provenance[0].oersted_source_kind.as_deref(),
            Some("fem_conservative_current_rt0_view.v1")
        );

        let mut plan_oe_f2_loop = external_lead_stage_plan();
        plan_oe_f2_loop.oersted_realization =
            Some(fullmag_ir::OerstedRealization::FemVectorPotential);
        let loop_err = execute_native_fem_steady_transport_plans(&plan_oe_f2_loop)
            .err()
            .expect("OE-F2 must fail closed on nontrivial harmonic external-lead domain");
        assert!(loop_err.message.contains("OE-F2 topology certificate"));

        // 2. On a simply-connected 3D cube (chi = 1) with ClosedGeometry RT0 view,
        //    both OE-F1 and OE-F2 succeed and publish their distinct canonical source kinds.
        let mut simply_connected = external_lead_stage_plan();
        if let Some(view) = simply_connected.spin_transport_plans[0]
            .fem_cpu_double
            .as_mut()
            .and_then(|descriptor| descriptor.conservative_current_view.as_mut())
        {
            for face in &mut view.boundary_faces {
                if face.role == fullmag_ir::ConservativeCurrentBoundaryRoleIR::ClosureInterface {
                    face.role = fullmag_ir::ConservativeCurrentBoundaryRoleIR::SourceCut;
                    face.circuit_id = Some("x-cut".into());
                } else {
                    face.role = fullmag_ir::ConservativeCurrentBoundaryRoleIR::InsulatingOuter;
                    face.circuit_id = None;
                }
            }
            view.closure = fullmag_ir::ConservativeCurrentClosureIR::ClosedGeometry {
                operator_version: "fem_closed_current_geometry.v1".into(),
                revision: "closed-cube-r1".into(),
                digest: "closed-cube-digest-r1".into(),
                source_cuts: vec![fullmag_ir::ConservativeCurrentSourceCutIR {
                    id: "x-cut".into(),
                    translation_m: [1.0, 0.0, 0.0],
                    potential_drop_v: -1.0,
                    face_pairs: vec![
                        fullmag_ir::ConservativeCurrentSourceCutFacePairIR {
                            minus_face_vertex_ids: [1, 5, 8],
                            plus_face_vertex_ids: [2, 6, 7],
                        },
                        fullmag_ir::ConservativeCurrentSourceCutFacePairIR {
                            minus_face_vertex_ids: [1, 4, 8],
                            plus_face_vertex_ids: [2, 3, 7],
                        },
                    ],
                }],
            };
        }

        let mut sc_f1 = simply_connected.clone();
        sc_f1.oersted_realization = Some(fullmag_ir::OerstedRealization::DirectTetraQuadrature);
        let sc_bundle_f1 = execute_native_fem_steady_transport_plans(&sc_f1)
            .expect("OE-F1 must succeed on simply-connected cube")
            .expect("transport bundle");
        assert_eq!(
            sc_bundle_f1.provenance[0].oersted_source_kind.as_deref(),
            Some("fem_conservative_current_rt0_view.v1")
        );

        let mut sc_f2 = simply_connected;
        sc_f2.oersted_realization = Some(fullmag_ir::OerstedRealization::FemVectorPotential);
        let sc_bundle_f2 = execute_native_fem_steady_transport_plans(&sc_f2)
            .expect("OE-F2 must succeed on simply-connected cube")
            .expect("transport bundle");
        let h_sc_f2 = sc_bundle_f2
            .oersted_field_xyz
            .as_ref()
            .expect("OE-F2 nodal Oersted field");
        assert!(h_sc_f2.iter().all(|v| v.is_finite()));
        assert_eq!(
            sc_bundle_f2.provenance[0].oersted_source_kind.as_deref(),
            Some("fem_conservative_current_rt0_vector_potential.v1")
        );
        assert_eq!(
            sc_bundle_f1.oersted_field_xyz.as_ref().unwrap().len(),
            h_sc_f2.len()
        );

        // 3. Unsupported infinite_cylinder fails closed.
        let mut plan_invalid = external_lead_stage_plan();
        plan_invalid.oersted_realization =
            Some(fullmag_ir::OerstedRealization::InfiniteCylinder);
        let err = execute_native_fem_steady_transport_plans(&plan_invalid)
            .err()
            .expect("infinite_cylinder must fail closed in steady transport");
        assert!(err.message.contains("infinite_cylinder"));
    }
}

#[cfg(test)]
pub(crate) use tests::{
    external_lead_request_and_view as test_external_lead_request_and_view,
    external_lead_stage_plan as test_external_lead_stage_plan,
    reciprocal_m2_oersted_stage_plan as test_reciprocal_m2_oersted_stage_plan,
    resolved_plan as test_resolved_plan,
};
