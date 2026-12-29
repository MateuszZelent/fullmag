#[allow(dead_code)]
pub(crate) mod composite_checkpoint;

use std::collections::BTreeMap;

use crate::time_envelope::evaluate_time_envelope;
use fullmag_engine::fdm::cpu::transport::{
    biot_savart_midpoint_field, ChargeBoundaryCondition, ChargeBoundaryConditions, ChargeSolution,
    ChargeSolverConfig, CoupledChargeSpinBoundaryConditions, CoupledChargeSpinMaterialFields,
    CoupledChargeSpinProblem, CoupledChargeSpinSolverConfig, CoupledChargeSpinWarmStart,
    CoupledTransportOuterErrorBudget, OrientedChargeMixingInterface, OrientedFaceFluxes,
    OrientedSpinFaceFluxes, OrientedSpinInterface, PotentialGauge, ReactionChannels,
    ReciprocalConstitutiveMaterial, SpinBoundaryCondition, SpinBoundaryConditions,
    SpinDriftDiffusionProblem, SpinFluxOperator, SpinInterfaceLaw, SpinMaterialFields,
    SpinMemoryLossReservoirLaw, SpinReactionLengths, SpinSolverConfig, SpinTorqueTargets,
    StructuredChargeFace, StructuredChargeProblem, StructuredSpinFace,
    TransientErrorControllerState, TransientSpinIntegrator, TransientSpinMaterial,
    TransientSpinSolverConfig, TransientSpinState,
};
use fullmag_engine::fdm::TransportStageErrorBudget;
use fullmag_engine::{CellSize, CoupledImexArk2Stage, GridShape};
use fullmag_ir::{
    ChargePotentialGaugeIR, FdmPlanIR, ResolvedChargeBoundaryConditionIR,
    ResolvedFdmCoupledSpinTransportIR, ResolvedFdmSpinTransportIR,
    ResolvedFdmTransientSpinTransportIR, ResolvedSpinBoundaryConditionIR,
    ResolvedSpinInterfaceLawIR, StructuredBoundaryFaceIR,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::types::RunError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmSpinTransportTelemetry {
    pub charge_iterations: usize,
    pub charge_residual_l2: f64,
    pub charge_net_boundary_current_a: f64,
    pub charge_max_abs_divergence_a_per_m3: f64,
    pub spin_iterations: usize,
    pub spin_initial_residual_l2: f64,
    pub spin_final_residual_l2: f64,
    pub spin_scaled_residual: f64,
    pub spin_relative_balance_closure: f64,
    pub convergence_reason: String,
    pub preconditioner: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonlinear_iterations: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coupled_linear_iterations: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preconditioner_applications: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scaled_charge_residual: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_charge_current_update: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_spin_potential_update: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport_outer_error_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub charge_balance_relative: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spin_balance_relative: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warm_start_used: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmSpinMemoryLossReservoirSnapshot {
    pub reservoir_potential_v: [f64; 3],
    pub normal_to_reservoir_apm2: [f64; 3],
    pub ferromagnet_to_reservoir_apm2: [f64; 3],
    pub reservoir_to_lattice_apm2: [f64; 3],
    pub surface_power_w_per_m2: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmSpinInterfaceFluxSnapshot {
    pub source_id: String,
    pub stable_interface_id: u64,
    pub axis: u8,
    pub negative_cell: u64,
    pub positive_cell: u64,
    pub from_cell: u64,
    pub to_cell: u64,
    pub current_density_unit: String,
    pub orientation: String,
    pub incoming_longitudinal_apm2: [f64; 3],
    pub backflow_longitudinal_apm2: [f64; 3],
    pub absorbed_transverse_apm2: [f64; 3],
    pub spin_memory_loss_apm2: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sml_reservoir: Option<FdmSpinMemoryLossReservoirSnapshot>,
    pub negative_cell_flux_positive_axis_apm2: [f64; 3],
    pub positive_cell_flux_positive_axis_apm2: [f64; 3],
    pub from_side_outgoing_apm2: [f64; 3],
    pub to_side_transmitted_apm2: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmChargeFaceCurrentSnapshot {
    pub unit: String,
    pub orientation: String,
    pub x_apm2: Vec<f64>,
    pub y_apm2: Vec<f64>,
    pub z_apm2: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmSpinFaceCurrentSnapshot {
    pub unit: String,
    pub component_order: String,
    pub orientation: String,
    pub x_apm2: Vec<[f64; 3]>,
    pub y_apm2: Vec<[f64; 3]>,
    pub z_apm2: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmChargeInterfaceSnapshot {
    pub source_id: String,
    pub stable_interface_id: u64,
    pub axis: u8,
    pub negative_cell: u64,
    pub positive_cell: u64,
    pub from_cell: u64,
    pub to_cell: u64,
    pub potential_unit: String,
    pub current_density_unit: String,
    pub orientation: String,
    pub g_up_spm2: f64,
    pub g_down_spm2: f64,
    pub from_potential_trace_v: f64,
    pub to_potential_trace_v: f64,
    pub delta_potential_trace_v: f64,
    pub from_to_current_density_apm2: f64,
    pub global_face_current_density_apm2: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmSpinReactionChannelsSnapshot {
    pub unit: String,
    pub component_order: String,
    pub spin_flip_apm3: Vec<[f64; 3]>,
    pub exchange_apm3: Vec<[f64; 3]>,
    pub dephasing_apm3: Vec<[f64; 3]>,
    pub total_apm3: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmStructuredCurrentSourceCutSnapshot {
    pub source_cut_id: String,
    pub component_label: u64,
    pub ordered_internal_face_ids: Vec<u64>,
    pub ordered_normals: Vec<i8>,
    pub drive_id: String,
    pub drive_kind: String,
    #[serde(rename = "drive_value_V")]
    pub drive_value_v: f64,
    pub revision: u64,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmOerstedClosureProvenanceSnapshot {
    pub api_version: String,
    pub formula_version: String,
    pub reconstruction_version: String,
    pub operator_version: String,
    pub realization_version: String,
    pub engine_version: String,
    pub certificate_version: String,
    pub closure_kind: String,
    pub source_identity: String,
    pub revision: u64,
    pub geometry_digest: String,
    pub conductor_mask_digest: String,
    pub target_mask_digest: String,
    pub face_current_digest: String,
    pub certificate_digest: String,
    pub envelope_digest: String,
    pub trusted_snapshot_digest: String,
    #[serde(rename = "divergence_tolerance_Apm3")]
    pub divergence_tolerance_apm3: f64,
    #[serde(rename = "measured_max_abs_divergence_Apm3")]
    pub measured_max_abs_divergence_apm3: f64,
    #[serde(rename = "exterior_current_tolerance_A")]
    pub exterior_current_tolerance_a: f64,
    #[serde(rename = "measured_component_exterior_current_A")]
    pub measured_component_exterior_current_a: Vec<f64>,
    pub source_cuts: Vec<FdmStructuredCurrentSourceCutSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmSpinTransportModuleSnapshot {
    pub module_id: String,
    pub current_source_id: String,
    pub runtime_owner: String,
    pub transport_realization: String,
    pub fallback_used: bool,
    pub potential_volts: Vec<f64>,
    pub current_density_apm2: Vec<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charge_face_current: Option<FdmChargeFaceCurrentSnapshot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub charge_interface_observations: Vec<FdmChargeInterfaceSnapshot>,
    pub spin_potential_volts: Vec<[f64; 3]>,
    /// Row-major `Q_ia`, flow axis first and spin axis second.
    pub spin_current_tensor_apm2: Vec<[f64; 9]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spin_face_current: Option<FdmSpinFaceCurrentSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spin_reaction_channels: Option<FdmSpinReactionChannelsSnapshot>,
    pub interface_fluxes: Vec<FdmSpinInterfaceFluxSnapshot>,
    pub transport_torque_per_s: Vec<[f64; 3]>,
    pub oersted_field_apm: Option<Vec<[f64; 3]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oersted_closure_provenance: Option<FdmOerstedClosureProvenanceSnapshot>,
    pub telemetry: FdmSpinTransportTelemetry,
    pub constitutive_version: String,
    pub charge_operator_version: String,
    pub spin_operator_version: String,
    pub torque_formula_version: Option<String>,
    pub evaluated_envelope_multiplier: f64,
    pub state_revision: u64,
    pub operator_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmSpinTransportEvaluation {
    pub revision: u64,
    pub evaluated_time_s: f64,
    pub refresh_count: u64,
    pub modules: Vec<FdmSpinTransportModuleSnapshot>,
    pub combined_transport_torque_per_s: Vec<[f64; 3]>,
    pub combined_oersted_field_apm: Option<Vec<[f64; 3]>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct StaticChargeCacheKey {
    descriptor_digest: [u8; 32],
    multiplier_bits: u64,
}

impl StaticChargeCacheKey {
    pub(super) fn from_descriptor_digest(descriptor_digest: [u8; 32], multiplier: f64) -> Self {
        Self {
            descriptor_digest,
            multiplier_bits: normalize_f64_bits(multiplier),
        }
    }
}

struct CachedRustCharge {
    key: StaticChargeCacheKey,
    charge_problem: StructuredChargeProblem,
    charge_solution: ChargeSolution,
    current_density_apm2: Vec<[f64; 3]>,
    oersted_field_apm: Option<Vec<[f64; 3]>>,
}

#[derive(Clone, Default)]
struct StaticChargeCache {
    descriptor_digests: BTreeMap<String, [u8; 32]>,
    rust_entries: BTreeMap<String, std::sync::Arc<CachedRustCharge>>,
    #[cfg(feature = "fdm-native-cpu")]
    native_entries: BTreeMap<String, Option<super::native_transport::CachedNativeCharge>>,
    #[cfg(test)]
    charge_solve_count: u64,
    #[cfg(test)]
    charge_cache_hit_count: u64,
}

impl StaticChargeCache {
    fn clear_entries(&mut self) {
        self.rust_entries.clear();
        #[cfg(feature = "fdm-native-cpu")]
        self.native_entries.clear();
    }

    fn descriptor_digest(
        &mut self,
        module_id: &str,
        grid: GridShape,
        cell_size: CellSize,
        descriptor: &ResolvedFdmSpinTransportIR,
    ) -> [u8; 32] {
        *self
            .descriptor_digests
            .entry(module_id.to_string())
            .or_insert_with(|| static_charge_descriptor_digest(grid, cell_size, descriptor))
    }
}

impl std::fmt::Debug for StaticChargeCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaticChargeCache")
            .field("rust_entries", &self.rust_entries.len())
            .finish()
    }
}

impl PartialEq for StaticChargeCache {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

fn normalize_f64_bits(value: f64) -> u64 {
    if value == 0.0 {
        0.0_f64.to_bits()
    } else {
        value.to_bits()
    }
}

fn static_charge_descriptor_digest(
    grid: GridShape,
    cell_size: CellSize,
    descriptor: &ResolvedFdmSpinTransportIR,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"fullmag.fdm.cpu.static_charge_key.v1\0");
    hasher.update((grid.nx as u64).to_le_bytes());
    hasher.update((grid.ny as u64).to_le_bytes());
    hasher.update((grid.nz as u64).to_le_bytes());
    hasher.update(normalize_f64_bits(cell_size.dx).to_le_bytes());
    hasher.update(normalize_f64_bits(cell_size.dy).to_le_bytes());
    hasher.update(normalize_f64_bits(cell_size.dz).to_le_bytes());
    hasher.update([match descriptor.realization {
        fullmag_ir::FdmCpuTransportRealizationIR::RustReferenceV1 => 0,
        fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1 => 1,
    }]);
    hasher.update([u8::from(descriptor.oersted_source_bound)]);
    hasher.update((descriptor.charge_conductivity_spm.len() as u64).to_le_bytes());
    for &sigma in &descriptor.charge_conductivity_spm {
        hasher.update(normalize_f64_bits(sigma).to_le_bytes());
    }
    hasher.update((descriptor.charge_active_cells.len() as u64).to_le_bytes());
    for &active in &descriptor.charge_active_cells {
        hasher.update([u8::from(active)]);
    }
    hasher.update((descriptor.charge_boundaries.len() as u64).to_le_bytes());
    for boundary in &descriptor.charge_boundaries {
        hasher.update([match boundary.face {
            StructuredBoundaryFaceIR::XMin => 0,
            StructuredBoundaryFaceIR::XMax => 1,
            StructuredBoundaryFaceIR::YMin => 2,
            StructuredBoundaryFaceIR::YMax => 3,
            StructuredBoundaryFaceIR::ZMin => 4,
            StructuredBoundaryFaceIR::ZMax => 5,
        }]);
        match boundary.condition {
            ResolvedChargeBoundaryConditionIR::Voltage { potential_v } => {
                hasher.update([1]);
                hasher.update(normalize_f64_bits(potential_v).to_le_bytes());
            }
            ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity {
                current_density_apm2,
            } => {
                hasher.update([2]);
                hasher.update(normalize_f64_bits(current_density_apm2).to_le_bytes());
            }
            ResolvedChargeBoundaryConditionIR::Insulating => {
                hasher.update([3]);
            }
        }
    }
    hasher.update((descriptor.specified_current_faces.len() as u64).to_le_bytes());
    for face in &descriptor.specified_current_faces {
        hasher.update([face.axis, face.outward_normal_sign as u8]);
        hasher.update(face.face_index.to_le_bytes());
        hasher.update(face.adjacent_cell.to_le_bytes());
        hasher.update(normalize_f64_bits(face.area_m2).to_le_bytes());
        hasher.update(normalize_f64_bits(face.outward_current_density_apm2).to_le_bytes());
    }
    match &descriptor.structured_current_closure {
        None => hasher.update([0]),
        Some(closure) => {
            hasher.update([1]);
            hasher.update((closure.source_cuts.len() as u64).to_le_bytes());
            for cut in &closure.source_cuts {
                hasher.update([cut.normal_sign as u8]);
                hasher.update(normalize_f64_bits(cut.potential_jump_v).to_le_bytes());
                hasher.update((cut.faces.len() as u64).to_le_bytes());
                for face in &cut.faces {
                    hasher.update([face.axis]);
                    hasher.update(face.negative_cell.to_le_bytes());
                    hasher.update(face.positive_cell.to_le_bytes());
                }
            }
        }
    }
    hasher.update([match descriptor.charge_gauge {
        ChargePotentialGaugeIR::DirichletReference => 0,
        ChargePotentialGaugeIR::ZeroMean => 1,
        ChargePotentialGaugeIR::TerminalReference => 2,
    }]);
    hasher.update((descriptor.charge_solver.engine.len() as u64).to_le_bytes());
    hasher.update(descriptor.charge_solver.engine.as_bytes());
    hasher.update((descriptor.charge_solver.operator_version.len() as u64).to_le_bytes());
    hasher.update(descriptor.charge_solver.operator_version.as_bytes());
    hasher.update(normalize_f64_bits(descriptor.charge_solver.linear.relative_tolerance).to_le_bytes());
    hasher.update(normalize_f64_bits(descriptor.charge_solver.linear.absolute_tolerance).to_le_bytes());
    hasher.update(descriptor.charge_solver.linear.max_iterations.to_le_bytes());
    hasher.update((descriptor.interfaces.len() as u64).to_le_bytes());
    for interface in &descriptor.interfaces {
        match interface.law {
            ResolvedSpinInterfaceLawIR::Transparent => {
                hasher.update([0]);
            }
            ResolvedSpinInterfaceLawIR::MixingConductance {
                g_up_spm2,
                g_down_spm2,
                ..
            } => {
                hasher.update([1]);
                hasher.update((interface.source_id.len() as u64).to_le_bytes());
                hasher.update(interface.source_id.as_bytes());
                hasher.update([interface.face.axis]);
                hasher.update(interface.face.negative_cell.to_le_bytes());
                hasher.update(interface.face.positive_cell.to_le_bytes());
                hasher.update(interface.from_cell.to_le_bytes());
                hasher.update(interface.to_cell.to_le_bytes());
                hasher.update(normalize_f64_bits(g_up_spm2).to_le_bytes());
                hasher.update(normalize_f64_bits(g_down_spm2).to_le_bytes());
            }
        }
    }
    hasher.finalize().into()
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FdmSpinTransportWorkflow {
    grid: GridShape,
    cell_size: CellSize,
    plans: Vec<fullmag_ir::ResolvedSpinTransportPlanIR>,
    next_revision: u64,
    refresh_count: u64,
    accepted: Option<FdmSpinTransportEvaluation>,
    attempt_checkpoint: Option<(u64, u64)>,
    transient_states: BTreeMap<String, TransientSpinState>,
    transient_attempt_origin: Option<BTreeMap<String, TransientSpinState>>,
    transient_candidates: BTreeMap<String, TransientSpinState>,
    transient_stage_one_residuals: BTreeMap<String, Vec<[f64; 3]>>,
    accepted_steps: u64,
    rejected_steps: u64,
    rollback_count: u64,
    error_controller: TransientErrorControllerState,
    checkpoint_identity: FdmCoupledCheckpointIdentity,
    charge_nonlinear_history: BTreeMap<String, Vec<f64>>,
    telemetry_cursor: u64,
    static_charge_cache: StaticChargeCache,
    #[cfg(test)]
    coupled_failure_injection: Option<CoupledFailureInjection>,
}

pub(crate) fn fdm_transport_execution_provenance(
    plan: &FdmPlanIR,
) -> Vec<crate::types::TransportExecutionProvenance> {
    fdm_transport_execution_provenance_for_lane(plan, false)
}

#[cfg(feature = "cuda")]
pub(crate) fn fdm_gpu_transport_execution_provenance(
    plan: &FdmPlanIR,
) -> Vec<crate::types::TransportExecutionProvenance> {
    fdm_transport_execution_provenance_for_lane(plan, true)
}

/// Lane-specific facts of one resolved FDM transport plan that enter its
/// execution provenance.
///
/// Steady one-way (M1), reciprocal (M2) and transient (M3) plans carry
/// different descriptors, but every executable descriptor must publish its
/// requested and resolved execution (0970 §4.1.1). Engine identifiers follow
/// the registry in `spin-transport-runtime-contract-v1.md` §8.1.
struct FdmTransportProvenanceFacts<'a> {
    interfaces: &'a [fullmag_ir::ResolvedSpinInterfaceFaceIR],
    charge_active_cells: &'a [bool],
    spin_active_cells: &'a [bool],
    torque_target_cells: &'a [bool],
    torque_formula_version: Option<String>,
    charge_solver_engine: String,
    spin_solver_engine: String,
    charge_operator_version: String,
    spin_operator_version: String,
    native: bool,
    runtime_id: &'static str,
    stage_coupling: String,
    validation_scope: &'static str,
}

/// Registry engine (§8.1) of the coupled FDM CPU charge-spin M2 block solve.
const FDM_CPU_RECIPROCAL_ENGINE_ID: &str = "fdm_charge_spin_block_gmres_v1";
/// Stage coupling label of the FDM CPU M2 solve repeated at every RK stage.
const FDM_CPU_RECIPROCAL_STAGE_COUPLING: &str = "bidirectional_stage_refresh";

fn fdm_steady_provenance_facts(
    descriptor: &fullmag_ir::ResolvedFdmSpinTransportIR,
    gpu: bool,
) -> FdmTransportProvenanceFacts<'_> {
    let native = descriptor.realization == fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1;
    FdmTransportProvenanceFacts {
        interfaces: &descriptor.interfaces,
        charge_active_cells: &descriptor.charge_active_cells,
        spin_active_cells: &descriptor.spin_active_cells,
        torque_target_cells: &descriptor.torque_target_cells,
        torque_formula_version: descriptor.torque_formula_version.clone(),
        charge_solver_engine: descriptor.charge_solver.engine.clone(),
        spin_solver_engine: descriptor.spin_solver.engine.clone(),
        charge_operator_version: descriptor.charge_solver.operator_version.clone(),
        spin_operator_version: descriptor.spin_solver.operator_version.clone(),
        native,
        runtime_id: if gpu {
            "fdm_cuda_transport_m1_v1"
        } else if native {
            "fdm_cpu_native_transport_m1_v1"
        } else {
            "fdm_cpu_rust_transport_reference_v1"
        },
        stage_coupling: "one_way_stage_refresh".into(),
        validation_scope: if gpu {
            "fdm_gpu_double_native_m1_v1_runtime_contract_only"
        } else if native {
            "opt_in_fdm_cpu_double_native_m1_v1_contract_only"
        } else {
            "fdm_cpu_double_reference_transport"
        },
    }
}

fn fdm_transport_provenance_facts(
    resolved: &fullmag_ir::ResolvedSpinTransportPlanIR,
    gpu: bool,
) -> Option<FdmTransportProvenanceFacts<'_>> {
    if gpu {
        return resolved
            .fdm_gpu_double
            .as_ref()
            .map(|descriptor| fdm_steady_provenance_facts(descriptor, true));
    }
    if let Some(descriptor) = &resolved.fdm_cpu_double {
        return Some(fdm_steady_provenance_facts(descriptor, false));
    }
    if let Some(transient) = &resolved.fdm_cpu_double_transient {
        let mut facts = fdm_steady_provenance_facts(&transient.steady_operator, false);
        facts.runtime_id = "fdm_cpu_rust_transient_transport_reference_v1";
        facts.stage_coupling = transient.integrator_version.clone();
        facts.validation_scope = "fdm_cpu_double_transient_reference_transport";
        return Some(facts);
    }
    resolved
        .fdm_cpu_double_reciprocal
        .as_ref()
        .map(|coupled| FdmTransportProvenanceFacts {
            interfaces: &coupled.interfaces,
            charge_active_cells: &coupled.active_cells,
            spin_active_cells: &coupled.active_cells,
            torque_target_cells: &coupled.torque_target_cells,
            torque_formula_version: coupled.torque_formula_version.clone(),
            charge_solver_engine: FDM_CPU_RECIPROCAL_ENGINE_ID.into(),
            spin_solver_engine: FDM_CPU_RECIPROCAL_ENGINE_ID.into(),
            charge_operator_version: coupled.operator_version.clone(),
            spin_operator_version: coupled.operator_version.clone(),
            native: false,
            runtime_id: "fdm_cpu_rust_coupled_transport_reference_v1",
            stage_coupling: FDM_CPU_RECIPROCAL_STAGE_COUPLING.into(),
            validation_scope: "fdm_cpu_double_reciprocal_reference_transport",
        })
}

fn fdm_transport_execution_provenance_for_lane(
    plan: &FdmPlanIR,
    gpu: bool,
) -> Vec<crate::types::TransportExecutionProvenance> {
    plan.spin_transport_plans
        .iter()
        .filter_map(|resolved| {
            let facts = fdm_transport_provenance_facts(resolved, gpu)?;
            let native = facts.native;
            let transparent = facts.interfaces.iter().any(|interface| {
                matches!(
                    interface.law,
                    fullmag_ir::ResolvedSpinInterfaceLawIR::Transparent
                )
            });
            let mixing = facts.interfaces.iter().any(|interface| {
                matches!(
                    interface.law,
                    fullmag_ir::ResolvedSpinInterfaceLawIR::MixingConductance { .. }
                )
            });
            Some(crate::types::TransportExecutionProvenance {
                module_id: resolved.module_id.clone(),
                current_source_id: resolved.current_source_id.clone(),
                requested_discretization: format!(
                    "{:?}",
                    resolved.requested_execution.discretization
                )
                .to_ascii_lowercase(),
                requested_device: format!("{:?}", resolved.requested_execution.device)
                    .to_ascii_lowercase(),
                requested_precision: format!("{:?}", resolved.requested_execution.precision)
                    .to_ascii_lowercase(),
                requested_execution_mode: format!(
                    "{:?}",
                    resolved.requested_execution.execution_mode
                )
                .to_ascii_lowercase(),
                resolved_discretization: "fdm".into(),
                resolved_device: if gpu { "gpu".into() } else { "cpu".into() },
                resolved_precision: "double".into(),
                resolved_execution_mode: format!("{:?}", resolved.resolved_execution_mode)
                    .to_ascii_lowercase(),
                runtime_family: if gpu {
                    "fullmag_fdm_cuda_transport".into()
                } else if native {
                    "fullmag_fdm_cpu_native_transport".into()
                } else {
                    "fullmag_fdm_cpu_rust_transport".into()
                },
                runtime_id: facts.runtime_id.into(),
                engine_id: if native {
                    "native_m1_v1".into()
                } else {
                    "rust_reference_v1".into()
                },
                charge_solver_engine: facts.charge_solver_engine,
                spin_solver_engine: facts.spin_solver_engine,
                constitutive_version: resolved.constitutive_version.clone(),
                operator_version: resolved.operator_version.clone(),
                physical_residual_version: resolved.physical_residual_version.clone(),
                charge_operator_version: Some(facts.charge_operator_version),
                spin_operator_version: Some(facts.spin_operator_version),
                interface_formula_versions: facts
                    .interfaces
                    .iter()
                    .map(|interface| match &interface.law {
                        fullmag_ir::ResolvedSpinInterfaceLawIR::Transparent => None,
                        fullmag_ir::ResolvedSpinInterfaceLawIR::MixingConductance {
                            formula_version,
                            ..
                        } => Some(formula_version.clone()),
                    })
                    .collect(),
                torque_formula_version: facts.torque_formula_version,
                interface_realization: match (transparent, mixing) {
                    (false, false) => "none".into(),
                    (true, false) => "transparent".into(),
                    (false, true) => "magnetoelectronic.fullmag.v2".into(),
                    (true, true) => "transparent+magnetoelectronic.fullmag.v2".into(),
                },
                stage_coupling: facts.stage_coupling,
                capability_status: if gpu || native {
                    "semantic_only".into()
                } else {
                    "reference_executable".into()
                },
                implementation_state: "executable".into(),
                validation_state: if gpu || native {
                    "unvalidated".into()
                } else {
                    "algebra_validated".into()
                },
                validation_scope: facts.validation_scope.into(),
                inserted_default_boundaries: resolved.inserted_default_boundaries.clone(),
                charge_domain: fullmag_ir::ResolvedFemTransportDomainIR {
                    regions: Vec::new(),
                    element_mask: facts.charge_active_cells.to_vec(),
                },
                spin_domain: fullmag_ir::ResolvedFemTransportDomainIR {
                    regions: Vec::new(),
                    element_mask: facts.spin_active_cells.to_vec(),
                },
                charge_insulating_boundaries: Vec::new(),
                spin_insulating_boundaries: Vec::new(),
                interfaces: Vec::new(),
                torque_target: None,
                fdm_interfaces: facts.interfaces.to_vec(),
                fdm_torque_target_cells: facts.torque_target_cells.to_vec(),
                fallback: None,
                degradation: None,
                oersted_source_kind: None,
                oersted_source_current_sha256: None,
                oersted_mesh_source_sha256: None,
                oersted_field_sha256: None,
                conservative_current_view_identity_digest: None,
                conservative_current_balance_certificate_digest: None,
                stage_cache_policy: None,
                stage_cache_key_digest: None,
                stage_cache_last_observation: None,
                stage_cache_hit_count: None,
                stage_cache_miss_count: None,
                stage_cache_invalidation_count: None,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FdmCoupledCheckpointIdentity {
    pub requested_discretization: String,
    pub requested_device: String,
    pub requested_precision: String,
    pub requested_execution_mode: String,
    pub resolved_discretization: String,
    pub resolved_device: String,
    pub resolved_precision: String,
    pub resolved_execution_mode: String,
    pub scene_revision: u64,
    pub plan_revision: u64,
    pub mesh_revision: u64,
    pub material_revision: u64,
    pub current_operator_revision: u64,
    pub spin_operator_revision: u64,
    pub oersted_operator_revision: u64,
    pub charge_cache_identity: String,
    pub spin_cache_identity: String,
    pub oersted_cache_identity: String,
    pub source_identity: String,
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoupledFailureInjection {
    ChargeSolve,
    SpinSolve,
    FinalObservation,
    WorkflowCommit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FdmCoupledCheckpoint {
    pub schema: String,
    pub problem_ir_abi: String,
    pub scalar_layout: String,
    pub vector_layout: String,
    pub endianness: String,
    pub formula_version: String,
    pub integrator_version: String,
    pub integrator_implementation_revision: String,
    pub identity: FdmCoupledCheckpointIdentity,
    pub magnetization: Vec<[f64; 3]>,
    pub previous_magnetization: Vec<[f64; 3]>,
    pub time_s: f64,
    pub previous_dt_s: f64,
    pub accepted: FdmSpinTransportEvaluation,
    pub transient_states: BTreeMap<String, TransientSpinState>,
    pub next_revision: u64,
    pub refresh_count: u64,
    pub accepted_steps: u64,
    pub rejected_steps: u64,
    #[serde(default)]
    pub rollback_count: u64,
    pub error_controller: TransientErrorControllerState,
    pub charge_nonlinear_history: BTreeMap<String, Vec<f64>>,
    pub telemetry_cursor: u64,
    pub thermal_rng_algorithm: String,
    pub thermal_seed: u64,
    pub thermal_counter: u64,
    #[serde(default)]
    pub payload_sha256: String,
}

fn coupled_checkpoint_payload_sha256(
    checkpoint: &FdmCoupledCheckpoint,
) -> Result<String, RunError> {
    let mut canonical = checkpoint.clone();
    canonical.payload_sha256.clear();
    let payload = serde_json::to_vec(&canonical)
        .map_err(|error| run_error(format!("serializing coupled checkpoint digest: {error}")))?;
    Ok(format!("{:x}", Sha256::digest(payload)))
}

pub(crate) fn coupled_checkpoint_payload_sha256_value(
    value: &serde_json::Value,
) -> Result<String, RunError> {
    let checkpoint: FdmCoupledCheckpoint = serde_json::from_value(value.clone())
        .map_err(|error| run_error(format!("invalid coupled M3 checkpoint payload: {error}")))?;
    coupled_checkpoint_payload_sha256(&checkpoint)
}

pub(crate) fn validate_coupled_m3_checkpoint_value(
    value: &serde_json::Value,
    vector_count: usize,
) -> Result<(), RunError> {
    let checkpoint: FdmCoupledCheckpoint = serde_json::from_value(value.clone())
        .map_err(|error| run_error(format!("invalid coupled M3 checkpoint payload: {error}")))?;
    validate_complete_coupled_checkpoint(&checkpoint, vector_count)
}

pub(crate) fn compare_coupled_m3_checkpoint_module_identity_values(
    actual: &serde_json::Value,
    expected: &serde_json::Value,
) -> Result<(), RunError> {
    let actual: FdmCoupledCheckpoint = serde_json::from_value(actual.clone())
        .map_err(|error| run_error(format!("invalid coupled M3 checkpoint payload: {error}")))?;
    let expected: FdmCoupledCheckpoint = serde_json::from_value(expected.clone())
        .map_err(|error| run_error(format!("invalid coupled M3 checkpoint payload: {error}")))?;
    let expected = expected
        .accepted
        .modules
        .iter()
        .map(CheckpointModuleContract::from_snapshot)
        .collect::<Vec<_>>();
    compare_checkpoint_module_contracts(&actual.accepted.modules, &expected)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CheckpointModuleContract {
    module_id: String,
    current_source_id: String,
    constitutive_version: String,
    charge_operator_version: String,
    spin_operator_version: String,
    torque_formula_version: Option<String>,
    operator_revision: u64,
}

impl CheckpointModuleContract {
    fn from_snapshot(module: &FdmSpinTransportModuleSnapshot) -> Self {
        Self {
            module_id: module.module_id.clone(),
            current_source_id: module.current_source_id.clone(),
            constitutive_version: module.constitutive_version.clone(),
            charge_operator_version: module.charge_operator_version.clone(),
            spin_operator_version: module.spin_operator_version.clone(),
            torque_formula_version: module.torque_formula_version.clone(),
            operator_revision: module.operator_revision,
        }
    }
}

fn compare_checkpoint_module_contracts(
    actual: &[FdmSpinTransportModuleSnapshot],
    expected: &[CheckpointModuleContract],
) -> Result<(), RunError> {
    if actual.len() != expected.len() {
        return Err(run_error(
            "coupled checkpoint module identity set/count mismatch",
        ));
    }
    let actual_by_id = actual
        .iter()
        .map(|module| (module.module_id.as_str(), module))
        .collect::<BTreeMap<_, _>>();
    let expected_by_id = expected
        .iter()
        .map(|module| (module.module_id.as_str(), module))
        .collect::<BTreeMap<_, _>>();
    if actual_by_id.len() != actual.len()
        || expected_by_id.len() != expected.len()
        || actual_by_id.keys().ne(expected_by_id.keys())
    {
        return Err(run_error(
            "coupled checkpoint module identity set/count mismatch",
        ));
    }
    for (module_id, actual) in actual_by_id {
        let expected = expected_by_id[module_id];
        if actual.current_source_id != expected.current_source_id
            || actual.constitutive_version != expected.constitutive_version
            || actual.charge_operator_version != expected.charge_operator_version
            || actual.spin_operator_version != expected.spin_operator_version
            || actual.torque_formula_version != expected.torque_formula_version
            || actual.operator_revision != expected.operator_revision
        {
            return Err(run_error(
                "coupled checkpoint accepted module identity mismatch",
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_complete_coupled_checkpoint(
    checkpoint: &FdmCoupledCheckpoint,
    vector_count: usize,
) -> Result<(), RunError> {
    if checkpoint.payload_sha256.len() != 64
        || !checkpoint
            .payload_sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(run_error(
            "coupled checkpoint payload_sha256 is missing or malformed",
        ));
    }
    if coupled_checkpoint_payload_sha256(checkpoint)? != checkpoint.payload_sha256 {
        return Err(run_error("coupled checkpoint payload_sha256 mismatch"));
    }
    let valid_vectors = |values: &[[f64; 3]]| {
        values.len() == vector_count && values.iter().flatten().all(|value| value.is_finite())
    };
    let required_identity_strings = [
        checkpoint.identity.requested_discretization.as_str(),
        checkpoint.identity.requested_device.as_str(),
        checkpoint.identity.requested_precision.as_str(),
        checkpoint.identity.requested_execution_mode.as_str(),
        checkpoint.identity.resolved_discretization.as_str(),
        checkpoint.identity.resolved_device.as_str(),
        checkpoint.identity.resolved_precision.as_str(),
        checkpoint.identity.resolved_execution_mode.as_str(),
        checkpoint.identity.charge_cache_identity.as_str(),
        checkpoint.identity.spin_cache_identity.as_str(),
        checkpoint.identity.oersted_cache_identity.as_str(),
        checkpoint.identity.source_identity.as_str(),
    ];
    if vector_count == 0
        || checkpoint.schema != "fullmag.fdm.coupled_m3_checkpoint.v1"
        || checkpoint.problem_ir_abi != "fullmag.problem_ir.v1"
        || checkpoint.scalar_layout != "f64"
        || checkpoint.vector_layout != "aos_xyz"
        || checkpoint.endianness != "little"
        || checkpoint.formula_version != "transient_spin_balance.fullmag.v1"
        || checkpoint.integrator_version != "coupled_imex_ark2.v1"
        || checkpoint.integrator_implementation_revision != "imex_ars_232_step_doubling.fullmag.v1"
        || checkpoint.thermal_rng_algorithm != "counter_hash_box_muller.fullmag.v1"
        || required_identity_strings
            .iter()
            .any(|value| value.trim().is_empty())
        || !valid_vectors(&checkpoint.magnetization)
        || !valid_vectors(&checkpoint.previous_magnetization)
        || !checkpoint.time_s.is_finite()
        || checkpoint.time_s < 0.0
        || !checkpoint.previous_dt_s.is_finite()
        || checkpoint.previous_dt_s <= 0.0
        || checkpoint.transient_states.is_empty()
        || checkpoint.accepted.modules.is_empty()
        || checkpoint.accepted.revision == 0
        || checkpoint.accepted.revision != checkpoint.accepted.refresh_count
        || checkpoint.accepted.revision.checked_add(1) != Some(checkpoint.next_revision)
        || checkpoint.refresh_count != checkpoint.accepted.refresh_count
        || checkpoint.accepted_steps == 0
        || checkpoint.telemetry_cursor < checkpoint.accepted_steps
        || checkpoint.thermal_counter != checkpoint.accepted_steps
        || !checkpoint.accepted.evaluated_time_s.is_finite()
        || checkpoint.accepted.evaluated_time_s != checkpoint.time_s
        || !valid_vectors(&checkpoint.accepted.combined_transport_torque_per_s)
        || checkpoint
            .accepted
            .combined_oersted_field_apm
            .as_deref()
            .is_some_and(|values| !valid_vectors(values))
        || !checkpoint.error_controller.next_dt_s.is_finite()
        || checkpoint.error_controller.next_dt_s <= 0.0
        || !checkpoint
            .error_controller
            .last_normalized_error
            .is_finite()
        || checkpoint.error_controller.last_normalized_error < 0.0
    {
        return Err(run_error(
            "coupled checkpoint contract/state/controller is invalid",
        ));
    }

    let transient_keys = checkpoint.transient_states.keys().collect::<Vec<_>>();
    let history_keys = checkpoint
        .charge_nonlinear_history
        .keys()
        .collect::<Vec<_>>();
    let mut module_keys = checkpoint
        .accepted
        .modules
        .iter()
        .map(|module| &module.module_id)
        .collect::<Vec<_>>();
    module_keys.sort();
    if transient_keys != history_keys || transient_keys != module_keys {
        return Err(run_error(
            "coupled checkpoint module/history keys are inconsistent",
        ));
    }
    for state in checkpoint.transient_states.values() {
        if !valid_vectors(&state.spin_potential_v)
            || state
                .previous_spin_potential_v
                .as_deref()
                .is_none_or(|values| !valid_vectors(values))
            || state.time_s != checkpoint.time_s
            || state
                .previous_dt_s
                .is_none_or(|dt| !dt.is_finite() || dt <= 0.0)
            || state.state_revision == 0
        {
            return Err(run_error(
                "coupled checkpoint transient history shape is invalid",
            ));
        }
    }
    for module in &checkpoint.accepted.modules {
        let state = &checkpoint.transient_states[&module.module_id];
        if module.current_source_id.trim().is_empty()
            || module.potential_volts.len() != vector_count
            || module
                .potential_volts
                .iter()
                .any(|value| !value.is_finite())
            || !valid_vectors(&module.current_density_apm2)
            || !valid_vectors(&module.spin_potential_volts)
            || module.spin_current_tensor_apm2.len() != vector_count
            || module
                .spin_current_tensor_apm2
                .iter()
                .flatten()
                .any(|value| !value.is_finite())
            || !valid_vectors(&module.transport_torque_per_s)
            || module
                .oersted_field_apm
                .as_deref()
                .is_some_and(|values| !valid_vectors(values))
            || module.constitutive_version.trim().is_empty()
            || module.charge_operator_version.trim().is_empty()
            || module.spin_operator_version.trim().is_empty()
            || module
                .torque_formula_version
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
            || module.state_revision != state.state_revision
            || module.spin_potential_volts != state.spin_potential_v
            || !valid_module_telemetry(&module.telemetry)
            || module.interface_fluxes.iter().any(|flux| {
                flux.source_id.trim().is_empty()
                    || flux_values(flux).any(|value| !value.is_finite())
            })
        {
            return Err(run_error(
                "coupled checkpoint accepted module shape is invalid",
            ));
        }
    }
    if checkpoint
        .charge_nonlinear_history
        .values()
        .flatten()
        .any(|value| !value.is_finite())
    {
        return Err(run_error("coupled checkpoint nonlinear history is invalid"));
    }
    let mut combined_torque = vec![[0.0; 3]; vector_count];
    let mut combined_oersted = None;
    for module in &checkpoint.accepted.modules {
        add_vector_field(&mut combined_torque, &module.transport_torque_per_s);
        if let Some(field) = &module.oersted_field_apm {
            let aggregate = combined_oersted.get_or_insert_with(|| vec![[0.0; 3]; vector_count]);
            add_vector_field(aggregate, field);
        }
    }
    if combined_torque != checkpoint.accepted.combined_transport_torque_per_s
        || combined_oersted != checkpoint.accepted.combined_oersted_field_apm
    {
        return Err(run_error(
            "coupled checkpoint aggregate transport fields are inconsistent",
        ));
    }
    Ok(())
}

fn flux_values(flux: &FdmSpinInterfaceFluxSnapshot) -> impl Iterator<Item = f64> + '_ {
    flux.incoming_longitudinal_apm2
        .iter()
        .chain(&flux.backflow_longitudinal_apm2)
        .chain(&flux.absorbed_transverse_apm2)
        .chain(&flux.spin_memory_loss_apm2)
        .chain(&flux.from_side_outgoing_apm2)
        .chain(&flux.to_side_transmitted_apm2)
        .chain(
            flux.sml_reservoir
                .as_ref()
                .into_iter()
                .flat_map(|reservoir| {
                    reservoir
                        .reservoir_potential_v
                        .iter()
                        .chain(&reservoir.normal_to_reservoir_apm2)
                        .chain(&reservoir.ferromagnet_to_reservoir_apm2)
                        .chain(&reservoir.reservoir_to_lattice_apm2)
                        .chain(std::iter::once(&reservoir.surface_power_w_per_m2))
                }),
        )
        .copied()
}

fn valid_module_telemetry(telemetry: &FdmSpinTransportTelemetry) -> bool {
    let required = [
        telemetry.charge_residual_l2,
        telemetry.charge_net_boundary_current_a,
        telemetry.charge_max_abs_divergence_a_per_m3,
        telemetry.spin_initial_residual_l2,
        telemetry.spin_final_residual_l2,
        telemetry.spin_scaled_residual,
        telemetry.spin_relative_balance_closure,
    ];
    let optional = [
        telemetry.scaled_charge_residual,
        telemetry.relative_charge_current_update,
        telemetry.relative_spin_potential_update,
        telemetry.transport_outer_error_ratio,
        telemetry.charge_balance_relative,
        telemetry.spin_balance_relative,
    ];
    !telemetry.convergence_reason.trim().is_empty()
        && !telemetry.preconditioner.trim().is_empty()
        && required.iter().all(|value| value.is_finite())
        && optional.iter().flatten().all(|value| value.is_finite())
}

impl FdmSpinTransportWorkflow {
    pub(crate) fn from_plan(plan: &FdmPlanIR) -> Result<Option<Self>, RunError> {
        if plan.spin_transport_plans.is_empty() {
            return Ok(None);
        }
        if plan.precision != fullmag_ir::ExecutionPrecision::Double {
            return Err(run_error(
                "spin transport runtime supports FDM CPU double only; precision fallback is forbidden",
            ));
        }
        let grid = GridShape::new(
            plan.grid.cells[0] as usize,
            plan.grid.cells[1] as usize,
            plan.grid.cells[2] as usize,
        )
        .map_err(engine_error("spin transport grid"))?;
        let cell_size = CellSize::new(plan.cell_size[0], plan.cell_size[1], plan.cell_size[2])
            .map_err(engine_error("spin transport cell size"))?;
        let mut transient_states = BTreeMap::new();
        let mut charge_nonlinear_history = BTreeMap::new();
        for resolved in &plan.spin_transport_plans {
            if resolved.resolved_discretization != fullmag_ir::BackendTarget::Fdm
                || resolved.resolved_device != fullmag_ir::ExecutionDevice::Cpu
                || resolved.resolved_precision != fullmag_ir::ExecutionPrecision::Double
            {
                return Err(run_error(format!(
                    "spin transport '{}' resolved to an unsupported lane; runtime fallback is forbidden",
                    resolved.module_id
                )));
            }
            if resolved.fdm_cpu_double.as_ref().is_some_and(|descriptor| {
                descriptor.realization == fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1
            }) && (resolved.requested_execution.discretization != fullmag_ir::BackendTarget::Fdm
                || resolved.requested_execution.device != fullmag_ir::ExecutionDevice::Cpu
                || resolved.requested_execution.precision != fullmag_ir::ExecutionPrecision::Double
                || resolved.requested_execution.execution_mode != fullmag_ir::ExecutionMode::Strict
                || resolved.fdm_cpu_double.as_ref().is_none_or(|descriptor| {
                    descriptor.enclosing_execution_mode != fullmag_ir::ExecutionMode::Strict
                })
                || resolved.resolved_coupling != fullmag_ir::TransportCouplingIR::OneWay)
            {
                return Err(run_error(format!(
                    "spin transport '{}' native_m1_v1 plan is not explicit FDM/CPU/double/strict one-way under enclosing strict mode; fallback is forbidden",
                    resolved.module_id
                )));
            }
            if let Some(descriptor) = resolved.fdm_cpu_double_transient.as_ref() {
                validate_transient_descriptor(descriptor, grid.cell_count(), &resolved.module_id)?;
                transient_states.insert(
                    resolved.module_id.clone(),
                    TransientSpinState {
                        spin_potential_v: vec![[0.0; 3]; grid.cell_count()],
                        previous_spin_potential_v: None,
                        time_s: 0.0,
                        previous_dt_s: None,
                        state_revision: 0,
                    },
                );
                charge_nonlinear_history.insert(resolved.module_id.clone(), Vec::new());
                continue;
            }
            match (
                resolved.fdm_cpu_double.as_ref(),
                resolved.fdm_cpu_double_reciprocal.as_ref(),
            ) {
                (Some(descriptor), None) => {
                    validate_descriptor(descriptor, grid.cell_count(), &resolved.module_id)?
                }
                (None, Some(descriptor)) => {
                    validate_coupled_descriptor(descriptor, grid.cell_count(), &resolved.module_id)?;
                    if descriptor.spin_boundaries.iter().any(|boundary| {
                        boundary.condition == ResolvedSpinBoundaryConditionIR::HomogeneousSpinPotentialGradient
                    }) && (resolved.requested_execution.discretization != fullmag_ir::BackendTarget::Fdm
                        || resolved.requested_execution.device != fullmag_ir::ExecutionDevice::Cpu
                        || resolved.requested_execution.precision != fullmag_ir::ExecutionPrecision::Double
                        || resolved.requested_execution.execution_mode != fullmag_ir::ExecutionMode::Strict
                        || resolved.resolved_execution_mode != fullmag_ir::ExecutionMode::Strict
                        || resolved.resolved_coupling != fullmag_ir::TransportCouplingIR::Bidirectional)
                    {
                        return Err(run_error("homogeneous spin-potential gradient requires explicit reciprocal M2 FDM/CPU/double/strict; fallback is forbidden"));
                    }
                    let magnetic_mask_matches = match plan.active_mask.as_ref() {
                        Some(mask) => mask.len() == grid.cell_count()
                            && mask == &descriptor.magnetic_active_mask,
                        None => descriptor.magnetic_active_mask.iter().all(|active| *active),
                    };
                    if !magnetic_mask_matches {
                        return Err(run_error("M2 descriptor magnetic mask differs from the resolved FDM magnetic domain"));
                    }
                }
                _ => {
                    return Err(run_error(format!(
                        "spin transport '{}' must carry exactly one FDM CPU-double descriptor",
                        resolved.module_id
                    )))
                }
            }
        }
        let next_dt_s = plan
            .adaptive_timestep
            .as_ref()
            .and_then(|adaptive| adaptive.dt_initial)
            .or(plan.fixed_timestep)
            .unwrap_or(1.0e-15);
        // A steady one-way transport workflow never emits a coupled restart
        // checkpoint.  Keep a deterministic inert identity for that lane and
        // only require the full identity contract for reciprocal/transient
        // workflows that can actually be serialized and restored.
        let checkpoint_identity = if plan.spin_transport_plans.iter().any(|resolved| {
            resolved.fdm_cpu_double_transient.is_some()
                || resolved.fdm_cpu_double_reciprocal.is_some()
        }) {
            checkpoint_identity(plan)?
        } else {
            inert_checkpoint_identity()
        };
        let mut static_charge_cache = StaticChargeCache::default();
        for resolved in &plan.spin_transport_plans {
            if let Some(descriptor) = resolved.fdm_cpu_double.as_ref() {
                static_charge_cache.descriptor_digest(
                    &resolved.module_id,
                    grid,
                    cell_size,
                    descriptor,
                );
            } else if let Some(transient) = resolved.fdm_cpu_double_transient.as_ref() {
                static_charge_cache.descriptor_digest(
                    &resolved.module_id,
                    grid,
                    cell_size,
                    &transient.steady_operator,
                );
            }
        }
        Ok(Some(Self {
            grid,
            cell_size,
            plans: plan.spin_transport_plans.clone(),
            next_revision: 1,
            refresh_count: 0,
            accepted: None,
            attempt_checkpoint: None,
            transient_states,
            transient_attempt_origin: None,
            transient_candidates: BTreeMap::new(),
            transient_stage_one_residuals: BTreeMap::new(),
            accepted_steps: 0,
            rejected_steps: 0,
            rollback_count: 0,
            error_controller: TransientErrorControllerState {
                next_dt_s,
                last_normalized_error: 0.0,
            },
            checkpoint_identity,
            charge_nonlinear_history,
            telemetry_cursor: 0,
            static_charge_cache,
            #[cfg(test)]
            coupled_failure_injection: None,
        }))
    }

    pub(crate) fn begin_attempt(&mut self) -> Result<(), RunError> {
        if self.attempt_checkpoint.is_some() {
            return Err(run_error("spin transport step attempt is already active"));
        }
        self.attempt_checkpoint = Some((self.next_revision, self.refresh_count));
        self.transient_attempt_origin = Some(self.transient_states.clone());
        self.transient_candidates.clear();
        self.transient_stage_one_residuals.clear();
        Ok(())
    }

    pub(crate) fn has_transient(&self) -> bool {
        self.plans
            .iter()
            .any(|resolved| resolved.fdm_cpu_double_transient.is_some())
    }

    #[cfg(test)]
    pub(crate) fn evaluate_stage(
        &mut self,
        magnetization: &[[f64; 3]],
        stage_time_s: f64,
    ) -> Result<FdmSpinTransportEvaluation, RunError> {
        self.evaluate_stage_with_lte(magnetization, stage_time_s, None, None)
    }

    pub(crate) fn evaluate_stage_with_lte(
        &mut self,
        magnetization: &[[f64; 3]],
        stage_time_s: f64,
        stage_error_budget: Option<TransportStageErrorBudget<'_>>,
        previous_stage: Option<&FdmSpinTransportEvaluation>,
    ) -> Result<FdmSpinTransportEvaluation, RunError> {
        self.evaluate_stage_internal(
            magnetization,
            stage_time_s,
            stage_error_budget,
            previous_stage,
            None,
        )
    }

    pub(crate) fn evaluate_coupled_ars_stage(
        &mut self,
        magnetization: &[[f64; 3]],
        stage_time_s: f64,
        dt_s: f64,
        stage: CoupledImexArk2Stage,
        previous_stage: Option<&FdmSpinTransportEvaluation>,
    ) -> Result<FdmSpinTransportEvaluation, RunError> {
        self.evaluate_stage_internal(
            magnetization,
            stage_time_s,
            None,
            previous_stage,
            Some((stage, dt_s)),
        )
    }

    fn evaluate_stage_internal(
        &mut self,
        magnetization: &[[f64; 3]],
        stage_time_s: f64,
        stage_error_budget: Option<TransportStageErrorBudget<'_>>,
        previous_stage: Option<&FdmSpinTransportEvaluation>,
        coupled_stage: Option<(CoupledImexArk2Stage, f64)>,
    ) -> Result<FdmSpinTransportEvaluation, RunError> {
        if magnetization.len() != self.grid.cell_count()
            || magnetization
                .iter()
                .flatten()
                .any(|value| !value.is_finite())
        {
            return Err(run_error(
                "spin transport stage magnetization must be finite and match the FDM grid",
            ));
        }
        if !stage_time_s.is_finite() || stage_time_s < 0.0 {
            return Err(run_error(
                "spin transport stage time must be finite and non-negative",
            ));
        }
        let mut modules = Vec::with_capacity(self.plans.len());
        let mut combined_torque = vec![[0.0; 3]; self.grid.cell_count()];
        let mut combined_oersted: Option<Vec<[f64; 3]>> = None;
        for resolved in &self.plans {
            let module = if let Some(descriptor) = resolved.fdm_cpu_double_transient.as_ref() {
                let origin = self
                    .transient_attempt_origin
                    .as_ref()
                    .and_then(|states| states.get(&resolved.module_id))
                    .ok_or_else(|| {
                        run_error("transient stage evaluation requires an active transaction")
                    })?;
                let (stage, dt_s) = coupled_stage.ok_or_else(|| {
                    run_error("transient spin requires a canonical coupled ARS stage identity")
                })?;
                let stage_one_residual = self
                    .transient_stage_one_residuals
                    .get(&resolved.module_id)
                    .cloned();
                let prior_candidate = self.transient_candidates.get(&resolved.module_id).cloned();
                let (snapshot, candidate) = solve_transient_module(
                    self.grid,
                    self.cell_size,
                    resolved,
                    descriptor,
                    magnetization,
                    origin,
                    stage_time_s,
                    dt_s,
                    stage,
                    stage_one_residual.as_deref(),
                    prior_candidate.as_ref(),
                    &mut self.static_charge_cache,
                    #[cfg(test)]
                    self.coupled_failure_injection,
                    #[cfg(not(test))]
                    None,
                )?;
                if let Some(residual) = candidate.stage_one_residual {
                    self.transient_stage_one_residuals
                        .insert(resolved.module_id.clone(), residual);
                }
                self.transient_candidates
                    .insert(resolved.module_id.clone(), candidate.state);
                snapshot
            } else if let Some(descriptor) = resolved.fdm_cpu_double.as_ref() {
                solve_module(
                    self.grid,
                    self.cell_size,
                    resolved,
                    descriptor,
                    magnetization,
                    stage_time_s,
                    &mut self.static_charge_cache,
                )?
            } else {
                let descriptor = resolved
                    .fdm_cpu_double_reciprocal
                    .as_ref()
                    .expect("exactly one descriptor was validated during workflow construction");
                let accepted = self.accepted.as_ref().and_then(|evaluation| {
                    evaluation
                        .modules
                        .iter()
                        .find(|module| module.module_id == resolved.module_id)
                });
                let previous_module = previous_stage.and_then(|evaluation| {
                    evaluation
                        .modules
                        .iter()
                        .find(|module| module.module_id == resolved.module_id)
                });
                solve_coupled_module(
                    self.grid,
                    self.cell_size,
                    resolved,
                    descriptor,
                    magnetization,
                    stage_time_s,
                    accepted,
                    stage_error_budget,
                    previous_module,
                )?
            };
            add_vector_field(&mut combined_torque, &module.transport_torque_per_s);
            if let Some(field) = &module.oersted_field_apm {
                let aggregate =
                    combined_oersted.get_or_insert_with(|| vec![[0.0; 3]; self.grid.cell_count()]);
                add_vector_field(aggregate, field);
            }
            modules.push(module);
        }
        let evaluation = FdmSpinTransportEvaluation {
            revision: self.next_revision,
            evaluated_time_s: stage_time_s,
            refresh_count: self.refresh_count + 1,
            modules,
            combined_transport_torque_per_s: combined_torque,
            combined_oersted_field_apm: combined_oersted,
        };
        self.next_revision = self.next_revision.saturating_add(1);
        self.refresh_count = self.refresh_count.saturating_add(1);
        Ok(evaluation)
    }

    pub(crate) fn commit(
        &mut self,
        evaluation: FdmSpinTransportEvaluation,
    ) -> Result<(), RunError> {
        #[cfg(test)]
        if self.coupled_failure_injection == Some(CoupledFailureInjection::WorkflowCommit) {
            return Err(run_error("injected coupled workflow commit failure"));
        }
        if evaluation.revision == 0 || evaluation.revision >= self.next_revision {
            return Err(run_error(
                "cannot commit a spin transport evaluation that was not produced by this workflow",
            ));
        }
        if self
            .accepted
            .as_ref()
            .is_some_and(|accepted| accepted.revision >= evaluation.revision)
        {
            return Err(run_error(
                "spin transport accepted revisions must be strictly increasing",
            ));
        }
        self.accepted = Some(evaluation);
        for (module_id, state) in std::mem::take(&mut self.transient_candidates) {
            self.transient_states.insert(module_id, state);
        }
        self.transient_attempt_origin = None;
        self.transient_stage_one_residuals.clear();
        self.attempt_checkpoint = None;
        self.accepted_steps = self.accepted_steps.saturating_add(1);
        self.telemetry_cursor = self.telemetry_cursor.saturating_add(1);
        Ok(())
    }

    /// Discard uncommitted stage evaluations. Accepted state is immutable
    /// until a newer evaluation is explicitly committed.
    pub(crate) fn rollback(&mut self) {
        let rolled_back =
            if let Some((next_revision, refresh_count)) = self.attempt_checkpoint.take() {
                self.next_revision = next_revision;
                self.refresh_count = refresh_count;
                true
            } else {
                false
            };
        self.transient_attempt_origin = None;
        self.transient_candidates.clear();
        self.transient_stage_one_residuals.clear();
        if rolled_back {
            self.rollback_count = self.rollback_count.saturating_add(1);
        }
    }

    pub(crate) fn accepted(&self) -> Option<&FdmSpinTransportEvaluation> {
        self.accepted.as_ref()
    }

    pub(crate) fn accepted_steps(&self) -> u64 {
        self.accepted_steps
    }

    pub(crate) fn rejected_steps(&self) -> u64 {
        self.rejected_steps
    }

    pub(crate) fn absorb_rollback_telemetry(&mut self, trial: &Self) {
        self.rollback_count = self.rollback_count.max(trial.rollback_count);
    }

    pub(crate) fn set_step_counters(&mut self, accepted_steps: u64, rejected_steps: u64) {
        self.accepted_steps = accepted_steps;
        self.rejected_steps = rejected_steps;
    }

    pub(crate) fn set_error_controller(&mut self, next_dt_s: f64, normalized_error: f64) {
        self.error_controller = TransientErrorControllerState {
            next_dt_s,
            last_normalized_error: normalized_error,
        };
    }

    pub(crate) fn coupled_checkpoint(
        &self,
        magnetization: &[[f64; 3]],
        previous_magnetization: &[[f64; 3]],
        previous_dt_s: f64,
        thermal_seed: u64,
        thermal_counter: u64,
    ) -> Result<FdmCoupledCheckpoint, RunError> {
        let accepted = self
            .accepted
            .clone()
            .ok_or_else(|| run_error("coupled checkpoint requires accepted transport state"))?;
        if magnetization.len() != self.grid.cell_count()
            || previous_magnetization.len() != self.grid.cell_count()
            || !previous_dt_s.is_finite()
            || previous_dt_s <= 0.0
        {
            return Err(run_error(
                "coupled checkpoint magnetization/history shape is invalid",
            ));
        }
        let mut checkpoint = FdmCoupledCheckpoint {
            schema: "fullmag.fdm.coupled_m3_checkpoint.v1".into(),
            problem_ir_abi: "fullmag.problem_ir.v1".into(),
            scalar_layout: "f64".into(),
            vector_layout: "aos_xyz".into(),
            endianness: "little".into(),
            formula_version: "transient_spin_balance.fullmag.v1".into(),
            integrator_version: "coupled_imex_ark2.v1".into(),
            integrator_implementation_revision: "imex_ars_232_step_doubling.fullmag.v1".into(),
            identity: self.checkpoint_identity.clone(),
            magnetization: magnetization.to_vec(),
            previous_magnetization: previous_magnetization.to_vec(),
            time_s: accepted.evaluated_time_s,
            previous_dt_s,
            accepted,
            transient_states: self.transient_states.clone(),
            next_revision: self.next_revision,
            refresh_count: self.refresh_count,
            accepted_steps: self.accepted_steps,
            rejected_steps: self.rejected_steps,
            rollback_count: self.rollback_count,
            error_controller: self.error_controller,
            charge_nonlinear_history: self.charge_nonlinear_history.clone(),
            telemetry_cursor: self.telemetry_cursor,
            thermal_rng_algorithm: "counter_hash_box_muller.fullmag.v1".into(),
            thermal_seed,
            thermal_counter,
            payload_sha256: String::new(),
        };
        checkpoint.payload_sha256 = coupled_checkpoint_payload_sha256(&checkpoint)?;
        Ok(checkpoint)
    }

    pub(crate) fn restore_coupled_checkpoint(
        &mut self,
        checkpoint: FdmCoupledCheckpoint,
    ) -> Result<FdmCoupledCheckpoint, RunError> {
        compare_checkpoint_identity(&checkpoint.identity, &self.checkpoint_identity)?;
        let count = self.grid.cell_count();
        validate_complete_coupled_checkpoint(&checkpoint, count)?;
        let expected_modules = self
            .plans
            .iter()
            .map(checkpoint_module_contract_from_plan)
            .collect::<Result<Vec<_>, _>>()?;
        compare_checkpoint_module_contracts(&checkpoint.accepted.modules, &expected_modules)?;
        if checkpoint
            .transient_states
            .keys()
            .ne(self.transient_states.keys())
            || checkpoint
                .charge_nonlinear_history
                .keys()
                .ne(self.charge_nonlinear_history.keys())
        {
            return Err(run_error(
                "coupled checkpoint state/history identity is invalid",
            ));
        }
        self.accepted = Some(checkpoint.accepted.clone());
        self.transient_states = checkpoint.transient_states.clone();
        self.next_revision = checkpoint.next_revision;
        self.refresh_count = checkpoint.refresh_count;
        self.accepted_steps = checkpoint.accepted_steps;
        self.rejected_steps = checkpoint.rejected_steps;
        self.rollback_count = checkpoint.rollback_count;
        self.error_controller = checkpoint.error_controller;
        self.charge_nonlinear_history = checkpoint.charge_nonlinear_history.clone();
        self.telemetry_cursor = checkpoint.telemetry_cursor;
        self.attempt_checkpoint = None;
        self.transient_attempt_origin = None;
        self.transient_candidates.clear();
        self.transient_stage_one_residuals.clear();
        self.static_charge_cache.clear_entries();
        Ok(checkpoint)
    }

    #[cfg(test)]
    pub(crate) fn inject_coupled_failure(&mut self, failure: CoupledFailureInjection) {
        self.coupled_failure_injection = Some(failure);
    }

    #[cfg(test)]
    pub(crate) fn static_charge_cache_stats(&self) -> (u64, u64) {
        (
            self.static_charge_cache.charge_solve_count,
            self.static_charge_cache.charge_cache_hit_count,
        )
    }

    pub(crate) fn normalized_coupled_difference(
        &self,
        other: &Self,
        left_magnetization: &[[f64; 3]],
        right_magnetization: &[[f64; 3]],
        atol: f64,
        rtol: f64,
    ) -> Result<f64, RunError> {
        let left = self
            .accepted
            .as_ref()
            .ok_or_else(|| run_error("full transient trial has no accepted state"))?;
        let right = other
            .accepted
            .as_ref()
            .ok_or_else(|| run_error("half-step transient trial has no accepted state"))?;
        let mut max_error = 0.0_f64;
        if left_magnetization.len() != right_magnetization.len() {
            return Err(run_error("coupled trial magnetization shape mismatch"));
        }
        max_error = max_error.max(normalized_observable_difference(
            "magnetization",
            &left_magnetization
                .iter()
                .flatten()
                .copied()
                .collect::<Vec<_>>(),
            &right_magnetization
                .iter()
                .flatten()
                .copied()
                .collect::<Vec<_>>(),
            1.0,
            atol,
            rtol,
        )?);
        if left.modules.len() != right.modules.len() {
            return Err(run_error("coupled trial module count mismatch"));
        }
        for left_module in &left.modules {
            let right_module = right
                .modules
                .iter()
                .find(|module| module.module_id == left_module.module_id)
                .ok_or_else(|| run_error("transient trial module identity mismatch"))?;
            if left_module.current_source_id != right_module.current_source_id
                || left_module.constitutive_version != right_module.constitutive_version
                || left_module.charge_operator_version != right_module.charge_operator_version
                || left_module.spin_operator_version != right_module.spin_operator_version
                || left_module.torque_formula_version != right_module.torque_formula_version
                || left_module.operator_revision != right_module.operator_revision
            {
                return Err(run_error(
                    "coupled trial operator/source/cache identity mismatch",
                ));
            }
            macro_rules! compare_family {
                ($left:expr, $right:expr, $label:literal, $unit_floor:expr) => {{
                    let left_values: Vec<f64> = $left;
                    let right_values: Vec<f64> = $right;
                    max_error = max_error.max(normalized_observable_difference(
                        $label,
                        &left_values,
                        &right_values,
                        $unit_floor,
                        atol,
                        rtol,
                    )?);
                }};
            }
            compare_family!(
                left_module.potential_volts.clone(),
                right_module.potential_volts.clone(),
                "charge potential V",
                1.0e-15
            );
            compare_family!(
                left_module
                    .current_density_apm2
                    .iter()
                    .flatten()
                    .copied()
                    .collect(),
                right_module
                    .current_density_apm2
                    .iter()
                    .flatten()
                    .copied()
                    .collect(),
                "charge current A_per_m2",
                1.0e-12
            );
            compare_family!(
                left_module
                    .spin_potential_volts
                    .iter()
                    .flatten()
                    .copied()
                    .collect(),
                right_module
                    .spin_potential_volts
                    .iter()
                    .flatten()
                    .copied()
                    .collect(),
                "spin potential V",
                1.0e-15
            );
            compare_family!(
                left_module
                    .spin_current_tensor_apm2
                    .iter()
                    .flatten()
                    .copied()
                    .collect(),
                right_module
                    .spin_current_tensor_apm2
                    .iter()
                    .flatten()
                    .copied()
                    .collect(),
                "spin current tensor A_per_m2",
                1.0e-12
            );
            compare_family!(
                left_module
                    .transport_torque_per_s
                    .iter()
                    .flatten()
                    .copied()
                    .collect(),
                right_module
                    .transport_torque_per_s
                    .iter()
                    .flatten()
                    .copied()
                    .collect(),
                "transport torque per_s",
                1.0e-12
            );
            match (
                &left_module.oersted_field_apm,
                &right_module.oersted_field_apm,
            ) {
                (Some(left), Some(right)) => compare_family!(
                    left.iter().flatten().copied().collect(),
                    right.iter().flatten().copied().collect(),
                    "Oersted field A_per_m",
                    1.0e-12
                ),
                (None, None) => {}
                _ => return Err(run_error("coupled trial Oersted cache presence mismatch")),
            }
            if left_module.interface_fluxes.len() != right_module.interface_fluxes.len() {
                return Err(run_error("coupled trial interface flux shape mismatch"));
            }
            for (left_flux, right_flux) in left_module
                .interface_fluxes
                .iter()
                .zip(&right_module.interface_fluxes)
            {
                if left_flux.source_id != right_flux.source_id {
                    return Err(run_error(
                        "coupled trial interface source identity mismatch",
                    ));
                }
                match (&left_flux.sml_reservoir, &right_flux.sml_reservoir) {
                    (Some(left), Some(right)) => {
                        compare_family!(
                            left.reservoir_potential_v
                                .into_iter()
                                .chain(left.normal_to_reservoir_apm2)
                                .chain(left.ferromagnet_to_reservoir_apm2)
                                .chain(left.reservoir_to_lattice_apm2)
                                .chain(std::iter::once(left.surface_power_w_per_m2))
                                .collect(),
                            right
                                .reservoir_potential_v
                                .into_iter()
                                .chain(right.normal_to_reservoir_apm2)
                                .chain(right.ferromagnet_to_reservoir_apm2)
                                .chain(right.reservoir_to_lattice_apm2)
                                .chain(std::iter::once(right.surface_power_w_per_m2))
                                .collect(),
                            "SML reservoir flux",
                            1.0e-12
                        );
                    }
                    (None, None) => {}
                    _ => return Err(run_error("coupled trial SML reservoir presence mismatch")),
                }
                compare_family!(
                    left_flux
                        .incoming_longitudinal_apm2
                        .into_iter()
                        .chain(left_flux.backflow_longitudinal_apm2)
                        .chain(left_flux.absorbed_transverse_apm2)
                        .chain(left_flux.spin_memory_loss_apm2)
                        .chain(left_flux.from_side_outgoing_apm2)
                        .chain(left_flux.to_side_transmitted_apm2)
                        .collect(),
                    right_flux
                        .incoming_longitudinal_apm2
                        .into_iter()
                        .chain(right_flux.backflow_longitudinal_apm2)
                        .chain(right_flux.absorbed_transverse_apm2)
                        .chain(right_flux.spin_memory_loss_apm2)
                        .chain(right_flux.from_side_outgoing_apm2)
                        .chain(right_flux.to_side_transmitted_apm2)
                        .collect(),
                    "interface flux A_per_m2",
                    1.0e-12
                );
            }
        }
        if self
            .transient_states
            .keys()
            .ne(other.transient_states.keys())
        {
            return Err(run_error(
                "coupled trial transient history identity mismatch",
            ));
        }
        for module_id in self.transient_states.keys() {
            let full = &self.transient_states[module_id];
            let half = &other.transient_states[module_id];
            if full.spin_potential_v.len() != half.spin_potential_v.len()
                || full.previous_spin_potential_v.is_some()
                    != half.previous_spin_potential_v.is_some()
                || (full.time_s - half.time_s).abs() > f64::EPSILON * full.time_s.abs().max(1.0)
                || full.previous_dt_s.is_none()
                || half.previous_dt_s.is_none()
            {
                return Err(run_error(
                    "coupled trial transient history/controller consistency mismatch",
                ));
            }
            let full_dt = full.previous_dt_s.expect("presence checked");
            let half_dt = half.previous_dt_s.expect("presence checked");
            if (full_dt - 2.0 * half_dt).abs() > 64.0 * f64::EPSILON * full_dt.abs().max(1.0)
                || half.state_revision != full.state_revision.saturating_add(1)
                || full
                    .previous_spin_potential_v
                    .as_ref()
                    .is_some_and(|values| values.iter().flatten().any(|value| !value.is_finite()))
                || half
                    .previous_spin_potential_v
                    .as_ref()
                    .is_some_and(|values| values.iter().flatten().any(|value| !value.is_finite()))
            {
                return Err(run_error(
                    "coupled trial transient history timestep/revision consistency mismatch",
                ));
            }
        }
        if other.accepted_steps != self.accepted_steps.saturating_add(1)
            || other.rejected_steps != self.rejected_steps
            || other.refresh_count != self.refresh_count.saturating_add(4)
            || other.next_revision != self.next_revision.saturating_add(4)
            || other.error_controller != self.error_controller
            || other.telemetry_cursor != self.telemetry_cursor.saturating_add(1)
            || other.charge_nonlinear_history != self.charge_nonlinear_history
        {
            return Err(run_error(
                "coupled trial counters/controller/warm-start consistency mismatch",
            ));
        }
        Ok(max_error)
    }
}

fn checkpoint_module_contract_from_plan(
    resolved: &fullmag_ir::ResolvedSpinTransportPlanIR,
) -> Result<CheckpointModuleContract, RunError> {
    let (charge_operator_version, spin_operator_version, torque_formula_version, operator_revision) =
        if let Some(transient) = &resolved.fdm_cpu_double_transient {
            let steady = &transient.steady_operator;
            (
                steady.charge_solver.operator_version.clone(),
                steady.spin_solver.operator_version.clone(),
                steady.torque_formula_version.clone(),
                0,
            )
        } else if let Some(steady) = &resolved.fdm_cpu_double {
            (
                steady.charge_solver.operator_version.clone(),
                steady.spin_solver.operator_version.clone(),
                steady.torque_formula_version.clone(),
                0,
            )
        } else if let Some(reciprocal) = &resolved.fdm_cpu_double_reciprocal {
            (
                reciprocal.operator_version.clone(),
                reciprocal.operator_version.clone(),
                reciprocal.torque_formula_version.clone(),
                descriptor_revision(reciprocal)?,
            )
        } else {
            return Err(run_error(format!(
                "spin transport '{}' has no executable checkpoint module contract",
                resolved.module_id
            )));
        };
    Ok(CheckpointModuleContract {
        module_id: resolved.module_id.clone(),
        current_source_id: resolved.current_source_id.clone(),
        constitutive_version: resolved.constitutive_version.clone(),
        charge_operator_version,
        spin_operator_version,
        torque_formula_version,
        operator_revision,
    })
}

fn normalized_observable_difference(
    label: &str,
    full: &[f64],
    half: &[f64],
    unit_floor: f64,
    atol: f64,
    rtol: f64,
) -> Result<f64, RunError> {
    if full.len() != half.len() {
        return Err(run_error(format!("coupled trial {label} shape mismatch")));
    }
    if !unit_floor.is_finite() || unit_floor <= 0.0 {
        return Err(run_error(format!(
            "coupled trial {label} unit scale is invalid"
        )));
    }
    let rms_scale = (full
        .iter()
        .chain(half)
        .map(|value| value * value)
        .sum::<f64>()
        / (full.len() + half.len()).max(1) as f64)
        .sqrt()
        .max(unit_floor);
    let sum = full
        .iter()
        .zip(half)
        .map(|(full, half)| {
            let scale = atol * rms_scale + rtol * full.abs().max(half.abs());
            (((half - full) / 3.0) / scale).powi(2)
        })
        .sum::<f64>();
    Ok((sum / full.len().max(1) as f64).sqrt())
}

fn validate_transient_descriptor(
    descriptor: &ResolvedFdmTransientSpinTransportIR,
    count: usize,
    module_id: &str,
) -> Result<(), RunError> {
    if descriptor.descriptor_schema != "fullmag.fdm.transient_spin_transport_descriptor.v1"
        || descriptor.transient_formula_version != "transient_spin_balance.fullmag.v1"
        || descriptor.integrator != fullmag_ir::CoupledSpinIntegratorIR::CoupledImexArk2
        || descriptor.integrator_version != "coupled_imex_ark2.v1"
    {
        return Err(run_error(format!(
            "spin transport '{module_id}' carries an incompatible transient formula/integrator descriptor"
        )));
    }
    validate_descriptor(&descriptor.steady_operator, count, module_id)?;
    if descriptor.steady_operator.realization
        == fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1
    {
        return Err(run_error(format!(
            "spin transport '{module_id}' native_m1_v1 does not execute transient M3 and cannot fall back"
        )));
    }
    if descriptor.spin_capacitance_as_per_v_m3.len() != count
        || descriptor.capacitance_formula_versions.len() != count
    {
        return Err(run_error(format!(
            "spin transport '{module_id}' transient capacitance fields do not match the FDM grid"
        )));
    }
    for cell in 0..count {
        if descriptor.steady_operator.spin_active_cells[cell]
            && (!descriptor.spin_capacitance_as_per_v_m3[cell].is_finite()
                || descriptor.spin_capacitance_as_per_v_m3[cell] <= 0.0
                || descriptor.capacitance_formula_versions[cell]
                    != fullmag_ir::DOS_ISOTROPIC_NONMAGNETIC_CAPACITANCE_FORMULA)
        {
            return Err(run_error(format!(
                "spin transport '{module_id}' transient capacitance/formula is invalid at active cell {cell}; expected '{}'",
                fullmag_ir::DOS_ISOTROPIC_NONMAGNETIC_CAPACITANCE_FORMULA
            )));
        }
    }
    Ok(())
}

fn validate_descriptor(
    descriptor: &ResolvedFdmSpinTransportIR,
    count: usize,
    module_id: &str,
) -> Result<(), RunError> {
    if descriptor.spin_boundaries.iter().any(|boundary| {
        boundary.condition == ResolvedSpinBoundaryConditionIR::HomogeneousSpinPotentialGradient
    }) {
        return Err(run_error("homogeneous spin-potential gradient requires reciprocal M2; M1 and transient M3 are unsupported"));
    }
    if descriptor.descriptor_schema != "fullmag.fdm.spin_transport_descriptor.v1" {
        return Err(run_error(format!(
            "spin transport '{module_id}' uses incompatible descriptor schema '{}'",
            descriptor.descriptor_schema
        )));
    }
    let lengths = [
        descriptor.charge_active_cells.len(),
        descriptor.charge_conductivity_spm.len(),
        descriptor.spin_active_cells.len(),
        descriptor.spin_conductivity_spm.len(),
        descriptor.polarization_p.len(),
        descriptor.theta_sh.len(),
        descriptor.reactions.len(),
        descriptor.region_ids.len(),
        descriptor.torque_target_cells.len(),
        descriptor.saturation_magnetization_apm.len(),
    ];
    if lengths.iter().any(|length| *length != count) {
        return Err(run_error(format!(
            "spin transport '{module_id}' descriptor fields do not match the FDM grid"
        )));
    }
    let legacy_resolved_masks = descriptor.transport_active_mask.is_empty()
        && descriptor.magnetic_active_mask.is_empty()
        && descriptor.torque_target_masks.is_empty();
    if !legacy_resolved_masks {
        for (name, mask) in [
            ("transport_active_mask", &descriptor.transport_active_mask),
            ("magnetic_active_mask", &descriptor.magnetic_active_mask),
        ] {
            if mask.len() != count {
                return Err(run_error(format!(
                    "spin transport '{module_id}' resolved mask '{name}' does not match the FDM grid"
                )));
            }
        }
        for target in &descriptor.torque_target_masks {
            if target.active_mask.len() != count {
                return Err(run_error(format!(
                    "spin transport '{module_id}' resolved mask for torque target '{}' does not match the FDM grid",
                    target.torque_module_id
                )));
            }
        }
    }
    if !legacy_resolved_masks {
        let mut union = vec![false; count];
        for target in &descriptor.torque_target_masks {
            for (aggregate, selected) in union.iter_mut().zip(&target.active_mask) {
                *aggregate |= *selected;
            }
        }
        if union != descriptor.torque_target_cells {
            return Err(run_error(format!(
                "spin transport '{module_id}' torque target mask union does not match torque_target_cells"
            )));
        }
    }
    if descriptor.charge_boundaries.len() != 6 || descriptor.spin_boundaries.len() != 6 {
        return Err(run_error(format!(
            "spin transport '{module_id}' descriptor must resolve all six charge and spin boundary faces"
        )));
    }
    if descriptor.realization == fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1 {
        if descriptor.spin_solver.engine != "native_m1_v1"
            || descriptor.charge_solver.engine != "cg"
            || descriptor.enclosing_execution_mode != fullmag_ir::ExecutionMode::Strict
        {
            return Err(run_error(format!(
                "spin transport '{module_id}' native realization requires explicit native_m1_v1/cg engines and enclosing strict mode"
            )));
        }
        if descriptor.spin_boundaries.iter().any(|boundary| {
            matches!(
                boundary.condition,
                ResolvedSpinBoundaryConditionIR::SpecifiedOutwardFlux { .. }
                    | ResolvedSpinBoundaryConditionIR::HomogeneousSpinPotentialGradient
                    | ResolvedSpinBoundaryConditionIR::PeriodicSpin
            )
        }) {
            return Err(run_error(format!(
                "spin transport '{module_id}' native_m1_v1 rejects specified spin flux, homogeneous spin-potential gradient and periodic boundaries"
            )));
        }
        if descriptor.interfaces.iter().any(|interface| {
            matches!(
                &interface.law,
                ResolvedSpinInterfaceLawIR::MixingConductance {
                    g_sml_spm2,
                    spin_memory_loss,
                    ..
                } if *g_sml_spm2 != 0.0 || spin_memory_loss.is_some()
            )
        }) {
            return Err(run_error(format!(
                "spin transport '{module_id}' native_m1_v1 rejects SML"
            )));
        }
        let density_boundary_count = descriptor
            .charge_boundaries
            .iter()
            .filter(|boundary| {
                matches!(
                    boundary.condition,
                    ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity { .. }
                )
            })
            .count();
        if density_boundary_count > 0 && descriptor.specified_current_faces.is_empty() {
            return Err(run_error(format!(
                "spin transport '{module_id}' native_m1_v1 density BC has no planner-resolved external faces"
            )));
        }
    }
    Ok(())
}

fn validate_coupled_descriptor(
    descriptor: &ResolvedFdmCoupledSpinTransportIR,
    count: usize,
    module_id: &str,
) -> Result<(), RunError> {
    if descriptor.descriptor_schema != "fullmag.fdm.coupled_spin_transport_descriptor.v2" {
        return Err(run_error(format!(
            "spin transport '{module_id}' uses incompatible coupled descriptor schema '{}'",
            descriptor.descriptor_schema
        )));
    }
    let lengths = [
        descriptor.active_cells.len(),
        descriptor.magnetic_active_mask.len(),
        descriptor.reciprocal_materials.len(),
        descriptor.reactions.len(),
        descriptor.region_ids.len(),
        descriptor.torque_target_cells.len(),
        descriptor.saturation_magnetization_apm.len(),
    ];
    if lengths.iter().any(|length| *length != count)
        || descriptor.charge_boundaries.len() != 6
        || descriptor.spin_boundaries.len() != 6
    {
        return Err(run_error(format!(
            "spin transport '{module_id}' coupled descriptor does not match the FDM grid"
        )));
    }
    for cell in 0..count {
        if descriptor.magnetic_active_mask[cell] && !descriptor.active_cells[cell]
            || descriptor.torque_target_cells[cell] && !descriptor.magnetic_active_mask[cell]
        {
            return Err(run_error(format!("spin transport '{module_id}' coupled magnetic/torque masks are inconsistent at cell {cell}")));
        }
        if descriptor.active_cells[cell] && !descriptor.magnetic_active_mask[cell] {
            let material = &descriptor.reciprocal_materials[cell];
            let reaction = &descriptor.reactions[cell];
            if material.polarization_p != 0.0
                || material.sigma_parallel_spm != material.sigma_perpendicular_spm
                || material.sigma_ahe_spm != 0.0
                || reaction.exchange_m.is_some()
                || reaction.dephasing_m.is_some()
            {
                return Err(run_error(format!("spin transport '{module_id}' coupled nonmagnetic cell {cell} has magnetic coefficients")));
            }
        }
    }
    for interface in &descriptor.interfaces {
        let from = interface.from_cell as usize;
        let to = interface.to_cell as usize;
        if from >= count || to >= count || !descriptor.active_cells[from] || !descriptor.active_cells[to] || !descriptor.magnetic_active_mask[to] {
            return Err(run_error(format!("spin transport '{module_id}' coupled interface has no magnetic target")));
        }
    }
    if descriptor.constitutive_version != "transport_constitutive.reciprocal.fullmag.v1"
        || descriptor.operator_version != "fdm_coupled_charge_spin_fv_block_gmres.v1"
        || descriptor.physical_residual_version != "transport_balance_integrated_l2.v1"
    {
        return Err(run_error(format!(
            "spin transport '{module_id}' coupled descriptor carries unsupported formula versions"
        )));
    }
    Ok(())
}

fn solve_coupled_module(
    grid: GridShape,
    cell_size: CellSize,
    resolved: &fullmag_ir::ResolvedSpinTransportPlanIR,
    descriptor: &ResolvedFdmCoupledSpinTransportIR,
    magnetization: &[[f64; 3]],
    stage_time_s: f64,
    accepted: Option<&FdmSpinTransportModuleSnapshot>,
    stage_error_budget: Option<TransportStageErrorBudget<'_>>,
    previous_stage: Option<&FdmSpinTransportModuleSnapshot>,
) -> Result<FdmSpinTransportModuleSnapshot, RunError> {
    let state_revision = state_revision(magnetization);
    let operator_revision = descriptor_revision(descriptor)?;
    let evaluated_envelope_multiplier =
        source_envelope_multiplier(descriptor.time_envelope.as_ref(), stage_time_s)?;
    let materials = CoupledChargeSpinMaterialFields {
        magnetic_active_mask: descriptor.magnetic_active_mask.clone(),
        reciprocal: descriptor
            .reciprocal_materials
            .iter()
            .map(|material| ReciprocalConstitutiveMaterial {
                sigma_s_per_m: material.sigma_spm,
                sigma_spin_s_per_m: material.sigma_spin_spm,
                sigma_parallel_s_per_m: material.sigma_parallel_spm,
                sigma_perpendicular_s_per_m: material.sigma_perpendicular_spm,
                sigma_ahe_s_per_m: material.sigma_ahe_spm,
                polarization: material.polarization_p,
                spin_hall_angle: material.theta_sh,
            })
            .collect(),
        magnetization: magnetization.to_vec(),
        reactions: descriptor
            .reactions
            .iter()
            .map(|reaction| SpinReactionLengths {
                spin_flip_m: reaction.spin_flip_m,
                exchange_m: reaction.exchange_m,
                dephasing_m: reaction.dephasing_m,
            })
            .collect(),
    };
    let mut problem = CoupledChargeSpinProblem::new(
        grid,
        cell_size,
        materials,
        Some(descriptor.active_cells.clone()),
        CoupledChargeSpinBoundaryConditions {
            charge: charge_boundary_conditions(
                &descriptor.charge_boundaries,
                evaluated_envelope_multiplier,
            )?,
            spin: spin_boundary_conditions(&descriptor.spin_boundaries)?,
        },
    )
    .map_err(engine_error("coupled charge-spin materialization"))?
    .with_revisions(state_revision, operator_revision);
    if descriptor.torque_target_cells.iter().any(|target| *target) {
        problem = problem
            .with_torque_targets(SpinTorqueTargets {
                target_cells: descriptor.torque_target_cells.clone(),
                saturation_magnetization_a_per_m: descriptor.saturation_magnetization_apm.clone(),
                gamma_e_rad_per_s_t: descriptor.gamma_e_rad_per_s_t,
            })
            .map_err(engine_error("coupled charge-spin torque targets"))?;
    }
    if !descriptor.interfaces.is_empty() {
        let interfaces = materialize_interfaces(&descriptor.interfaces, magnetization)?;
        problem = problem
            .with_interfaces(descriptor.region_ids.clone(), interfaces)
            .map_err(engine_error("coupled charge-spin interfaces"))?;
    }
    let warm_start = accepted
        .filter(|snapshot| {
            snapshot.state_revision == state_revision
                && snapshot.operator_revision == operator_revision
        })
        .map(|snapshot| CoupledChargeSpinWarmStart {
            state_revision,
            operator_revision,
            potential_volts: snapshot.potential_volts.clone(),
            spin_potential_volts: snapshot.spin_potential_volts.clone(),
        });
    let config = CoupledChargeSpinSolverConfig {
        relative_tolerance: descriptor.linear_solver.relative_tolerance,
        absolute_tolerance: descriptor.linear_solver.absolute_tolerance,
        max_linear_iterations: descriptor.linear_solver.max_iterations as usize,
        gmres_restart: descriptor.nonlinear_solver.gmres_restart as usize,
        max_picard_iterations: descriptor.nonlinear_solver.max_picard_iterations as usize,
        relative_update_tolerance: descriptor.nonlinear_solver.relative_update_tolerance,
    };
    let solution = match stage_error_budget {
        Some(budget) => {
            let previous = previous_stage.ok_or_else(|| {
                run_error("corrected M2 stage requires the preceding transport-stage torque")
            })?;
            problem.solve_with_outer_error_budget(
                config,
                warm_start.as_ref(),
                &CoupledTransportOuterErrorBudget {
                    dt_s: budget.dt_s,
                    embedded_error_m: budget.embedded_error_m,
                    frozen_cells: budget.frozen_cells,
                    eta_transport: descriptor.nonlinear_solver.eta_transport,
                    previous_transport_torque_per_s: previous.transport_torque_per_s.clone(),
                },
            )
        }
        None => problem.solve(config, warm_start.as_ref()),
    }
    .map_err(engine_error("coupled charge-spin solve"))?;
    let tensors = solution
        .cell_spin_current_density_a_per_m2
        .iter()
        .map(|tensor| {
            [
                tensor[0][0],
                tensor[0][1],
                tensor[0][2],
                tensor[1][0],
                tensor[1][1],
                tensor[1][2],
                tensor[2][0],
                tensor[2][1],
                tensor[2][2],
            ]
        })
        .collect();
    let interface_fluxes = solution
        .interface_observations
        .iter()
        .map(|observation| interface_snapshot(observation, &descriptor.interfaces))
        .collect::<Result<Vec<_>, RunError>>()?;
    let spin_reaction_channels = reaction_channels_snapshot(&solution.reaction_channels);
    let oersted_field_apm = descriptor
        .oersted_source_bound
        .then(|| {
            biot_savart_midpoint_field(
                grid,
                cell_size,
                &descriptor.active_cells,
                &solution.cell_charge_current_density_a_per_m2,
            )
            .map_err(engine_error("coupled midpoint Oersted solve"))
        })
        .transpose()?;
    Ok(FdmSpinTransportModuleSnapshot {
        module_id: resolved.module_id.clone(),
        current_source_id: resolved.current_source_id.clone(),
        runtime_owner: "fdm_cpu_rust_coupled_transport_reference_v1".into(),
        transport_realization: "rust_reference_v1".into(),
        fallback_used: false,
        potential_volts: solution.potential_volts,
        current_density_apm2: solution.cell_charge_current_density_a_per_m2,
        charge_face_current: None,
        charge_interface_observations: Vec::new(),
        spin_potential_volts: solution.spin_potential_volts,
        spin_current_tensor_apm2: tensors,
        spin_face_current: None,
        spin_reaction_channels: Some(spin_reaction_channels),
        interface_fluxes,
        transport_torque_per_s: solution.transport_gilbert_torque_per_s,
        oersted_field_apm,
        oersted_closure_provenance: None,
        telemetry: FdmSpinTransportTelemetry {
            charge_iterations: 0,
            charge_residual_l2: solution.telemetry.scaled_charge_residual,
            charge_net_boundary_current_a: solution.telemetry.charge_net_boundary_current_a,
            charge_max_abs_divergence_a_per_m3: solution
                .telemetry
                .charge_max_abs_divergence_a_per_m3,
            spin_iterations: solution.telemetry.linear_iterations,
            spin_initial_residual_l2: solution
                .telemetry
                .nonlinear_history
                .first()
                .map_or(0.0, |iteration| iteration.scaled_spin_residual),
            spin_final_residual_l2: solution.telemetry.scaled_spin_residual,
            spin_scaled_residual: solution.telemetry.scaled_spin_residual,
            spin_relative_balance_closure: solution.telemetry.spin_balance_relative,
            convergence_reason: solution.telemetry.convergence_reason.to_string(),
            preconditioner: solution.telemetry.preconditioner.to_string(),
            nonlinear_iterations: Some(solution.telemetry.picard_iterations),
            coupled_linear_iterations: Some(solution.telemetry.linear_iterations),
            preconditioner_applications: Some(solution.telemetry.preconditioner_applications),
            scaled_charge_residual: Some(solution.telemetry.scaled_charge_residual),
            relative_charge_current_update: Some(solution.telemetry.relative_charge_current_update),
            relative_spin_potential_update: Some(solution.telemetry.relative_spin_potential_update),
            transport_outer_error_ratio: solution.telemetry.transport_outer_error_ratio,
            charge_balance_relative: Some(solution.telemetry.charge_balance_relative),
            spin_balance_relative: Some(solution.telemetry.spin_balance_relative),
            warm_start_used: Some(solution.telemetry.warm_start_used),
        },
        constitutive_version: descriptor.constitutive_version.clone(),
        charge_operator_version: descriptor.operator_version.clone(),
        spin_operator_version: descriptor.operator_version.clone(),
        torque_formula_version: descriptor.torque_formula_version.clone(),
        evaluated_envelope_multiplier,
        state_revision,
        operator_revision,
    })
}

fn materialize_interfaces(
    interfaces: &[fullmag_ir::ResolvedSpinInterfaceFaceIR],
    magnetization: &[[f64; 3]],
) -> Result<Vec<OrientedSpinInterface>, RunError> {
    interfaces
        .iter()
        .map(|interface| {
            let to_cell = interface.to_cell as usize;
            let law = match &interface.law {
                ResolvedSpinInterfaceLawIR::Transparent => {
                    return Err(run_error(
                        "transparent M2 interfaces must be rejected by the planner",
                    ));
                }
                ResolvedSpinInterfaceLawIR::MixingConductance {
                    g_up_spm2,
                    g_down_spm2,
                    g_r_spm2,
                    g_i_spm2,
                    g_sml_spm2,
                    spin_memory_loss,
                    ..
                } => SpinInterfaceLaw::MixingConductance {
                    g_up_s_per_m2: *g_up_spm2,
                    g_down_s_per_m2: *g_down_spm2,
                    g_r_s_per_m2: *g_r_spm2,
                    g_i_s_per_m2: *g_i_spm2,
                    g_sml_s_per_m2: *g_sml_spm2,
                    sml_reservoir: spin_memory_loss.as_ref().map(|reservoir| {
                        SpinMemoryLossReservoirLaw {
                            g_n_s_per_m2: reservoir.g_n_spm2,
                            g_f_s_per_m2: reservoir.g_f_spm2,
                            g_lattice_s_per_m2: reservoir.g_lattice_spm2,
                        }
                    }),
                    magnetization: *magnetization.get(to_cell).ok_or_else(|| {
                        run_error("coupled interface target cell is outside the FDM grid")
                    })?,
                },
            };
            Ok(OrientedSpinInterface {
                face: StructuredSpinFace {
                    axis: interface.face.axis as usize,
                    negative_cell: interface.face.negative_cell as usize,
                    positive_cell: interface.face.positive_cell as usize,
                },
                from_cell: interface.from_cell as usize,
                to_cell,
                law,
            })
        })
        .collect()
}

fn unique_interface_for_face<'a>(
    axis: usize,
    negative_cell: usize,
    positive_cell: usize,
    interfaces: &'a [fullmag_ir::ResolvedSpinInterfaceFaceIR],
) -> Result<&'a fullmag_ir::ResolvedSpinInterfaceFaceIR, RunError> {
    if axis > 2 {
        return Err(run_error("interface observation axis is outside x/y/z"));
    }
    let mut matches = interfaces.iter().filter(|interface| {
        interface.face.axis as usize == axis
            && interface.face.negative_cell as usize == negative_cell
            && interface.face.positive_cell as usize == positive_cell
            && ((interface.from_cell as usize == negative_cell
                && interface.to_cell as usize == positive_cell)
                || (interface.from_cell as usize == positive_cell
                    && interface.to_cell as usize == negative_cell))
    });
    let matched = matches
        .next()
        .ok_or_else(|| run_error("interface observation has no authored topology match"))?;
    if matches.next().is_some() {
        return Err(run_error(
            "interface observation has duplicate authored topology matches",
        ));
    }
    Ok(matched)
}

fn interface_snapshot(
    observation: &fullmag_engine::fdm::cpu::transport::SpinInterfaceFluxObservation,
    interfaces: &[fullmag_ir::ResolvedSpinInterfaceFaceIR],
) -> Result<FdmSpinInterfaceFluxSnapshot, RunError> {
    let interface = unique_interface_for_face(
        observation.face.axis,
        observation.face.negative_cell,
        observation.face.positive_cell,
        interfaces,
    )?;
    let axis = u8::try_from(observation.face.axis)
        .map_err(|_| run_error("interface observation axis exceeds u8"))?;
    Ok(FdmSpinInterfaceFluxSnapshot {
        stable_interface_id: stable_transport_interface_id(
            &interface.source_id,
            axis,
            interface.face.negative_cell,
            interface.face.positive_cell,
            interface.from_cell,
            interface.to_cell,
        ),
        source_id: interface.source_id.clone(),
        axis,
        negative_cell: observation.face.negative_cell as u64,
        positive_cell: observation.face.positive_cell as u64,
        from_cell: interface.from_cell,
        to_cell: interface.to_cell,
        current_density_unit: "A/m^2".into(),
        orientation: "positive_coordinate_axis".into(),
        incoming_longitudinal_apm2: observation.incoming_longitudinal_a_per_m2,
        backflow_longitudinal_apm2: observation.backflow_longitudinal_a_per_m2,
        absorbed_transverse_apm2: observation.absorbed_transverse_a_per_m2,
        spin_memory_loss_apm2: observation.spin_memory_loss_a_per_m2,
        sml_reservoir: observation.sml_reservoir.map(|reservoir| {
            FdmSpinMemoryLossReservoirSnapshot {
                reservoir_potential_v: reservoir.reservoir_potential_v,
                normal_to_reservoir_apm2: reservoir.normal_to_reservoir_a_per_m2,
                ferromagnet_to_reservoir_apm2: reservoir.ferromagnet_to_reservoir_a_per_m2,
                reservoir_to_lattice_apm2: reservoir.reservoir_to_lattice_a_per_m2,
                surface_power_w_per_m2: reservoir.surface_power_w_per_m2,
            }
        }),
        negative_cell_flux_positive_axis_apm2: observation
            .negative_cell_flux_positive_axis_a_per_m2,
        positive_cell_flux_positive_axis_apm2: observation
            .positive_cell_flux_positive_axis_a_per_m2,
        from_side_outgoing_apm2: observation.from_side_outgoing_a_per_m2,
        to_side_transmitted_apm2: observation.to_side_transmitted_a_per_m2,
    })
}

fn charge_face_snapshot(face_current: &OrientedFaceFluxes) -> FdmChargeFaceCurrentSnapshot {
    FdmChargeFaceCurrentSnapshot {
        unit: "A/m^2".into(),
        orientation: "positive_coordinate_axis".into(),
        x_apm2: face_current.x.clone(),
        y_apm2: face_current.y.clone(),
        z_apm2: face_current.z.clone(),
    }
}

fn spin_face_snapshot(face_current: &OrientedSpinFaceFluxes) -> FdmSpinFaceCurrentSnapshot {
    FdmSpinFaceCurrentSnapshot {
        unit: "A/m^2".into(),
        component_order: "spin_xyz".into(),
        orientation: "positive_coordinate_axis".into(),
        x_apm2: face_current.x.clone(),
        y_apm2: face_current.y.clone(),
        z_apm2: face_current.z.clone(),
    }
}

fn reaction_channels_snapshot(channels: &ReactionChannels) -> FdmSpinReactionChannelsSnapshot {
    let total_apm3 = channels
        .spin_flip
        .iter()
        .zip(&channels.exchange)
        .zip(&channels.dephasing)
        .map(|((spin_flip, exchange), dephasing)| {
            [
                spin_flip[0] + exchange[0] + dephasing[0],
                spin_flip[1] + exchange[1] + dephasing[1],
                spin_flip[2] + exchange[2] + dephasing[2],
            ]
        })
        .collect();
    FdmSpinReactionChannelsSnapshot {
        unit: "A/m^3".into(),
        component_order: "spin_xyz".into(),
        spin_flip_apm3: channels.spin_flip.clone(),
        exchange_apm3: channels.exchange.clone(),
        dephasing_apm3: channels.dephasing.clone(),
        total_apm3,
    }
}

fn charge_interface_snapshots(
    observations: &[fullmag_engine::fdm::cpu::transport::ChargeInterfaceFluxObservation],
    interfaces: &[fullmag_ir::ResolvedSpinInterfaceFaceIR],
) -> Result<Vec<FdmChargeInterfaceSnapshot>, RunError> {
    observations
        .iter()
        .map(|observation| {
            let interface = unique_interface_for_face(
                observation.face.axis,
                observation.face.negative_cell,
                observation.face.positive_cell,
                interfaces,
            )?;
            if interface.from_cell as usize != observation.from_cell
                || interface.to_cell as usize != observation.to_cell
            {
                return Err(run_error(
                    "charge interface observation orientation does not match authored topology",
                ));
            }
            let axis = u8::try_from(observation.face.axis)
                .map_err(|_| run_error("charge interface observation axis exceeds u8"))?;
            Ok(FdmChargeInterfaceSnapshot {
                stable_interface_id: stable_transport_interface_id(
                    &interface.source_id,
                    axis,
                    interface.face.negative_cell,
                    interface.face.positive_cell,
                    interface.from_cell,
                    interface.to_cell,
                ),
                source_id: interface.source_id.clone(),
                axis,
                negative_cell: observation.face.negative_cell as u64,
                positive_cell: observation.face.positive_cell as u64,
                from_cell: observation.from_cell as u64,
                to_cell: observation.to_cell as u64,
                potential_unit: "V".into(),
                current_density_unit: "A/m^2".into(),
                orientation: "from_cell_to_to_cell_and_positive_coordinate_axis".into(),
                g_up_spm2: observation.g_up_s_per_m2,
                g_down_spm2: observation.g_down_s_per_m2,
                from_potential_trace_v: observation.from_potential_trace_v,
                to_potential_trace_v: observation.to_potential_trace_v,
                delta_potential_trace_v: observation.delta_potential_trace_v,
                from_to_current_density_apm2: observation.from_to_current_density_a_per_m2,
                global_face_current_density_apm2: observation.global_face_current_density_a_per_m2,
            })
        })
        .collect()
}

fn descriptor_revision(descriptor: &ResolvedFdmCoupledSpinTransportIR) -> Result<u64, RunError> {
    let bytes = serde_json::to_vec(descriptor)
        .map_err(|error| run_error(format!("cannot fingerprint M2 descriptor: {error}")))?;
    Ok(fnv1a(bytes.iter().copied()))
}

fn checkpoint_identity(plan: &FdmPlanIR) -> Result<FdmCoupledCheckpointIdentity, RunError> {
    let resolved = plan
        .spin_transport_plans
        .iter()
        .find(|resolved| {
            resolved.fdm_cpu_double_transient.is_some()
                || resolved.fdm_cpu_double_reciprocal.is_some()
        })
        .ok_or_else(|| run_error("coupled checkpoint identity requires a transport descriptor"))?;
    let requested = &resolved.requested_execution;
    let (
        current_operator,
        spin_operator,
        material_transport,
        capacitance,
        capacitance_formula,
        oersted_operator,
        source,
    ) = if let Some(descriptor) = resolved.fdm_cpu_double_transient.as_ref() {
        (
            serde_json::json!({
                "active": descriptor.steady_operator.charge_active_cells,
                "conductivity": descriptor.steady_operator.charge_conductivity_spm,
                "boundaries": descriptor.steady_operator.charge_boundaries,
                "gauge": descriptor.steady_operator.charge_gauge,
                "solver": descriptor.steady_operator.charge_solver,
            }),
            serde_json::to_value(descriptor).map_err(|error| {
                run_error(format!("cannot fingerprint transient descriptor: {error}"))
            })?,
            serde_json::to_value(&descriptor.steady_operator).map_err(|error| {
                run_error(format!("cannot fingerprint transport material: {error}"))
            })?,
            serde_json::to_value(&descriptor.spin_capacitance_as_per_v_m3).map_err(|error| {
                run_error(format!("cannot fingerprint spin capacitance: {error}"))
            })?,
            serde_json::to_value(&descriptor.capacitance_formula_versions).map_err(|error| {
                run_error(format!("cannot fingerprint capacitance formula: {error}"))
            })?,
            serde_json::json!({
                "bound": descriptor.steady_operator.oersted_source_bound,
                "charge_active": descriptor.steady_operator.charge_active_cells,
                "cell_size": plan.cell_size,
            }),
            serde_json::json!({
                "module_id": resolved.module_id,
                "current_source_id": resolved.current_source_id,
                "charge_boundaries": descriptor.steady_operator.charge_boundaries,
            }),
        )
    } else if let Some(descriptor) = resolved.fdm_cpu_double_reciprocal.as_ref() {
        (
            serde_json::json!({
                "active": descriptor.active_cells,
                "boundaries": descriptor.charge_boundaries,
                "solver": descriptor.linear_solver,
            }),
            serde_json::to_value(descriptor).map_err(|error| {
                run_error(format!("cannot fingerprint reciprocal descriptor: {error}"))
            })?,
            serde_json::to_value(&descriptor.reciprocal_materials).map_err(|error| {
                run_error(format!("cannot fingerprint reciprocal material: {error}"))
            })?,
            serde_json::Value::Null,
            serde_json::Value::Null,
            serde_json::json!({
                "bound": descriptor.oersted_source_bound,
                "charge_active": descriptor.active_cells,
                "cell_size": plan.cell_size,
            }),
            serde_json::json!({
                "module_id": resolved.module_id,
                "current_source_id": resolved.current_source_id,
                "charge_boundaries": descriptor.charge_boundaries,
            }),
        )
    } else {
        return Err(run_error(
            "coupled checkpoint identity descriptor is incomplete",
        ));
    };
    let scene_revision = fingerprint_value(
        "scene",
        &serde_json::json!({
            "origin_m": plan.origin_m,
            "grid": plan.grid,
            "cell_size": plan.cell_size,
            "region_mask": plan.region_mask,
            "active_mask": plan.active_mask,
            "initial_magnetization": plan.initial_magnetization,
        }),
    )?;
    let plan_revision = fingerprint_value("plan", plan)?;
    let mesh_revision = fingerprint_value(
        "mesh",
        &serde_json::json!({
            "origin_m": plan.origin_m,
            "grid": plan.grid,
            "cell_size": plan.cell_size,
            "region_mask": plan.region_mask,
            "active_mask": plan.active_mask,
        }),
    )?;
    let material_revision = fingerprint_value(
        "material",
        &serde_json::json!({
            "magnetic": plan.material,
            "spin_capacitance": capacitance,
            "capacitance_formula": capacitance_formula,
            "transport_material": material_transport,
        }),
    )?;
    let current_operator_revision = fingerprint_value("current_operator", &current_operator)?;
    let spin_operator_revision = fingerprint_value("spin_operator", &spin_operator)?;
    let oersted_operator_revision = fingerprint_value("oersted_operator", &oersted_operator)?;
    let source_revision = fingerprint_value("source", &source)?;
    Ok(FdmCoupledCheckpointIdentity {
        requested_discretization: format!("{:?}", requested.discretization).to_lowercase(),
        requested_device: format!("{:?}", requested.device).to_lowercase(),
        requested_precision: format!("{:?}", requested.precision).to_lowercase(),
        requested_execution_mode: format!("{:?}", requested.execution_mode).to_lowercase(),
        resolved_discretization: format!("{:?}", resolved.resolved_discretization).to_lowercase(),
        resolved_device: format!("{:?}", resolved.resolved_device).to_lowercase(),
        resolved_precision: format!("{:?}", resolved.resolved_precision).to_lowercase(),
        resolved_execution_mode: "strict".into(),
        scene_revision,
        plan_revision,
        mesh_revision,
        material_revision,
        current_operator_revision,
        spin_operator_revision,
        oersted_operator_revision,
        charge_cache_identity: format!("charge-cache:{current_operator_revision:016x}"),
        spin_cache_identity: format!("spin-cache:{spin_operator_revision:016x}"),
        oersted_cache_identity: format!("oersted-cache:{oersted_operator_revision:016x}"),
        source_identity: format!("source:{source_revision:016x}"),
    })
}

fn inert_checkpoint_identity() -> FdmCoupledCheckpointIdentity {
    FdmCoupledCheckpointIdentity {
        requested_discretization: "not_coupled".into(),
        requested_device: "not_coupled".into(),
        requested_precision: "not_coupled".into(),
        requested_execution_mode: "not_coupled".into(),
        resolved_discretization: "not_coupled".into(),
        resolved_device: "not_coupled".into(),
        resolved_precision: "not_coupled".into(),
        resolved_execution_mode: "not_coupled".into(),
        scene_revision: 0,
        plan_revision: 0,
        mesh_revision: 0,
        material_revision: 0,
        current_operator_revision: 0,
        spin_operator_revision: 0,
        oersted_operator_revision: 0,
        charge_cache_identity: "not_coupled".into(),
        spin_cache_identity: "not_coupled".into(),
        oersted_cache_identity: "not_coupled".into(),
        source_identity: "not_coupled".into(),
    }
}

fn fingerprint_value(label: &str, value: &impl Serialize) -> Result<u64, RunError> {
    let mut bytes = label.as_bytes().to_vec();
    bytes.extend(serde_json::to_vec(value).map_err(|error| {
        run_error(format!(
            "cannot fingerprint coupled checkpoint {label}: {error}"
        ))
    })?);
    Ok(fnv1a(bytes))
}

fn compare_checkpoint_identity(
    actual: &FdmCoupledCheckpointIdentity,
    expected: &FdmCoupledCheckpointIdentity,
) -> Result<(), RunError> {
    macro_rules! compare {
        ($field:ident, $label:literal) => {
            if actual.$field != expected.$field {
                return Err(run_error(concat!(
                    "coupled checkpoint ",
                    $label,
                    " mismatch"
                )));
            }
        };
    }
    compare!(requested_discretization, "requested discretization");
    compare!(requested_device, "requested device");
    compare!(requested_precision, "requested precision");
    compare!(requested_execution_mode, "requested execution mode");
    compare!(resolved_discretization, "resolved discretization");
    compare!(resolved_device, "resolved device");
    compare!(resolved_precision, "resolved precision");
    compare!(resolved_execution_mode, "resolved execution mode");
    compare!(scene_revision, "scene revision");
    compare!(plan_revision, "plan revision");
    compare!(mesh_revision, "mesh revision");
    compare!(material_revision, "material revision");
    compare!(current_operator_revision, "current operator revision");
    compare!(spin_operator_revision, "spin operator revision");
    compare!(oersted_operator_revision, "Oersted operator revision");
    compare!(charge_cache_identity, "charge cache identity");
    compare!(spin_cache_identity, "spin cache identity");
    compare!(oersted_cache_identity, "Oersted cache identity");
    compare!(source_identity, "source identity");
    Ok(())
}

fn state_revision(magnetization: &[[f64; 3]]) -> u64 {
    fn bytes(values: &[[f64; 3]]) -> impl Iterator<Item = u8> + '_ {
        values
            .iter()
            .flatten()
            .flat_map(|value| value.to_bits().to_le_bytes())
    }
    fnv1a(bytes(magnetization))
}

fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

pub(super) fn stable_transport_interface_id(
    source_id: &str,
    axis: u8,
    negative_cell: u64,
    positive_cell: u64,
    from_cell: u64,
    to_cell: u64,
) -> u64 {
    fnv1a(
        source_id
            .as_bytes()
            .iter()
            .copied()
            .chain([0xff, axis])
            .chain(negative_cell.to_le_bytes())
            .chain(positive_cell.to_le_bytes())
            .chain(from_cell.to_le_bytes())
            .chain(to_cell.to_le_bytes()),
    )
    .max(1)
}

fn solve_module(
    grid: GridShape,
    cell_size: CellSize,
    resolved: &fullmag_ir::ResolvedSpinTransportPlanIR,
    descriptor: &ResolvedFdmSpinTransportIR,
    magnetization: &[[f64; 3]],
    stage_time_s: f64,
    charge_cache: &mut StaticChargeCache,
) -> Result<FdmSpinTransportModuleSnapshot, RunError> {
    let evaluated_envelope_multiplier =
        source_envelope_multiplier(descriptor.time_envelope.as_ref(), stage_time_s)?;
    let descriptor_digest =
        charge_cache.descriptor_digest(&resolved.module_id, grid, cell_size, descriptor);
    let cache_key = StaticChargeCacheKey::from_descriptor_digest(
        descriptor_digest,
        evaluated_envelope_multiplier,
    );
    if descriptor.realization == fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1 {
        #[cfg(feature = "fdm-native-cpu")]
        {
            let slot = charge_cache
                .native_entries
                .entry(resolved.module_id.clone())
                .or_insert(None);
            let (snapshot, hit) = super::native_transport::solve_native_m1_snapshot_with_cache(
                grid,
                cell_size,
                resolved,
                descriptor,
                magnetization,
                evaluated_envelope_multiplier,
                state_revision(magnetization),
                stage_time_s,
                Some((cache_key, slot)),
            )?;
            #[cfg(test)]
            if hit {
                charge_cache.charge_cache_hit_count += 1;
            } else {
                charge_cache.charge_solve_count += 1;
            }
            #[cfg(not(test))]
            let _ = hit;
            return Ok(snapshot);
        }
        #[cfg(not(feature = "fdm-native-cpu"))]
        {
            return Err(run_error(format!(
                "spin transport '{}' resolved native_m1_v1, but this runner lacks fdm-native-cpu; fallback is forbidden",
                resolved.module_id
            )));
        }
    }
    let (cached_charge, spin_problem) = materialize_one_way_problem_cached(
        grid,
        cell_size,
        &resolved.module_id,
        descriptor,
        magnetization,
        evaluated_envelope_multiplier,
        cache_key,
        charge_cache,
    )?;
    solve_one_way_snapshot(
        resolved,
        descriptor,
        &cached_charge,
        spin_problem,
        evaluated_envelope_multiplier,
        state_revision(magnetization),
    )
}

struct TransientStageCandidate {
    state: TransientSpinState,
    stage_one_residual: Option<Vec<[f64; 3]>>,
}

#[allow(clippy::too_many_arguments)]
fn solve_transient_module(
    grid: GridShape,
    cell_size: CellSize,
    resolved: &fullmag_ir::ResolvedSpinTransportPlanIR,
    descriptor: &ResolvedFdmTransientSpinTransportIR,
    magnetization: &[[f64; 3]],
    origin: &TransientSpinState,
    stage_time_s: f64,
    dt_s: f64,
    stage: CoupledImexArk2Stage,
    stage_one_residual: Option<&[[f64; 3]]>,
    prior_candidate: Option<&TransientSpinState>,
    charge_cache: &mut StaticChargeCache,
    failure_injection: Option<CoupledFailureInjection>,
) -> Result<(FdmSpinTransportModuleSnapshot, TransientStageCandidate), RunError> {
    let steady = &descriptor.steady_operator;
    let evaluated_envelope_multiplier =
        source_envelope_multiplier(steady.time_envelope.as_ref(), stage_time_s)?;
    let descriptor_digest =
        charge_cache.descriptor_digest(&resolved.module_id, grid, cell_size, steady);
    let cache_key = StaticChargeCacheKey::from_descriptor_digest(
        descriptor_digest,
        evaluated_envelope_multiplier,
    );
    let (cached_charge, spin_problem) = materialize_one_way_problem_cached(
        grid,
        cell_size,
        &resolved.module_id,
        steady,
        magnetization,
        evaluated_envelope_multiplier,
        cache_key,
        charge_cache,
    )?;
    if failure_injection == Some(CoupledFailureInjection::ChargeSolve)
        && stage == CoupledImexArk2Stage::ImplicitStageOne
    {
        return Err(run_error("injected coupled charge solve failure"));
    }
    let integrator = TransientSpinIntegrator::new(
        &spin_problem,
        TransientSpinMaterial {
            spin_capacitance_as_per_v_m3: descriptor.spin_capacitance_as_per_v_m3.clone(),
            capacitance_formula_version: fullmag_ir::DOS_ISOTROPIC_NONMAGNETIC_CAPACITANCE_FORMULA
                .to_string(),
        },
        TransientSpinSolverConfig {
            relative_tolerance: steady.spin_solver.linear.relative_tolerance,
            absolute_linear_residual_a_per_m3: steady.spin_solver.linear.absolute_tolerance,
            absolute_error_tolerance_v: steady.spin_solver.linear.absolute_tolerance,
            max_iterations: steady.spin_solver.linear.max_iterations as usize,
            restart: 40,
        },
    )
    .map_err(engine_error("transient spin integrator materialization"))?;
    if stage_time_s < origin.time_s || !stage_time_s.is_finite() {
        return Err(run_error(
            "transient spin stage time precedes the committed transaction state",
        ));
    }
    let (candidate, residual, iterations) = match stage {
        CoupledImexArk2Stage::ExplicitOrigin => (origin.clone(), None, 0),
        CoupledImexArk2Stage::ImplicitStageOne => {
            let (spin_potential_v, residual, iterations) = integrator
                .ars232_implicit_stage_one(&origin.spin_potential_v, dt_s)
                .map_err(engine_error("transient ARS implicit stage one"))?;
            let mut candidate = origin.clone();
            candidate.spin_potential_v = spin_potential_v;
            (candidate, Some(residual), iterations)
        }
        CoupledImexArk2Stage::ImplicitStageTwo => {
            let residual = stage_one_residual
                .ok_or_else(|| run_error("transient ARS stage two requires stage-one residual"))?;
            let (spin_potential_v, iterations) = integrator
                .ars232_implicit_stage_two(&origin.spin_potential_v, residual, dt_s)
                .map_err(engine_error("transient ARS implicit stage two"))?;
            let mut candidate = origin.clone();
            candidate.spin_potential_v = spin_potential_v;
            (candidate, None, iterations)
        }
        CoupledImexArk2Stage::AcceptedObservation => {
            let stage_two = prior_candidate.ok_or_else(|| {
                run_error("transient accepted observation requires ARS stage two")
            })?;
            let candidate = integrator
                .complete_fixed_step_state(origin, stage_two.spin_potential_v.clone(), dt_s)
                .map_err(engine_error("transient ARS accepted-state completion"))?;
            (candidate, None, 0)
        }
    };
    if failure_injection == Some(CoupledFailureInjection::SpinSolve)
        && stage == CoupledImexArk2Stage::ImplicitStageTwo
    {
        return Err(run_error("injected coupled spin solve failure"));
    }
    let observation = spin_problem
        .observe_transient_state(&candidate.spin_potential_v)
        .map_err(engine_error("transient accepted-state observation"))?;
    let charge_solution = &cached_charge.charge_solution;
    let charge_face_current = charge_face_snapshot(&charge_solution.current_density);
    let charge_interface_observations =
        charge_interface_snapshots(&charge_solution.interface_fluxes, &steady.interfaces)?;
    let spin_face_current = spin_face_snapshot(&observation.spin_current_density);
    let spin_reaction_channels = reaction_channels_snapshot(
        &spin_problem
            .reaction_channels(&candidate.spin_potential_v)
            .map_err(engine_error("transient reaction channels"))?,
    );
    if failure_injection == Some(CoupledFailureInjection::FinalObservation)
        && stage == CoupledImexArk2Stage::AcceptedObservation
    {
        return Err(run_error("injected coupled final observation failure"));
    }
    let tensors = observation
        .cell_spin_current_tensor_apm2
        .iter()
        .map(|tensor| {
            [
                tensor[0][0],
                tensor[0][1],
                tensor[0][2],
                tensor[1][0],
                tensor[1][1],
                tensor[1][2],
                tensor[2][0],
                tensor[2][1],
                tensor[2][2],
            ]
        })
        .collect();
    let interface_fluxes = observation
        .spin_current_density
        .interface_observations
        .iter()
        .map(|observation| interface_snapshot(observation, &steady.interfaces))
        .collect::<Result<Vec<_>, RunError>>()?;
    let oersted_field_apm = cached_charge.oersted_field_apm.clone();
    let residual_l2 = observation
        .residual_a_per_m3
        .iter()
        .flatten()
        .map(|value| value * value)
        .sum::<f64>()
        .sqrt();
    let balance_scale = observation.balance.normalization_current_a;
    let spin_relative_balance_closure = if balance_scale == 0.0 {
        observation
            .balance
            .closure_a
            .iter()
            .map(|value| value * value)
            .sum::<f64>()
            .sqrt()
    } else {
        observation
            .balance
            .closure_a
            .iter()
            .map(|value| value * value)
            .sum::<f64>()
            .sqrt()
            / balance_scale
    };
    let snapshot = FdmSpinTransportModuleSnapshot {
        module_id: resolved.module_id.clone(),
        current_source_id: resolved.current_source_id.clone(),
        runtime_owner: "fdm_cpu_rust_transient_transport_reference_v1".into(),
        transport_realization: "rust_reference_v1".into(),
        fallback_used: false,
        potential_volts: charge_solution.potential_volts.clone(),
        current_density_apm2: cached_charge.current_density_apm2.clone(),
        charge_face_current: Some(charge_face_current),
        charge_interface_observations,
        spin_potential_volts: candidate.spin_potential_v.clone(),
        spin_current_tensor_apm2: tensors,
        spin_face_current: Some(spin_face_current),
        spin_reaction_channels: Some(spin_reaction_channels),
        interface_fluxes,
        transport_torque_per_s: observation.transport_gilbert_torque_per_s,
        oersted_field_apm,
        oersted_closure_provenance: None,
        telemetry: FdmSpinTransportTelemetry {
            charge_iterations: charge_solution.iterations,
            charge_residual_l2: charge_solution.residual_l2,
            charge_net_boundary_current_a: charge_solution.balance.net_boundary_current_a,
            charge_max_abs_divergence_a_per_m3: charge_solution.balance.max_abs_divergence_a_per_m3,
            spin_iterations: iterations,
            spin_initial_residual_l2: residual_l2,
            spin_final_residual_l2: residual_l2,
            spin_scaled_residual: residual_l2,
            spin_relative_balance_closure,
            convergence_reason: "transient_ars_stage_accepted".into(),
            preconditioner: "block_jacobi_3x3_v1".into(),
            nonlinear_iterations: None,
            coupled_linear_iterations: None,
            preconditioner_applications: None,
            scaled_charge_residual: None,
            relative_charge_current_update: None,
            relative_spin_potential_update: None,
            transport_outer_error_ratio: None,
            charge_balance_relative: None,
            spin_balance_relative: None,
            warm_start_used: None,
        },
        constitutive_version: resolved.constitutive_version.clone(),
        charge_operator_version: steady.charge_solver.operator_version.clone(),
        spin_operator_version: steady.spin_solver.operator_version.clone(),
        torque_formula_version: steady.torque_formula_version.clone(),
        evaluated_envelope_multiplier,
        state_revision: candidate.state_revision,
        operator_revision: 0,
    };
    Ok((
        snapshot,
        TransientStageCandidate {
            state: candidate,
            stage_one_residual: residual,
        },
    ))
}

#[allow(clippy::too_many_arguments)]
fn materialize_one_way_problem_cached(
    grid: GridShape,
    cell_size: CellSize,
    module_id: &str,
    descriptor: &ResolvedFdmSpinTransportIR,
    magnetization: &[[f64; 3]],
    envelope_multiplier: f64,
    cache_key: StaticChargeCacheKey,
    charge_cache: &mut StaticChargeCache,
) -> Result<(std::sync::Arc<CachedRustCharge>, SpinDriftDiffusionProblem), RunError> {
    let cached_charge = if let Some(cached) = charge_cache
        .rust_entries
        .get(module_id)
        .filter(|cached| cached.key == cache_key)
    {
        #[cfg(test)]
        {
            charge_cache.charge_cache_hit_count += 1;
        }
        std::sync::Arc::clone(cached)
    } else {
        let charge_boundary =
            charge_boundary_conditions(&descriptor.charge_boundaries, envelope_multiplier)?;
        let mut charge_problem = StructuredChargeProblem::new(
            grid,
            cell_size,
            descriptor.charge_conductivity_spm.clone(),
            Some(descriptor.charge_active_cells.clone()),
            charge_boundary,
        )
        .map_err(engine_error("charge problem materialization"))?;
        let charge_interfaces = descriptor
            .interfaces
            .iter()
            .filter_map(|interface| match interface.law {
                ResolvedSpinInterfaceLawIR::Transparent => None,
                ResolvedSpinInterfaceLawIR::MixingConductance {
                    g_up_spm2,
                    g_down_spm2,
                    ..
                } => Some(OrientedChargeMixingInterface {
                    face: StructuredChargeFace {
                        axis: interface.face.axis as usize,
                        negative_cell: interface.face.negative_cell as usize,
                        positive_cell: interface.face.positive_cell as usize,
                    },
                    from_cell: interface.from_cell as usize,
                    to_cell: interface.to_cell as usize,
                    g_up_s_per_m2: g_up_spm2,
                    g_down_s_per_m2: g_down_spm2,
                }),
            })
            .collect::<Vec<_>>();
        if !charge_interfaces.is_empty() {
            charge_problem = charge_problem
                .with_interfaces(charge_interfaces)
                .map_err(engine_error("charge mixing interfaces"))?;
        }
        let charge_solution = charge_problem
            .solve(ChargeSolverConfig {
                relative_tolerance: descriptor.charge_solver.linear.relative_tolerance,
                absolute_tolerance: descriptor.charge_solver.linear.absolute_tolerance,
                max_iterations: descriptor.charge_solver.linear.max_iterations as usize,
                gauge: match descriptor.charge_gauge {
                    ChargePotentialGaugeIR::DirichletReference => None,
                    ChargePotentialGaugeIR::ZeroMean => Some(PotentialGauge::ZeroMean),
                    ChargePotentialGaugeIR::TerminalReference => {
                        return Err(RunError {
                            message: "terminal-reference gauge requires dedicated FEM antenna solve"
                                .into(),
                        });
                    }
                },
            })
            .map_err(engine_error("charge solve"))?;
        let current_density_apm2 = charge_problem
            .cell_centered_current_density(&charge_solution.current_density)
            .map_err(engine_error("charge current reconstruction"))?;
        let oersted_field_apm = descriptor
            .oersted_source_bound
            .then(|| {
                biot_savart_midpoint_field(
                    grid,
                    cell_size,
                    &descriptor.charge_active_cells,
                    &current_density_apm2,
                )
                .map_err(engine_error("direct midpoint Oersted solve"))
            })
            .transpose()?;
        #[cfg(test)]
        {
            charge_cache.charge_solve_count += 1;
        }
        let entry = std::sync::Arc::new(CachedRustCharge {
            key: cache_key,
            charge_problem,
            charge_solution,
            current_density_apm2,
            oersted_field_apm,
        });
        charge_cache
            .rust_entries
            .insert(module_id.to_string(), std::sync::Arc::clone(&entry));
        entry
    };

    let materials = SpinMaterialFields {
        spin_conductivity_s_per_m: descriptor.spin_conductivity_spm.clone(),
        polarization: descriptor.polarization_p.clone(),
        spin_hall_angle: descriptor.theta_sh.clone(),
        magnetization: magnetization.to_vec(),
        reactions: descriptor
            .reactions
            .iter()
            .map(|reaction| SpinReactionLengths {
                spin_flip_m: reaction.spin_flip_m,
                exchange_m: reaction.exchange_m,
                dephasing_m: reaction.dephasing_m,
            })
            .collect(),
    };
    let mut spin_problem = SpinDriftDiffusionProblem::new(
        cached_charge.charge_problem.clone(),
        cached_charge.charge_solution.potential_volts.clone(),
        materials,
        Some(descriptor.spin_active_cells.clone()),
        spin_boundary_conditions(&descriptor.spin_boundaries)?,
    )
    .map_err(engine_error("spin problem materialization"))?
    .with_flux_operator(match descriptor.spin_solver.operator_version.as_str() {
        "fv_spin_upwind_v1" => SpinFluxOperator::FvSpinUpwindV1,
        "fv_spin_central_reference_v1" => SpinFluxOperator::FvSpinCentralReferenceV1,
        other => {
            return Err(run_error(format!(
                "unsupported spin operator version '{other}' reached runtime"
            )))
        }
    });
    if descriptor.torque_target_cells.iter().any(|target| *target) {
        spin_problem = spin_problem
            .with_torque_targets(SpinTorqueTargets {
                target_cells: descriptor.torque_target_cells.clone(),
                saturation_magnetization_a_per_m: descriptor.saturation_magnetization_apm.clone(),
                gamma_e_rad_per_s_t: descriptor.gamma_e_rad_per_s_t,
            })
            .map_err(engine_error("spin torque targets"))?;
    }
    if !descriptor.interfaces.is_empty() {
        let interfaces = descriptor
            .interfaces
            .iter()
            .map(|interface| {
                let face = StructuredSpinFace {
                    axis: interface.face.axis as usize,
                    negative_cell: interface.face.negative_cell as usize,
                    positive_cell: interface.face.positive_cell as usize,
                };
                let law = match &interface.law {
                    ResolvedSpinInterfaceLawIR::Transparent => SpinInterfaceLaw::Transparent,
                    ResolvedSpinInterfaceLawIR::MixingConductance {
                        g_up_spm2,
                        g_down_spm2,
                        g_r_spm2,
                        g_i_spm2,
                        g_sml_spm2,
                        spin_memory_loss,
                        ..
                    } => SpinInterfaceLaw::MixingConductance {
                        g_up_s_per_m2: *g_up_spm2,
                        g_down_s_per_m2: *g_down_spm2,
                        g_r_s_per_m2: *g_r_spm2,
                        g_i_s_per_m2: *g_i_spm2,
                        g_sml_s_per_m2: *g_sml_spm2,
                        sml_reservoir: spin_memory_loss.as_ref().map(|reservoir| {
                            SpinMemoryLossReservoirLaw {
                                g_n_s_per_m2: reservoir.g_n_spm2,
                                g_f_s_per_m2: reservoir.g_f_spm2,
                                g_lattice_s_per_m2: reservoir.g_lattice_spm2,
                            }
                        }),
                        magnetization: magnetization[interface.to_cell as usize],
                    },
                };
                Ok(OrientedSpinInterface {
                    face,
                    from_cell: interface.from_cell as usize,
                    to_cell: interface.to_cell as usize,
                    law,
                })
            })
            .collect::<Result<Vec<_>, RunError>>()?;
        spin_problem = spin_problem
            .with_interfaces(descriptor.region_ids.clone(), interfaces)
            .map_err(engine_error("spin interfaces"))?;
    }
    spin_problem = spin_problem
        .with_accepted_charge_solution(&cached_charge.charge_solution)
        .map_err(engine_error("accepted charge interface snapshot"))?;
    if !matches!(descriptor.spin_solver.engine.as_str(), "auto" | "gmres") {
        return Err(run_error(format!(
            "unsupported spin solver engine '{}' reached runtime",
            descriptor.spin_solver.engine
        )));
    }
    Ok((cached_charge, spin_problem))
}

fn source_envelope_multiplier(
    envelope: Option<&fullmag_ir::TimeEnvelopeIR>,
    stage_time_s: f64,
) -> Result<f64, RunError> {
    envelope
        .map(|envelope| evaluate_time_envelope(envelope, stage_time_s))
        .transpose()
        .map_err(run_error)
        .map(|value| value.unwrap_or(1.0))
}

fn solve_one_way_snapshot(
    resolved: &fullmag_ir::ResolvedSpinTransportPlanIR,
    descriptor: &ResolvedFdmSpinTransportIR,
    cached_charge: &CachedRustCharge,
    spin_problem: SpinDriftDiffusionProblem,
    evaluated_envelope_multiplier: f64,
    state_revision_value: u64,
) -> Result<FdmSpinTransportModuleSnapshot, RunError> {
    let charge_solution = &cached_charge.charge_solution;
    let spin_solution = spin_problem
        .solve(SpinSolverConfig {
            relative_tolerance: descriptor.spin_solver.linear.relative_tolerance,
            absolute_tolerance: descriptor.spin_solver.linear.absolute_tolerance,
            max_iterations: descriptor.spin_solver.linear.max_iterations as usize,
            restart: 40,
        })
        .map_err(engine_error("steady spin solve"))?;
    let tensors = spin_problem
        .cell_centered_spin_current_tensor(&spin_solution.spin_current_density)
        .map_err(engine_error("spin-current tensor reconstruction"))?
        .into_iter()
        .map(|tensor| {
            [
                tensor[0][0],
                tensor[0][1],
                tensor[0][2],
                tensor[1][0],
                tensor[1][1],
                tensor[1][2],
                tensor[2][0],
                tensor[2][1],
                tensor[2][2],
            ]
        })
        .collect();
    let interface_fluxes = spin_solution
        .spin_current_density
        .interface_observations
        .iter()
        .map(|observation| interface_snapshot(observation, &descriptor.interfaces))
        .collect::<Result<Vec<_>, RunError>>()?;
    let charge_face_current = charge_face_snapshot(&charge_solution.current_density);
    let charge_interface_observations =
        charge_interface_snapshots(&charge_solution.interface_fluxes, &descriptor.interfaces)?;
    let spin_face_current = spin_face_snapshot(&spin_solution.spin_current_density);
    let spin_reaction_channels = reaction_channels_snapshot(&spin_solution.reaction_channels);
    let oersted_field_apm = cached_charge.oersted_field_apm.clone();
    Ok(FdmSpinTransportModuleSnapshot {
        module_id: resolved.module_id.clone(),
        current_source_id: resolved.current_source_id.clone(),
        runtime_owner: "fdm_cpu_rust_transport_reference_v1".into(),
        transport_realization: "rust_reference_v1".into(),
        fallback_used: false,
        potential_volts: charge_solution.potential_volts.clone(),
        current_density_apm2: cached_charge.current_density_apm2.clone(),
        charge_face_current: Some(charge_face_current),
        charge_interface_observations,
        spin_potential_volts: spin_solution.spin_potential_volts,
        spin_current_tensor_apm2: tensors,
        spin_face_current: Some(spin_face_current),
        spin_reaction_channels: Some(spin_reaction_channels),
        interface_fluxes,
        transport_torque_per_s: spin_solution.transport_gilbert_torque_per_s,
        oersted_field_apm,
        oersted_closure_provenance: None,
        telemetry: FdmSpinTransportTelemetry {
            charge_iterations: charge_solution.iterations,
            charge_residual_l2: charge_solution.residual_l2,
            charge_net_boundary_current_a: charge_solution.balance.net_boundary_current_a,
            charge_max_abs_divergence_a_per_m3: charge_solution.balance.max_abs_divergence_a_per_m3,
            spin_iterations: spin_solution.iterations,
            spin_initial_residual_l2: spin_solution.telemetry.initial_residual_l2,
            spin_final_residual_l2: spin_solution.telemetry.final_residual_l2,
            spin_scaled_residual: spin_solution.telemetry.scaled_residual,
            spin_relative_balance_closure: spin_solution.telemetry.relative_balance_closure,
            convergence_reason: spin_solution.telemetry.convergence_reason.to_string(),
            preconditioner: spin_solution.telemetry.preconditioner.to_string(),
            nonlinear_iterations: None,
            coupled_linear_iterations: None,
            preconditioner_applications: None,
            scaled_charge_residual: None,
            relative_charge_current_update: None,
            relative_spin_potential_update: None,
            transport_outer_error_ratio: None,
            charge_balance_relative: None,
            spin_balance_relative: None,
            warm_start_used: None,
        },
        constitutive_version: resolved.constitutive_version.clone(),
        charge_operator_version: descriptor.charge_solver.operator_version.clone(),
        spin_operator_version: descriptor.spin_solver.operator_version.clone(),
        torque_formula_version: descriptor.torque_formula_version.clone(),
        evaluated_envelope_multiplier,
        state_revision: state_revision_value,
        operator_revision: 0,
    })
}

fn charge_boundary_conditions(
    boundaries: &[fullmag_ir::ResolvedChargeBoundaryFaceIR],
    source_multiplier: f64,
) -> Result<ChargeBoundaryConditions, RunError> {
    if !source_multiplier.is_finite() {
        return Err(run_error(
            "FDM current-source time envelope evaluated to a non-finite multiplier",
        ));
    }
    let mut result = ChargeBoundaryConditions::default();
    for boundary in boundaries {
        let condition = match boundary.condition {
            ResolvedChargeBoundaryConditionIR::Voltage { potential_v } => {
                let value = potential_v * source_multiplier;
                if !value.is_finite() {
                    return Err(run_error(
                        "FDM current-source time envelope produced a non-finite voltage drive",
                    ));
                }
                ChargeBoundaryCondition::Voltage(value)
            }
            ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity {
                current_density_apm2,
            } => {
                let value = current_density_apm2 * source_multiplier;
                if !value.is_finite() {
                    return Err(run_error(
                        "FDM current-source time envelope produced a non-finite current drive",
                    ));
                }
                ChargeBoundaryCondition::SpecifiedOutwardCurrentDensity(value)
            }
            ResolvedChargeBoundaryConditionIR::Insulating => ChargeBoundaryCondition::Insulating,
        };
        set_charge_face(&mut result, boundary.face, condition);
    }
    Ok(result)
}

fn set_charge_face(
    boundary: &mut ChargeBoundaryConditions,
    face: StructuredBoundaryFaceIR,
    condition: ChargeBoundaryCondition,
) {
    match face {
        StructuredBoundaryFaceIR::XMin => boundary.x_min = condition,
        StructuredBoundaryFaceIR::XMax => boundary.x_max = condition,
        StructuredBoundaryFaceIR::YMin => boundary.y_min = condition,
        StructuredBoundaryFaceIR::YMax => boundary.y_max = condition,
        StructuredBoundaryFaceIR::ZMin => boundary.z_min = condition,
        StructuredBoundaryFaceIR::ZMax => boundary.z_max = condition,
    }
}

fn spin_boundary_conditions(
    boundaries: &[fullmag_ir::ResolvedSpinBoundaryFaceIR],
) -> Result<SpinBoundaryConditions, RunError> {
    let mut result = SpinBoundaryConditions::default();
    for boundary in boundaries {
        let condition = match boundary.condition {
            ResolvedSpinBoundaryConditionIR::SpinInsulating => {
                SpinBoundaryCondition::SpinInsulating
            }
            ResolvedSpinBoundaryConditionIR::HomogeneousSpinPotentialGradient => {
                SpinBoundaryCondition::HomogeneousSpinPotentialGradient
            }
            ResolvedSpinBoundaryConditionIR::SpinSink => SpinBoundaryCondition::SpinSink,
            ResolvedSpinBoundaryConditionIR::SpecifiedPotential { value_v } => {
                SpinBoundaryCondition::SpecifiedPotential(value_v)
            }
            ResolvedSpinBoundaryConditionIR::SpecifiedOutwardFlux { value_apm2 } => {
                SpinBoundaryCondition::SpecifiedFlux(value_apm2)
            }
            ResolvedSpinBoundaryConditionIR::PeriodicSpin => SpinBoundaryCondition::PeriodicSpin,
        };
        match boundary.face {
            StructuredBoundaryFaceIR::XMin => result.x_min = condition,
            StructuredBoundaryFaceIR::XMax => result.x_max = condition,
            StructuredBoundaryFaceIR::YMin => result.y_min = condition,
            StructuredBoundaryFaceIR::YMax => result.y_max = condition,
            StructuredBoundaryFaceIR::ZMin => result.z_min = condition,
            StructuredBoundaryFaceIR::ZMax => result.z_max = condition,
        }
    }
    Ok(result)
}

fn add_vector_field(target: &mut [[f64; 3]], values: &[[f64; 3]]) {
    for (target, value) in target.iter_mut().zip(values) {
        for component in 0..3 {
            target[component] += value[component];
        }
    }
}

fn run_error(message: impl Into<String>) -> RunError {
    RunError {
        message: message.into(),
    }
}

fn engine_error(context: &'static str) -> impl FnOnce(fullmag_engine::EngineError) -> RunError {
    move |error| run_error(format!("{context}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::*;

    fn boundary_face(
        face: StructuredBoundaryFaceIR,
        condition: ResolvedChargeBoundaryConditionIR,
    ) -> ResolvedChargeBoundaryFaceIR {
        ResolvedChargeBoundaryFaceIR {
            source_id: format!("{face:?}"),
            face,
            condition,
        }
    }

    fn spin_boundary_face(
        face: StructuredBoundaryFaceIR,
        condition: ResolvedSpinBoundaryConditionIR,
    ) -> ResolvedSpinBoundaryFaceIR {
        ResolvedSpinBoundaryFaceIR {
            source_id: format!("{face:?}"),
            face,
            condition,
        }
    }

    fn plan() -> FdmPlanIR {
        let cells = 4;
        let descriptor = ResolvedFdmSpinTransportIR {
            descriptor_schema: "fullmag.fdm.spin_transport_descriptor.v1".into(),
            realization: fullmag_ir::FdmCpuTransportRealizationIR::RustReferenceV1,
            enclosing_execution_mode: ExecutionMode::Strict,
            time_envelope: None,
            transport_active_mask: vec![true; cells],
            magnetic_active_mask: vec![true; cells],
            charge_active_cells: vec![true; cells],
            charge_conductivity_spm: vec![2.0; cells],
            charge_boundaries: vec![
                boundary_face(
                    StructuredBoundaryFaceIR::XMin,
                    ResolvedChargeBoundaryConditionIR::Voltage { potential_v: 0.0 },
                ),
                boundary_face(
                    StructuredBoundaryFaceIR::XMax,
                    ResolvedChargeBoundaryConditionIR::Voltage { potential_v: 1.0 },
                ),
                boundary_face(
                    StructuredBoundaryFaceIR::YMin,
                    ResolvedChargeBoundaryConditionIR::Insulating,
                ),
                boundary_face(
                    StructuredBoundaryFaceIR::YMax,
                    ResolvedChargeBoundaryConditionIR::Insulating,
                ),
                boundary_face(
                    StructuredBoundaryFaceIR::ZMin,
                    ResolvedChargeBoundaryConditionIR::Insulating,
                ),
                boundary_face(
                    StructuredBoundaryFaceIR::ZMax,
                    ResolvedChargeBoundaryConditionIR::Insulating,
                ),
            ],
            specified_current_faces: Vec::new(),
            structured_current_closure: None,
            charge_gauge: ChargePotentialGaugeIR::DirichletReference,
            charge_solver: ChargeSolverPolicyIR {
                engine: "cg".into(),
                linear: LinearTransportSolverPolicyIR {
                    relative_tolerance: 1e-12,
                    absolute_tolerance: 1e-14,
                    max_iterations: 1000,
                },
                physical_residual_version: "charge_balance_integrated_l2.v1".into(),
                operator_version: "fv_charge_harmonic_v1".into(),
            },
            spin_active_cells: vec![true; cells],
            spin_conductivity_spm: vec![4.0; cells],
            polarization_p: vec![0.0; cells],
            theta_sh: vec![0.0; cells],
            reactions: vec![
                ResolvedSpinReactionLengthsIR {
                    spin_flip_m: None,
                    exchange_m: None,
                    dephasing_m: None
                };
                cells
            ],
            region_ids: vec![0; cells],
            spin_boundaries: vec![
                spin_boundary_face(
                    StructuredBoundaryFaceIR::XMin,
                    ResolvedSpinBoundaryConditionIR::SpecifiedPotential {
                        value_v: [0.0, 0.0, 0.0],
                    },
                ),
                spin_boundary_face(
                    StructuredBoundaryFaceIR::XMax,
                    ResolvedSpinBoundaryConditionIR::SpecifiedPotential {
                        value_v: [1.0, 0.0, 0.0],
                    },
                ),
                spin_boundary_face(
                    StructuredBoundaryFaceIR::YMin,
                    ResolvedSpinBoundaryConditionIR::SpinInsulating,
                ),
                spin_boundary_face(
                    StructuredBoundaryFaceIR::YMax,
                    ResolvedSpinBoundaryConditionIR::SpinInsulating,
                ),
                spin_boundary_face(
                    StructuredBoundaryFaceIR::ZMin,
                    ResolvedSpinBoundaryConditionIR::SpinInsulating,
                ),
                spin_boundary_face(
                    StructuredBoundaryFaceIR::ZMax,
                    ResolvedSpinBoundaryConditionIR::SpinInsulating,
                ),
            ],
            interfaces: vec![],
            torque_target_masks: vec![],
            torque_target_cells: vec![false; cells],
            saturation_magnetization_apm: vec![8e5; cells],
            gamma_e_rad_per_s_t: 1.760_859e11,
            spin_solver: SpinSolverPolicyIR {
                engine: "gmres".into(),
                linear: LinearTransportSolverPolicyIR {
                    relative_tolerance: 1e-10,
                    absolute_tolerance: 1e-14,
                    max_iterations: 1000,
                },
                physical_residual_version: "transport_balance_integrated_l2.v1".into(),
                operator_version: "fv_spin_upwind_v1".into(),
                default_external_boundary: "spin_insulating".into(),
                reciprocal_nonlinear: None,
            },
            torque_formula_version: None,
            oersted_source_bound: false,
        };
        FdmPlanIR {
            grid: GridDimensions {
                cells: [cells as u32, 1, 1],
            },
            cell_size: [1.0, 1.0, 1.0],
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
                physical_residual_version: "transport_balance_integrated_l2.v1".into(),
                capabilities: vec!["transport.spin.steady_drift_diffusion".into()],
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

    #[test]
    fn reciprocal_and_transient_plans_publish_transport_execution_provenance() {
        let reciprocal = fdm_transport_execution_provenance(&reciprocal_plan());
        assert_eq!(reciprocal.len(), 1, "M2 must publish requested/resolved execution");
        assert_eq!(reciprocal[0].runtime_id, "fdm_cpu_rust_coupled_transport_reference_v1");
        assert_eq!(reciprocal[0].spin_solver_engine, FDM_CPU_RECIPROCAL_ENGINE_ID);
        assert_eq!(reciprocal[0].stage_coupling, FDM_CPU_RECIPROCAL_STAGE_COUPLING);
        assert_eq!(reciprocal[0].resolved_device, "cpu");

        let transient_plan = fixed_transient_plan(1.0e-13);
        let transient = fdm_transport_execution_provenance(&transient_plan);
        assert_eq!(transient.len(), 1, "M3 must publish requested/resolved execution");
        assert_eq!(
            transient[0].runtime_id,
            "fdm_cpu_rust_transient_transport_reference_v1"
        );
        let integrator_version = &transient_plan.spin_transport_plans[0]
            .fdm_cpu_double_transient
            .as_ref()
            .expect("transient descriptor")
            .integrator_version;
        assert_eq!(&transient[0].stage_coupling, integrator_version);
        assert_eq!(
            transient[0].resolved_execution_mode,
            format!(
                "{:?}",
                transient_plan.spin_transport_plans[0].resolved_execution_mode
            )
            .to_ascii_lowercase()
        );
    }

    fn reciprocal_plan() -> FdmPlanIR {
        let mut plan = plan();
        let resolved = &mut plan.spin_transport_plans[0];
        let one_way = resolved
            .fdm_cpu_double
            .take()
            .expect("one-way descriptor fixture");
        let count = one_way.charge_active_cells.len();
        resolved.resolved_coupling = TransportCouplingIR::Bidirectional;
        resolved.constitutive_version = "transport_constitutive.reciprocal.fullmag.v1".into();
        resolved.operator_version = "fdm_coupled_charge_spin_fv_block_gmres.v1".into();
        resolved.capabilities = vec![
            "transport.charge.magnetoresistive".into(),
            "transport.spin.inverse_she".into(),
            "transport.coupling.bidirectional".into(),
        ];
        resolved.fdm_cpu_double_reciprocal = Some(ResolvedFdmCoupledSpinTransportIR {
            descriptor_schema: "fullmag.fdm.coupled_spin_transport_descriptor.v2".into(),
            time_envelope: None,
            active_cells: one_way.charge_active_cells,
            magnetic_active_mask: vec![true; count],
            reciprocal_materials: (0..count)
                .map(|_| ResolvedReciprocalMaterialIR {
                    sigma_spm: 2.0,
                    sigma_spin_spm: 4.0,
                    sigma_parallel_spm: 2.0,
                    sigma_perpendicular_spm: 2.0,
                    sigma_ahe_spm: 0.0,
                    polarization_p: 0.0,
                    theta_sh: 0.0,
                })
                .collect(),
            reactions: one_way.reactions,
            region_ids: one_way.region_ids,
            charge_boundaries: one_way.charge_boundaries,
            spin_boundaries: one_way.spin_boundaries,
            interfaces: vec![],
            torque_target_cells: vec![true; count],
            saturation_magnetization_apm: one_way.saturation_magnetization_apm,
            gamma_e_rad_per_s_t: one_way.gamma_e_rad_per_s_t,
            linear_solver: LinearTransportSolverPolicyIR {
                relative_tolerance: 1e-10,
                absolute_tolerance: 1e-14,
                max_iterations: 1000,
            },
            nonlinear_solver: ReciprocalNonlinearSolverPolicyIR {
                gmres_restart: 40,
                max_picard_iterations: 4,
                relative_update_tolerance: 1e-9,
                eta_transport: 0.25,
            },
            operator_version: "fdm_coupled_charge_spin_fv_block_gmres.v1".into(),
            physical_residual_version: "transport_balance_integrated_l2.v1".into(),
            constitutive_version: "transport_constitutive.reciprocal.fullmag.v1".into(),
            torque_formula_version: Some("drift_diffusion_absorbed_flux.v1".into()),
            oersted_source_bound: false,
        });
        plan
    }

    fn fixed_transient_plan(dt_s: f64) -> FdmPlanIR {
        let mut plan = plan();
        let resolved = &mut plan.spin_transport_plans[0];
        let mut steady_operator = resolved.fdm_cpu_double.take().unwrap();
        let count = steady_operator.spin_active_cells.len();
        steady_operator.theta_sh.fill(0.2);
        resolved.capabilities = vec!["transport.spin.transient_drift_diffusion".into()];
        resolved.fdm_cpu_double_transient = Some(ResolvedFdmTransientSpinTransportIR {
            descriptor_schema: "fullmag.fdm.transient_spin_transport_descriptor.v1".into(),
            steady_operator,
            spin_capacitance_as_per_v_m3: vec![2.0; count],
            capacitance_formula_versions: vec![
                "dos_isotropic_nonmagnetic.fullmag.v1".into();
                count
            ],
            transient_formula_version: "transient_spin_balance.fullmag.v1".into(),
            integrator: CoupledSpinIntegratorIR::CoupledImexArk2,
            integrator_version: "coupled_imex_ark2.v1".into(),
        });
        plan.integrator = None;
        plan.fixed_timestep = Some(dt_s);
        plan.gyromagnetic_ratio = 2.211e5;
        plan.material = FdmMaterialIR {
            name: "Py".into(),
            saturation_magnetisation: 8.0e5,
            exchange_stiffness: 13.0e-12,
            damping: 0.02,
            ..Default::default()
        };
        plan.enable_exchange = false;
        plan.enable_demag = false;
        plan
    }

    fn accepted_coupled_vector(executed: &crate::types::ExecutedRun) -> Vec<f64> {
        let artifact = executed
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "transport/spin_transport_accepted.json")
            .expect("accepted coupled state artifact");
        let document: serde_json::Value = serde_json::from_slice(&artifact.bytes).unwrap();
        let module = &document["evaluation"]["modules"][0];
        let mut values: Vec<f64> = executed
            .result
            .final_magnetization
            .iter()
            .flatten()
            .copied()
            .collect();
        for key in [
            "potential_volts",
            "current_density_apm2",
            "spin_potential_volts",
            "spin_current_tensor_apm2",
            "transport_torque_per_s",
        ] {
            fn append(value: &serde_json::Value, values: &mut Vec<f64>) {
                if let Some(number) = value.as_f64() {
                    values.push(number);
                } else if let Some(items) = value.as_array() {
                    for item in items {
                        append(item, values);
                    }
                }
            }
            append(&module[key], &mut values);
        }
        values
    }

    #[test]
    fn coupled_ars232_has_second_order_temporal_convergence_for_complete_state() {
        let until_s = 1.0e-3;
        let run = |dt_s| {
            let executed = super::super::reference::execute_reference_fdm(
                &fixed_transient_plan(dt_s),
                until_s,
                &[],
                None,
                None,
            )
            .expect("coupled temporal-order run");
            accepted_coupled_vector(&executed)
        };
        let coarse = run(2.5e-4);
        let fine = run(1.25e-4);
        let reference = run(1.5625e-5);
        let error = |values: &[f64]| {
            values
                .iter()
                .zip(&reference)
                .map(|(value, reference)| (value - reference).powi(2))
                .sum::<f64>()
                .sqrt()
        };
        let ratio = error(&coarse) / error(&fine);
        assert!(
            ratio > 3.2,
            "complete coupled state must converge at second order; ratio={ratio:.6}"
        );
    }

    #[test]
    fn coupled_trial_failures_rollback_llg_transport_and_thermal_state() {
        let mut plan = fixed_transient_plan(1.0e-3);
        plan.temperature = Some(300.0);
        let (problem, initial_state) =
            super::super::reference::build_snapshot_problem_and_state(&plan).unwrap();
        let pristine_problem = problem.clone();
        let initial_workflow = FdmSpinTransportWorkflow::from_plan(&plan).unwrap().unwrap();
        for failure in [
            CoupledFailureInjection::ChargeSolve,
            CoupledFailureInjection::SpinSolve,
            CoupledFailureInjection::FinalObservation,
            CoupledFailureInjection::WorkflowCommit,
        ] {
            let mut state = initial_state.clone();
            let mut workflow = initial_workflow.clone();
            workflow.inject_coupled_failure(failure);
            let expected_workflow = workflow.clone();
            let rollback_count_before = workflow.rollback_count;
            let thermal_before = problem.thermal_step();
            let mut fft_workspace = problem.create_workspace();
            let mut integrator_bufs = problem.create_integrator_buffers();
            let error = super::super::reference::execute_coupled_ars_trial(
                &problem,
                &mut state,
                &mut workflow,
                1.0e-3,
                &mut fft_workspace,
                &mut integrator_bufs,
            )
            .expect_err("injected coupled failure must reject the whole transaction");
            assert!(
                error.message.starts_with("[coupled_solver_failure] "),
                "coupled failure lost its stable reason code: {error:?}"
            );
            assert!(error.message.contains("injected coupled"));
            assert_eq!(state, initial_state, "LLG state changed after {failure:?}");
            assert_eq!(workflow.rollback_count, rollback_count_before + 1);
            workflow.rollback_count = rollback_count_before;
            assert_eq!(
                workflow, expected_workflow,
                "accepted transport state changed after {failure:?}"
            );
            assert_eq!(
                problem.thermal_step(),
                thermal_before,
                "thermal RNG counter changed after {failure:?}"
            );
        }
        let mut after_failure_state = initial_state.clone();
        let mut after_failure_workflow = initial_workflow.clone();
        let mut after_failure_workspace = problem.create_workspace();
        let mut after_failure_buffers = problem.create_integrator_buffers();
        super::super::reference::execute_coupled_ars_trial(
            &problem,
            &mut after_failure_state,
            &mut after_failure_workflow,
            1.0e-3,
            &mut after_failure_workspace,
            &mut after_failure_buffers,
        )
        .unwrap();
        let mut pristine_state = initial_state;
        let mut pristine_workflow = initial_workflow;
        let mut pristine_workspace = pristine_problem.create_workspace();
        let mut pristine_buffers = pristine_problem.create_integrator_buffers();
        super::super::reference::execute_coupled_ars_trial(
            &pristine_problem,
            &mut pristine_state,
            &mut pristine_workflow,
            1.0e-3,
            &mut pristine_workspace,
            &mut pristine_buffers,
        )
        .unwrap();
        assert_eq!(after_failure_state, pristine_state);
        assert_eq!(
            after_failure_workflow.accepted(),
            pristine_workflow.accepted()
        );
    }

    #[test]
    fn coupled_heun_workflow_commit_failure_rolls_back_llg_transport_and_thermal_state() {
        let mut plan = fixed_transient_plan(1.0e-3);
        let resolved = &mut plan.spin_transport_plans[0];
        let transient = resolved
            .fdm_cpu_double_transient
            .take()
            .expect("transient fixture");
        resolved.capabilities = vec!["transport.spin.steady_drift_diffusion".into()];
        resolved.fdm_cpu_double = Some(transient.steady_operator);
        plan.integrator = Some(IntegratorChoice::Heun);
        plan.temperature = Some(300.0);

        let (problem, mut state) =
            super::super::reference::build_snapshot_problem_and_state(&plan).unwrap();
        let state_before = state.clone();
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan).unwrap().unwrap();
        workflow.inject_coupled_failure(CoupledFailureInjection::WorkflowCommit);
        let workflow_before = workflow.clone();
        let rollback_count_before = workflow.rollback_count;
        let thermal_before = problem.thermal_step();
        let mut fft_workspace = problem.create_workspace();
        let mut integrator_bufs = problem.create_integrator_buffers();

        let error = super::super::reference::execute_coupled_heun_trial(
            &problem,
            &mut state,
            &mut workflow,
            1.0e-3,
            &mut fft_workspace,
            &mut integrator_bufs,
        )
        .expect_err("workflow commit failure must reject the whole coupled Heun transaction");

        assert!(error
            .message
            .contains("injected coupled workflow commit failure"));
        assert!(
            error.message.starts_with("[coupled_solver_failure] "),
            "coupled failure lost its stable reason code: {error:?}"
        );
        assert_eq!(state, state_before, "LLG state committed before transport");
        assert_eq!(workflow.rollback_count, rollback_count_before + 1);
        let rollback_count_after_failure = workflow.rollback_count;
        workflow.rollback_count = rollback_count_before;
        assert_eq!(
            workflow, workflow_before,
            "transport state was not rolled back"
        );
        workflow.rollback_count = rollback_count_after_failure;
        assert_eq!(
            problem.thermal_step(),
            thermal_before,
            "thermal RNG committed before transport"
        );

        workflow.coupled_failure_injection = None;
        super::super::reference::execute_coupled_heun_trial(
            &problem,
            &mut state,
            &mut workflow,
            1.0e-3,
            &mut fft_workspace,
            &mut integrator_bufs,
        )
        .expect("retry");
        let checkpoint = workflow
            .coupled_checkpoint(
                state.magnetization(),
                state_before.magnetization(),
                1.0e-3,
                problem.thermal_seed,
                problem.thermal_step(),
            )
            .expect("checkpoint");
        assert_eq!(checkpoint.rollback_count, 1);
        assert_eq!(checkpoint.accepted_steps, 1);
        assert_eq!(checkpoint.thermal_counter, checkpoint.accepted_steps);
        assert_eq!(checkpoint.payload_sha256.len(), 64);
    }

    #[test]
    fn adaptive_norm_detects_each_dimensional_observable_family() {
        let families: [(&str, f64, f64); 7] = [
            ("m", 1.0, 0.25),
            ("V", 1.0e-15, 2.0e-3),
            ("J", 1.0e-12, 4.0e10),
            ("mu", 1.0e-15, 8.0e-4),
            ("Q", 1.0e-12, 7.0e9),
            ("torque", 1.0e-12, 3.0e8),
            ("H", 1.0e-12, 6.0e5),
        ];
        for (label, floor, magnitude) in families {
            let baseline = [magnitude, -0.5 * magnitude, 0.25 * magnitude];
            let mut perturbed = baseline;
            perturbed[1] += magnitude.abs().max(floor) * 1.0e-3;
            let error = normalized_observable_difference(
                label, &baseline, &perturbed, floor, 1.0e-6, 1.0e-4,
            )
            .unwrap();
            assert!(error > 0.0, "{label} perturbation was ignored");

            let conversion = 1.0e3;
            let converted_baseline = baseline.map(|value| value * conversion);
            let converted_perturbed = perturbed.map(|value| value * conversion);
            let converted_error = normalized_observable_difference(
                label,
                &converted_baseline,
                &converted_perturbed,
                floor * conversion,
                1.0e-6,
                1.0e-4,
            )
            .unwrap();
            assert!((converted_error - error).abs() <= 1.0e-12 * error.max(1.0));
        }
    }

    #[test]
    fn coupled_checkpoint_resume_matches_uninterrupted_artifact_and_thermal_sequence() {
        let mut plan = fixed_transient_plan(1.0e-4);
        plan.temperature = Some(300.0);
        plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            runtime_stream: None,
            policy: fullmag_ir::SeedPolicy::Fixed,
            seed: Some(77),
        });
        let (problem, mut state) =
            super::super::reference::build_snapshot_problem_and_state(&plan).unwrap();
        let initial_magnetization = state.magnetization().to_vec();
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan).unwrap().unwrap();
        let mut workspace = problem.create_workspace();
        let mut buffers = problem.create_integrator_buffers();
        super::super::reference::execute_coupled_ars_trial(
            &problem,
            &mut state,
            &mut workflow,
            1.0e-4,
            &mut workspace,
            &mut buffers,
        )
        .unwrap();
        problem.commit_coupled_imex_ark2_step();
        let checkpoint = workflow
            .coupled_checkpoint(
                state.magnetization(),
                &initial_magnetization,
                1.0e-4,
                problem.thermal_seed,
                problem.thermal_step(),
            )
            .unwrap();
        let persisted = serde_json::to_vec(&checkpoint).unwrap();

        super::super::reference::execute_coupled_ars_trial(
            &problem,
            &mut state,
            &mut workflow,
            1.0e-4,
            &mut workspace,
            &mut buffers,
        )
        .unwrap();
        problem.commit_coupled_imex_ark2_step();
        let uninterrupted_m = state.magnetization().to_vec();
        let uninterrupted_artifact = serde_json::to_vec(workflow.accepted().unwrap()).unwrap();
        let uninterrupted_thermal_counter = problem.thermal_step();

        let checkpoint: FdmCoupledCheckpoint = serde_json::from_slice(&persisted).unwrap();
        let (restored_problem, mut restored_state) =
            super::super::reference::build_snapshot_problem_and_state(&plan).unwrap();
        restored_state
            .restore_exact_checkpoint(checkpoint.magnetization.clone(), checkpoint.time_s)
            .unwrap();
        restored_problem.restore_thermal_step(checkpoint.thermal_counter);
        assert_eq!(restored_problem.thermal_seed, checkpoint.thermal_seed);
        let mut restored_workflow = FdmSpinTransportWorkflow::from_plan(&plan).unwrap().unwrap();
        restored_workflow
            .restore_coupled_checkpoint(checkpoint)
            .unwrap();
        let mut restored_workspace = restored_problem.create_workspace();
        let mut restored_buffers = restored_problem.create_integrator_buffers();
        super::super::reference::execute_coupled_ars_trial(
            &restored_problem,
            &mut restored_state,
            &mut restored_workflow,
            1.0e-4,
            &mut restored_workspace,
            &mut restored_buffers,
        )
        .unwrap();
        restored_problem.commit_coupled_imex_ark2_step();

        for (restored, uninterrupted) in restored_state
            .magnetization()
            .iter()
            .flatten()
            .zip(uninterrupted_m.iter().flatten())
        {
            assert!((restored - uninterrupted).abs() <= 1.0e-24);
        }
        fn assert_json_close(left: &serde_json::Value, right: &serde_json::Value) {
            match (left, right) {
                (serde_json::Value::Number(left), serde_json::Value::Number(right)) => {
                    let left = left.as_f64().unwrap();
                    let right = right.as_f64().unwrap();
                    assert!((left - right).abs() <= 1.0e-12 * left.abs().max(right.abs()).max(1.0));
                }
                (serde_json::Value::Array(left), serde_json::Value::Array(right)) => {
                    assert_eq!(left.len(), right.len());
                    for (left, right) in left.iter().zip(right) {
                        assert_json_close(left, right);
                    }
                }
                (serde_json::Value::Object(left), serde_json::Value::Object(right)) => {
                    assert_eq!(
                        left.keys().collect::<Vec<_>>(),
                        right.keys().collect::<Vec<_>>()
                    );
                    for (key, left) in left {
                        assert_json_close(left, &right[key]);
                    }
                }
                _ => assert_eq!(left, right),
            }
        }
        assert_json_close(
            &serde_json::to_value(restored_workflow.accepted().unwrap()).unwrap(),
            &serde_json::from_slice(&uninterrupted_artifact).unwrap(),
        );
        assert_eq!(
            restored_problem.thermal_step(),
            uninterrupted_thermal_counter
        );
    }

    #[test]
    fn coupled_checkpoint_restore_rejects_incomplete_state_without_mutating_workflow() {
        let plan = fixed_transient_plan(1.0e-4);
        let (problem, mut state) =
            super::super::reference::build_snapshot_problem_and_state(&plan).unwrap();
        let previous_magnetization = state.magnetization().to_vec();
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan).unwrap().unwrap();
        let mut workspace = problem.create_workspace();
        let mut buffers = problem.create_integrator_buffers();
        super::super::reference::execute_coupled_ars_trial(
            &problem,
            &mut state,
            &mut workflow,
            1.0e-4,
            &mut workspace,
            &mut buffers,
        )
        .unwrap();
        problem.commit_coupled_imex_ark2_step();
        let checkpoint = workflow
            .coupled_checkpoint(
                state.magnetization(),
                &previous_magnetization,
                1.0e-4,
                problem.thermal_seed,
                problem.thermal_step(),
            )
            .unwrap();
        assert_eq!(checkpoint.payload_sha256.len(), 64);
        assert_eq!(
            coupled_checkpoint_payload_sha256(&checkpoint).unwrap(),
            checkpoint.payload_sha256
        );

        let pristine = workflow.clone();
        let mut legacy_without_digest = checkpoint.clone();
        legacy_without_digest.payload_sha256.clear();
        let error = workflow
            .restore_coupled_checkpoint(legacy_without_digest)
            .expect_err("checkpoint without payload digest must fail closed");
        assert!(error.message.contains("payload_sha256 is missing"));
        assert_eq!(workflow, pristine, "digest rejection mutated workflow");

        for label in ["V", "J", "mu", "Q", "torque", "H", "previous spin history"] {
            let mut raw = serde_json::to_value(&checkpoint).unwrap();
            if label == "H" {
                raw["accepted"]["modules"][0]["oersted_field_apm"] = serde_json::json!([]);
            } else {
                let (object, key) = match label {
                    "V" => (&mut raw["accepted"]["modules"][0], "potential_volts"),
                    "J" => (&mut raw["accepted"]["modules"][0], "current_density_apm2"),
                    "mu" => (&mut raw["accepted"]["modules"][0], "spin_potential_volts"),
                    "Q" => (
                        &mut raw["accepted"]["modules"][0],
                        "spin_current_tensor_apm2",
                    ),
                    "torque" => (&mut raw["accepted"]["modules"][0], "transport_torque_per_s"),
                    "previous spin history" => (
                        &mut raw["transient_states"]["spin"],
                        "previous_spin_potential_v",
                    ),
                    _ => unreachable!(),
                };
                object.as_object_mut().unwrap().remove(key);
            }
            let mut published_steps = 0;
            let error = super::super::reference::execute_reference_fdm_with_coupled_checkpoint(
                &plan,
                2.0e-4,
                &[],
                Some(crate::types::LiveStepConsumer {
                    grid: plan.grid.cells,
                    field_cadence: crate::LiveFieldCadence::every_n_steps(1),
                    initial_snapshot: true,
                    display_selection: None,
                    interrupt_requested: None,
                    on_step: &mut |_| {
                        published_steps += 1;
                        crate::StepAction::Continue
                    },
                }),
                None,
                Some(raw),
            )
            .expect_err(label);
            assert_ne!(
                error.message,
                crate::FDM_CPU_TRANSPORT_EXACT_RESUME_UNSUPPORTED,
                "invalid V1 state must reach payload validation for {label}",
            );
            assert_eq!(published_steps, 0, "invalid V1 state published for {label}");
        }

        type Mutation = Box<dyn Fn(&mut FdmCoupledCheckpoint)>;
        let mutations: Vec<(&str, Mutation)> = vec![
            (
                "rollback telemetry digest",
                Box::new(|value| value.rollback_count = value.rollback_count.saturating_add(1)),
            ),
            (
                "magnetization finite corruption",
                Box::new(|value| value.magnetization[0][0] += f64::EPSILON),
            ),
            (
                "V shape",
                Box::new(|value| value.accepted.modules[0].potential_volts.clear()),
            ),
            (
                "J finite",
                Box::new(|value| value.accepted.modules[0].current_density_apm2[0][0] = f64::NAN),
            ),
            (
                "mu shape",
                Box::new(|value| value.accepted.modules[0].spin_potential_volts.clear()),
            ),
            (
                "Q finite",
                Box::new(|value| {
                    value.accepted.modules[0].spin_current_tensor_apm2[0][0] = f64::INFINITY
                }),
            ),
            (
                "torque shape",
                Box::new(|value| value.accepted.modules[0].transport_torque_per_s.clear()),
            ),
            (
                "H shape",
                Box::new(|value| value.accepted.modules[0].oersted_field_apm = Some(Vec::new())),
            ),
            (
                "previous spin history",
                Box::new(|value| {
                    value
                        .transient_states
                        .get_mut("spin")
                        .unwrap()
                        .previous_spin_potential_v = None
                }),
            ),
            (
                "module keys",
                Box::new(|value| value.accepted.modules[0].module_id = "other".into()),
            ),
            (
                "module revision",
                Box::new(|value| value.accepted.modules[0].state_revision += 1),
            ),
            (
                "accepted revision",
                Box::new(|value| value.accepted.revision += 1),
            ),
            (
                "next revision gap",
                Box::new(|value| value.next_revision += 1),
            ),
            (
                "revision overflow",
                Box::new(|value| {
                    value.accepted.revision = u64::MAX;
                    value.accepted.refresh_count = u64::MAX;
                    value.refresh_count = u64::MAX;
                }),
            ),
            (
                "accepted refresh",
                Box::new(|value| value.accepted.refresh_count += 1),
            ),
            (
                "accepted spin state",
                Box::new(|value| value.accepted.modules[0].spin_potential_volts[0][0] += 1.0),
            ),
            (
                "operator revision",
                Box::new(|value| value.accepted.modules[0].operator_revision += 1),
            ),
            (
                "combined torque",
                Box::new(|value| value.accepted.combined_transport_torque_per_s[0][0] += 1.0),
            ),
            (
                "combined Oersted presence",
                Box::new(|value| {
                    value.accepted.combined_oersted_field_apm =
                        Some(vec![[0.0; 3]; value.magnetization.len()])
                }),
            ),
            (
                "empty torque formula",
                Box::new(|value| {
                    value.accepted.modules[0].torque_formula_version = Some("   ".into())
                }),
            ),
            (
                "telemetry finite",
                Box::new(|value| value.accepted.modules[0].telemetry.charge_residual_l2 = f64::NAN),
            ),
            (
                "telemetry cursor",
                Box::new(|value| value.telemetry_cursor = 0),
            ),
            (
                "thermal counter",
                Box::new(|value| value.thermal_counter += 1),
            ),
        ];
        for (label, mutate) in mutations {
            let pristine = workflow.clone();
            let mut malformed = checkpoint.clone();
            mutate(&mut malformed);
            workflow
                .restore_coupled_checkpoint(malformed)
                .expect_err(label);
            assert_eq!(workflow, pristine, "restore mutated workflow for {label}");
        }
    }

    #[test]
    fn legacy_m3_solver_state_rejects_changed_plan_and_frozen_before_publication() {
        let plan = fixed_transient_plan(1.0e-4);
        let first =
            super::super::reference::execute_reference_fdm(&plan, 1.0e-4, &[], None, None).unwrap();
        let checkpoint: FdmCoupledCheckpoint = serde_json::from_slice(
            &first
                .auxiliary_artifacts
                .iter()
                .find(|artifact| artifact.relative_path == "transport/coupled_checkpoint.json")
                .unwrap()
                .bytes,
        )
        .unwrap();
        let mut changed_plan = plan.clone();
        changed_plan.material.damping += 0.01;
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&changed_plan)
            .unwrap()
            .unwrap();
        let pristine = workflow.clone();
        let error = workflow
            .restore_coupled_checkpoint(checkpoint.clone())
            .expect_err("changed original plan must reject V1 continuation");
        assert_eq!(error.message, "coupled checkpoint plan revision mismatch");
        assert_eq!(workflow, pristine, "identity rejection mutated workflow");

        let mut frozen_plan = plan.clone();
        let mask = vec![true; plan.initial_magnetization.len()];
        let count = mask.len() as u64;
        let mut hash = Sha256::new();
        hash.update(count.to_le_bytes());
        hash.update(vec![1_u8; mask.len()]);
        let mask_sha256 = format!("{:x}", hash.finalize());
        frozen_plan.frozen_spins = Some(ResolvedFrozenSpinsPlanIR {
            schema_version: RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION.into(),
            constraint_ids: vec!["pinned".into()],
            frozen_mask: mask,
            active_dof_count: count,
            frozen_dof_count: count,
            free_dof_count: 0,
            mask_sha256: mask_sha256.clone(),
            grid_or_mesh_fingerprint: "transport-test-grid".into(),
            source_state_revision: Some(1),
            all_active_dofs_frozen: true,
            certificate: SelectionCertificateIR {
                schema_version: SELECTION_CERTIFICATE_SCHEMA_VERSION.into(),
                evaluator_id: "selection.fdm_cell_center.v1".into(),
                constraint_ids: vec!["pinned".into()],
                authored_fingerprints: vec![SelectionAuthoredFingerprintIR {
                    constraint_id: "pinned".into(),
                    selector_sha256: "a".repeat(64),
                }],
                raw_candidate_dof_count: count,
                inactive_candidate_dof_count: 0,
                active_dof_count: count,
                frozen_dof_count: count,
                free_dof_count: 0,
                bounds_m: None,
                grid_or_mesh_fingerprint: "transport-test-grid".into(),
                source_state_revision: Some(1),
                mask_sha256,
                resolved_reference_sha256: "b".repeat(64),
                warnings: Vec::new(),
            },
        });
        frozen_plan
            .frozen_spins
            .as_ref()
            .unwrap()
            .validate_intrinsic()
            .unwrap();
        for (candidate_plan, expected_frozen_refusal) in
            [(&changed_plan, false), (&frozen_plan, true)]
        {
            let mut published_steps = 0;
            let error = super::super::reference::execute_reference_fdm_with_coupled_checkpoint(
                candidate_plan,
                2.0e-4,
                &[],
                Some(crate::types::LiveStepConsumer {
                    grid: candidate_plan.grid.cells,
                    field_cadence: crate::LiveFieldCadence::every_n_steps(1),
                    initial_snapshot: true,
                    display_selection: None,
                    interrupt_requested: None,
                    on_step: &mut |_| {
                        published_steps += 1;
                        crate::StepAction::Continue
                    },
                }),
                None,
                Some(serde_json::to_value(&checkpoint).unwrap()),
            )
            .expect_err("unsupported or changed-plan continuation must fail before publication");
            if expected_frozen_refusal {
                assert_eq!(error.message, crate::FDM_CPU_TRANSPORT_EXACT_RESUME_UNSUPPORTED);
            } else {
                assert_eq!(error.message, "coupled checkpoint plan revision mismatch");
            }
            assert_eq!(published_steps, 0, "rejected restore published a live state");
        }
    }

    #[test]
    fn coupled_checkpoint_rejects_each_public_identity_mismatch() {
        let plan = fixed_transient_plan(1.0e-4);
        let workflow = FdmSpinTransportWorkflow::from_plan(&plan).unwrap().unwrap();
        let expected = workflow.checkpoint_identity.clone();
        let mut mismatches = Vec::new();
        macro_rules! mismatch {
            ($label:literal, $field:ident, $value:expr) => {{
                let mut changed = expected.clone();
                changed.$field = $value;
                mismatches.push(($label, changed));
            }};
        }
        mismatch!(
            "requested discretization",
            requested_discretization,
            "fem".into()
        );
        mismatch!("requested device", requested_device, "gpu".into());
        mismatch!("requested precision", requested_precision, "single".into());
        mismatch!(
            "requested execution mode",
            requested_execution_mode,
            "extended".into()
        );
        mismatch!(
            "resolved discretization",
            resolved_discretization,
            "fem".into()
        );
        mismatch!("resolved device", resolved_device, "gpu".into());
        mismatch!("resolved precision", resolved_precision, "single".into());
        mismatch!(
            "resolved execution mode",
            resolved_execution_mode,
            "extended".into()
        );
        mismatch!(
            "scene revision",
            scene_revision,
            expected.scene_revision ^ 1
        );
        mismatch!("plan revision", plan_revision, expected.plan_revision ^ 1);
        mismatch!("mesh revision", mesh_revision, expected.mesh_revision ^ 1);
        mismatch!(
            "material revision",
            material_revision,
            expected.material_revision ^ 1
        );
        mismatch!(
            "current operator revision",
            current_operator_revision,
            expected.current_operator_revision ^ 1
        );
        mismatch!(
            "spin operator revision",
            spin_operator_revision,
            expected.spin_operator_revision ^ 1
        );
        mismatch!(
            "Oersted operator revision",
            oersted_operator_revision,
            expected.oersted_operator_revision ^ 1
        );
        mismatch!(
            "charge cache identity",
            charge_cache_identity,
            "other-charge".into()
        );
        mismatch!(
            "spin cache identity",
            spin_cache_identity,
            "other-spin".into()
        );
        mismatch!(
            "Oersted cache identity",
            oersted_cache_identity,
            "other-oersted".into()
        );
        mismatch!("source identity", source_identity, "other-source".into());

        for (label, identity) in mismatches {
            let error = compare_checkpoint_identity(&identity, &expected)
                .expect_err("every public checkpoint identity mismatch must fail");
            assert!(error.message.contains(label), "{label}: {}", error.message);
        }
    }

    #[test]
    fn public_reference_resume_matches_uninterrupted_runner_artifact() {
        let mut plan = fixed_transient_plan(1.0e-4);
        plan.temperature = Some(300.0);
        plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            runtime_stream: None,
            policy: fullmag_ir::SeedPolicy::Fixed,
            seed: Some(77),
        });
        let display = || crate::DisplaySelectionState::default();
        let mut captured = None;
        let first = super::super::reference::execute_reference_fdm(
            &plan,
            2.0e-4,
            &[],
            Some(crate::types::LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(1),
                initial_snapshot: false,
                display_selection: Some(&display),
                interrupt_requested: None,
                on_step: &mut |update| {
                    if let Some(checkpoint) = update.coupled_checkpoint {
                        captured = Some(checkpoint);
                        crate::StepAction::Pause
                    } else {
                        crate::StepAction::Continue
                    }
                },
            }),
            None,
        )
        .unwrap();
        assert_eq!(first.result.status, crate::RunStatus::Paused);
        let checkpoint = captured.expect("live session must publish the coupled backend state");

        let uninterrupted =
            super::super::reference::execute_reference_fdm(&plan, 2.0e-4, &[], None, None).unwrap();
        let resumed = super::super::reference::execute_reference_fdm_with_coupled_checkpoint(
            &plan,
            2.0e-4,
            &[],
            None,
            None,
            Some(checkpoint),
        )
        .unwrap();
        assert_eq!(
            resumed.result.final_magnetization,
            uninterrupted.result.final_magnetization
        );
        let accepted_artifact = |run: &crate::types::ExecutedRun| {
            run.auxiliary_artifacts
                .iter()
                .find(|artifact| artifact.relative_path == "transport/spin_transport_accepted.json")
                .map(|artifact| artifact.bytes.clone())
                .expect("accepted transport artifact")
        };
        assert_eq!(
            accepted_artifact(&resumed),
            accepted_artifact(&uninterrupted)
        );
        assert_eq!(
            serde_json::to_value(resumed.result.steps.last()).unwrap(),
            serde_json::to_value(uninterrupted.result.steps.last()).unwrap()
        );
    }

    #[test]
    fn analytical_one_way_bar_materializes_charge_and_spin_quantities() {
        let plan = plan();
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect("workflow construction")
            .expect("spin workflow");
        let evaluation = workflow
            .evaluate_stage(&plan.initial_magnetization, 2.5e-12)
            .expect("stage solve");
        assert_eq!(evaluation.revision, 1);
        assert_eq!(evaluation.evaluated_time_s, 2.5e-12);
        let module = &evaluation.modules[0];
        for (cell, potential) in module.potential_volts.iter().enumerate() {
            assert!((*potential - (cell as f64 + 0.5) / 4.0).abs() < 1e-10);
        }
        for current in &module.current_density_apm2 {
            assert!((current[0] + 0.5).abs() < 1e-10);
        }
        for (cell, spin) in module.spin_potential_volts.iter().enumerate() {
            assert!((spin[0] - (cell as f64 + 0.5) / 4.0).abs() < 1e-8);
        }
        assert_eq!(module.spin_current_tensor_apm2.len(), 4);
        assert!(module
            .transport_torque_per_s
            .iter()
            .all(|value| *value == [0.0; 3]));
        workflow.commit(evaluation.clone()).expect("commit");
        assert_eq!(workflow.accepted().unwrap().revision, 1);
        workflow.rollback();
        assert_eq!(workflow.accepted().unwrap().revision, 1);
    }

    #[test]
    fn interface_artifact_identity_is_per_face_and_mapping_is_fail_closed() {
        let interface =
            |source_id: &str, negative_cell: u64, positive_cell: u64| ResolvedSpinInterfaceFaceIR {
                source_id: source_id.into(),
                face: StructuredInternalFaceIR {
                    axis: 0,
                    negative_cell,
                    positive_cell,
                },
                from_cell: negative_cell,
                to_cell: positive_cell,
                law: ResolvedSpinInterfaceLawIR::Transparent,
            };
        let first = interface("shared-source", 0, 1);
        let second = interface("shared-source", 2, 3);
        let first_id = stable_transport_interface_id("shared-source", 0, 0, 1, 0, 1);
        let second_id = stable_transport_interface_id("shared-source", 0, 2, 3, 2, 3);
        assert_ne!(
            first_id, second_id,
            "one source may author many distinct faces"
        );

        let observation =
            |axis: usize| fullmag_engine::fdm::cpu::transport::SpinInterfaceFluxObservation {
                face: fullmag_engine::fdm::cpu::transport::StructuredSpinFace {
                    axis,
                    negative_cell: 0,
                    positive_cell: 1,
                },
                incoming_longitudinal_a_per_m2: [0.0; 3],
                backflow_longitudinal_a_per_m2: [0.0; 3],
                absorbed_transverse_a_per_m2: [0.0; 3],
                spin_memory_loss_a_per_m2: [0.0; 3],
                sml_reservoir: None,
                from_side_outgoing_a_per_m2: [0.0; 3],
                to_side_transmitted_a_per_m2: [0.0; 3],
                negative_cell_flux_positive_axis_a_per_m2: [0.0; 3],
                positive_cell_flux_positive_axis_a_per_m2: [0.0; 3],
            };
        let mapped = interface_snapshot(&observation(0), &[first.clone(), second])
            .expect("unique full topology must map");
        assert_eq!(mapped.source_id, "shared-source");
        assert_eq!(mapped.stable_interface_id, first_id);
        assert!(
            interface_snapshot(&observation(0), &[]).is_err(),
            "missing match"
        );
        assert!(
            interface_snapshot(&observation(0), &[first.clone(), first]).is_err(),
            "duplicate topology match"
        );
        assert!(
            interface_snapshot(&observation(3), &[]).is_err(),
            "invalid axis must fail before any fabricated mapping"
        );
    }

    #[cfg(feature = "fdm-native-cpu")]
    #[test]
    fn explicit_native_m1_v1_crosses_rust_abi_and_publishes_native_provenance() {
        let mut plan = plan();
        let descriptor = plan.spin_transport_plans[0]
            .fdm_cpu_double
            .as_mut()
            .expect("one-way descriptor");
        descriptor.realization = fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1;
        descriptor.spin_solver.engine = "native_m1_v1".into();
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect("native workflow construction")
            .expect("native spin workflow");
        let evaluation = workflow
            .evaluate_stage(&plan.initial_magnetization, 0.0)
            .expect("native charge and spin ABI solve");
        let module = &evaluation.modules[0];
        assert_eq!(module.runtime_owner, "fdm_cpu_native_transport_m1_v1");
        assert_eq!(module.transport_realization, "native_m1_v1");
        assert!(!module.fallback_used);
        assert!(module.charge_face_current.is_some());
        assert!(module.spin_face_current.is_some());
        assert!(module.spin_reaction_channels.is_some());
        assert!(module.operator_revision > 0);
        assert_eq!(
            module.potential_volts.len(),
            plan.initial_magnetization.len()
        );
        assert_eq!(
            module.spin_current_tensor_apm2.len(),
            plan.initial_magnetization.len()
        );

        plan.fixed_timestep = Some(1.0e-15);
        plan.integrator = Some(IntegratorChoice::Heun);
        plan.gyromagnetic_ratio = 2.211e5;
        plan.material = FdmMaterialIR {
            name: "Py".into(),
            saturation_magnetisation: 8.0e5,
            exchange_stiffness: 13.0e-12,
            damping: 0.02,
            ..Default::default()
        };
        plan.enable_exchange = false;
        plan.enable_demag = false;
        let executed =
            super::super::reference::execute_reference_fdm(&plan, 1.0e-15, &[], None, None)
                .expect("public FDM runner with native transport");
        assert_eq!(executed.result.status, crate::types::RunStatus::Completed);
        let artifact = executed
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "transport/spin_transport_accepted.json")
            .expect("accepted native transport artifact");
        let document: serde_json::Value =
            serde_json::from_slice(&artifact.bytes).expect("native transport artifact JSON");
        let artifact_module = &document["evaluation"]["modules"][0];
        assert_eq!(
            artifact_module["runtime_owner"],
            "fdm_cpu_native_transport_m1_v1"
        );
        assert_eq!(artifact_module["transport_realization"], "native_m1_v1");
        assert_eq!(artifact_module["fallback_used"], false);
        assert!(artifact_module["charge_face_current"].is_object());
        assert!(artifact_module["spin_face_current"].is_object());
        assert!(artifact_module["spin_reaction_channels"].is_object());
    }

    #[cfg(feature = "fdm-native-cpu")]
    #[test]
    fn native_m1_oersted_uses_public_abi_and_fails_closed_without_fdm_certificate() {
        let mut plan = plan();
        let descriptor = plan.spin_transport_plans[0]
            .fdm_cpu_double
            .as_mut()
            .expect("one-way descriptor");
        descriptor.realization = fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1;
        descriptor.spin_solver.engine = "native_m1_v1".into();
        descriptor.oersted_source_bound = true;
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect("native workflow construction")
            .expect("native spin workflow");
        let error = workflow
            .evaluate_stage(&plan.initial_magnetization, 2.5e-12)
            .expect_err("missing FDM closure descriptor must fail closed");
        assert!(error
            .message
            .contains("global_closed_current_certificate.v1"));
        assert!(error
            .message
            .contains("public FDM ProblemIR has no closure/source-cut descriptor"));
        assert!(error
            .message
            .contains("fdm_oersted_cell_integrated_open.v1"));
        assert!(error.message.contains("oersted_fdm_fft_open.v1"));
        assert!(error.message.contains("fdm_oersted_fft_open_v1"));
        assert!(!error.message.contains("midpoint"));
    }

    #[cfg(feature = "fdm-native-cpu")]
    #[test]
    fn native_m1_v1_interface_oracle_matches_rust_owner_for_all_mixing_orientations() {
        fn mixing(
            source_id: &str,
            negative_cell: u64,
            positive_cell: u64,
            reversed: bool,
            g_up_spm2: f64,
            g_down_spm2: f64,
        ) -> ResolvedSpinInterfaceFaceIR {
            let (from_cell, to_cell) = if reversed {
                (positive_cell, negative_cell)
            } else {
                (negative_cell, positive_cell)
            };
            ResolvedSpinInterfaceFaceIR {
                source_id: source_id.into(),
                face: StructuredInternalFaceIR {
                    axis: 0,
                    negative_cell,
                    positive_cell,
                },
                from_cell,
                to_cell,
                law: ResolvedSpinInterfaceLawIR::MixingConductance {
                    g_up_spm2,
                    g_down_spm2,
                    g_r_spm2: 4.0,
                    g_i_spm2: -1.5,
                    g_sml_spm2: 0.0,
                    spin_memory_loss: None,
                    formula_version: "magnetoelectronic.fullmag.v2".into(),
                },
            }
        }
        fn solve(mut plan: FdmPlanIR, native: bool) -> FdmSpinTransportModuleSnapshot {
            let descriptor = plan.spin_transport_plans[0]
                .fdm_cpu_double
                .as_mut()
                .expect("one-way descriptor");
            descriptor.realization = if native {
                FdmCpuTransportRealizationIR::NativeM1V1
            } else {
                FdmCpuTransportRealizationIR::RustReferenceV1
            };
            descriptor.spin_solver.engine = if native { "native_m1_v1" } else { "gmres" }.into();
            FdmSpinTransportWorkflow::from_plan(&plan)
                .expect("oracle workflow")
                .expect("transport workflow")
                .evaluate_stage(&plan.initial_magnetization, 0.0)
                .expect("oracle solve")
                .modules
                .remove(0)
        }
        fn close(label: &str, left: f64, right: f64, absolute: f64, relative: f64) {
            let scale = left.abs().max(right.abs());
            assert!(
                (left - right).abs() <= absolute + relative * scale,
                "{label} owner/native mismatch: {left} != {right}"
            );
        }
        fn compare(
            reference: &FdmSpinTransportModuleSnapshot,
            native: &FdmSpinTransportModuleSnapshot,
            expected_charge_interface_count: usize,
            expected_interface_count: usize,
        ) {
            const POTENTIAL_ABS_V: f64 = 1.0e-13;
            const SPIN_POTENTIAL_ABS_V: f64 = 1.0e-12;
            const CURRENT_ABS_APM2: f64 = 1.0e-6;
            const REACTION_ABS_APM3: f64 = 1.0e-3;
            const TORQUE_ABS_PER_S: f64 = 1.0e-18;
            const POWER_ABS_W_PER_M2: f64 = 1.0e-12;
            const RELATIVE_TOLERANCE: f64 = 2.0e-9;
            assert_eq!(
                reference.potential_volts.len(),
                native.potential_volts.len()
            );
            for (left, right) in reference
                .potential_volts
                .iter()
                .zip(&native.potential_volts)
            {
                close(
                    "potential V",
                    *left,
                    *right,
                    POTENTIAL_ABS_V,
                    RELATIVE_TOLERANCE,
                );
            }
            assert_eq!(
                reference.current_density_apm2.len(),
                native.current_density_apm2.len()
            );
            for (left, right) in reference
                .current_density_apm2
                .iter()
                .flatten()
                .zip(native.current_density_apm2.iter().flatten())
            {
                close(
                    "cell Jc A/m^2",
                    *left,
                    *right,
                    CURRENT_ABS_APM2,
                    RELATIVE_TOLERANCE,
                );
            }
            let reference_charge = reference
                .charge_face_current
                .as_ref()
                .expect("reference Jc faces");
            let native_charge = native
                .charge_face_current
                .as_ref()
                .expect("native Jc faces");
            assert_eq!(reference_charge.unit, native_charge.unit);
            assert_eq!(reference_charge.orientation, native_charge.orientation);
            assert_eq!(reference_charge.x_apm2.len(), native_charge.x_apm2.len());
            assert_eq!(reference_charge.y_apm2.len(), native_charge.y_apm2.len());
            assert_eq!(reference_charge.z_apm2.len(), native_charge.z_apm2.len());
            for (left, right) in reference_charge
                .x_apm2
                .iter()
                .chain(&reference_charge.y_apm2)
                .chain(&reference_charge.z_apm2)
                .zip(
                    native_charge
                        .x_apm2
                        .iter()
                        .chain(&native_charge.y_apm2)
                        .chain(&native_charge.z_apm2),
                )
            {
                close(
                    "face Jc A/m^2",
                    *left,
                    *right,
                    CURRENT_ABS_APM2,
                    RELATIVE_TOLERANCE,
                );
            }
            assert_eq!(
                reference.charge_interface_observations.len(),
                expected_charge_interface_count
            );
            assert_eq!(
                native.charge_interface_observations.len(),
                expected_charge_interface_count
            );
            for left in &reference.charge_interface_observations {
                let matches = native
                    .charge_interface_observations
                    .iter()
                    .filter(|right| right.stable_interface_id == left.stable_interface_id)
                    .collect::<Vec<_>>();
                assert_eq!(
                    matches.len(),
                    1,
                    "charge observation identity must match once"
                );
                let right = matches[0];
                assert_eq!(left.source_id, right.source_id);
                assert_eq!(left.stable_interface_id, right.stable_interface_id);
                assert_eq!(left.axis, right.axis);
                assert_eq!(left.negative_cell, right.negative_cell);
                assert_eq!(left.positive_cell, right.positive_cell);
                assert_eq!(left.from_cell, right.from_cell);
                assert_eq!(left.to_cell, right.to_cell);
                assert_eq!(left.potential_unit, right.potential_unit);
                assert_eq!(left.current_density_unit, right.current_density_unit);
                assert_eq!(left.orientation, right.orientation);
                assert_eq!(left.g_up_spm2, right.g_up_spm2);
                assert_eq!(left.g_down_spm2, right.g_down_spm2);
                close(
                    "charge trace V",
                    left.from_potential_trace_v,
                    right.from_potential_trace_v,
                    POTENTIAL_ABS_V,
                    RELATIVE_TOLERANCE,
                );
                close(
                    "charge trace V",
                    left.to_potential_trace_v,
                    right.to_potential_trace_v,
                    POTENTIAL_ABS_V,
                    RELATIVE_TOLERANCE,
                );
                close(
                    "charge delta V",
                    left.delta_potential_trace_v,
                    right.delta_potential_trace_v,
                    POTENTIAL_ABS_V,
                    RELATIVE_TOLERANCE,
                );
                close(
                    "interface Jc A/m^2",
                    left.from_to_current_density_apm2,
                    right.from_to_current_density_apm2,
                    CURRENT_ABS_APM2,
                    RELATIVE_TOLERANCE,
                );
                close(
                    "interface Jc A/m^2",
                    left.global_face_current_density_apm2,
                    right.global_face_current_density_apm2,
                    CURRENT_ABS_APM2,
                    RELATIVE_TOLERANCE,
                );
            }
            assert_eq!(
                reference.spin_potential_volts.len(),
                native.spin_potential_volts.len()
            );
            assert_eq!(
                reference.spin_current_tensor_apm2.len(),
                native.spin_current_tensor_apm2.len()
            );
            assert_eq!(
                reference.transport_torque_per_s.len(),
                native.transport_torque_per_s.len()
            );
            for (left, right) in reference
                .spin_potential_volts
                .iter()
                .flatten()
                .zip(native.spin_potential_volts.iter().flatten())
            {
                close(
                    "spin potential V",
                    *left,
                    *right,
                    SPIN_POTENTIAL_ABS_V,
                    RELATIVE_TOLERANCE,
                );
            }
            for (left, right) in reference
                .spin_current_tensor_apm2
                .iter()
                .flatten()
                .zip(native.spin_current_tensor_apm2.iter().flatten())
            {
                close(
                    "cell Q A/m^2",
                    *left,
                    *right,
                    CURRENT_ABS_APM2,
                    RELATIVE_TOLERANCE,
                );
            }
            for (left, right) in reference
                .transport_torque_per_s
                .iter()
                .flatten()
                .zip(native.transport_torque_per_s.iter().flatten())
            {
                close(
                    "transport torque 1/s",
                    *left,
                    *right,
                    TORQUE_ABS_PER_S,
                    RELATIVE_TOLERANCE,
                );
            }
            let reference_faces = reference
                .spin_face_current
                .as_ref()
                .expect("reference Q faces");
            let native_faces = native.spin_face_current.as_ref().expect("native Q faces");
            assert_eq!(reference_faces.unit, native_faces.unit);
            assert_eq!(
                reference_faces.component_order,
                native_faces.component_order
            );
            assert_eq!(reference_faces.orientation, native_faces.orientation);
            assert_eq!(reference_faces.x_apm2.len(), native_faces.x_apm2.len());
            assert_eq!(reference_faces.y_apm2.len(), native_faces.y_apm2.len());
            assert_eq!(reference_faces.z_apm2.len(), native_faces.z_apm2.len());
            for (left, right) in reference_faces
                .x_apm2
                .iter()
                .chain(&reference_faces.y_apm2)
                .chain(&reference_faces.z_apm2)
                .flatten()
                .zip(
                    native_faces
                        .x_apm2
                        .iter()
                        .chain(&native_faces.y_apm2)
                        .chain(&native_faces.z_apm2)
                        .flatten(),
                )
            {
                close(
                    "face Q A/m^2",
                    *left,
                    *right,
                    CURRENT_ABS_APM2,
                    RELATIVE_TOLERANCE,
                );
            }
            let reference_reactions = reference
                .spin_reaction_channels
                .as_ref()
                .expect("reference reaction channels");
            let native_reactions = native
                .spin_reaction_channels
                .as_ref()
                .expect("native reaction channels");
            assert_eq!(reference_reactions.unit, native_reactions.unit);
            assert_eq!(
                reference_reactions.component_order,
                native_reactions.component_order
            );
            assert_eq!(
                reference_reactions.spin_flip_apm3.len(),
                native_reactions.spin_flip_apm3.len()
            );
            assert_eq!(
                reference_reactions.exchange_apm3.len(),
                native_reactions.exchange_apm3.len()
            );
            assert_eq!(
                reference_reactions.dephasing_apm3.len(),
                native_reactions.dephasing_apm3.len()
            );
            assert_eq!(
                reference_reactions.total_apm3.len(),
                native_reactions.total_apm3.len()
            );
            for (left, right) in reference_reactions
                .spin_flip_apm3
                .iter()
                .flatten()
                .chain(reference_reactions.exchange_apm3.iter().flatten())
                .chain(reference_reactions.dephasing_apm3.iter().flatten())
                .chain(reference_reactions.total_apm3.iter().flatten())
                .zip(
                    native_reactions
                        .spin_flip_apm3
                        .iter()
                        .flatten()
                        .chain(native_reactions.exchange_apm3.iter().flatten())
                        .chain(native_reactions.dephasing_apm3.iter().flatten())
                        .chain(native_reactions.total_apm3.iter().flatten()),
                )
            {
                close(
                    "reaction A/m^3",
                    *left,
                    *right,
                    REACTION_ABS_APM3,
                    RELATIVE_TOLERANCE,
                );
            }
            let reference_torque = reference
                .transport_torque_per_s
                .iter()
                .flatten()
                .copied()
                .collect::<Vec<_>>();
            let native_torque = native
                .transport_torque_per_s
                .iter()
                .flatten()
                .copied()
                .collect::<Vec<_>>();
            assert_eq!(reference_torque.len(), native_torque.len());
            let reference_torque_max = reference_torque
                .iter()
                .map(|value| value.abs())
                .fold(0.0_f64, f64::max);
            let native_torque_max = native_torque
                .iter()
                .map(|value| value.abs())
                .fold(0.0_f64, f64::max);
            assert!(
                reference_torque_max > 1_000.0 * TORQUE_ABS_PER_S,
                "torque oracle magnitude {reference_torque_max} 1/s must significantly exceed absolute tolerance {TORQUE_ABS_PER_S} 1/s"
            );
            assert!(
                native_torque_max > 1_000.0 * TORQUE_ABS_PER_S,
                "native torque magnitude {native_torque_max} 1/s must significantly exceed absolute tolerance {TORQUE_ABS_PER_S} 1/s"
            );
            let sign_correlation = reference_torque
                .iter()
                .zip(&native_torque)
                .map(|(left, right)| left * right)
                .sum::<f64>();
            assert!(
                sign_correlation > 0.0,
                "native torque must preserve oracle sign"
            );
            assert_eq!(reference.interface_fluxes.len(), expected_interface_count);
            assert_eq!(native.interface_fluxes.len(), expected_interface_count);
            assert_eq!(
                reference.interface_fluxes.len(),
                native.interface_fluxes.len()
            );
            for left in &reference.interface_fluxes {
                let matches = native
                    .interface_fluxes
                    .iter()
                    .filter(|right| right.stable_interface_id == left.stable_interface_id)
                    .collect::<Vec<_>>();
                assert_eq!(
                    matches.len(),
                    1,
                    "spin observation identity must match once"
                );
                let right = matches[0];
                assert_eq!(left.source_id, right.source_id);
                assert_eq!(left.stable_interface_id, right.stable_interface_id);
                assert_eq!(left.axis, right.axis);
                assert_eq!(left.negative_cell, right.negative_cell);
                assert_eq!(left.positive_cell, right.positive_cell);
                assert_eq!(left.from_cell, right.from_cell);
                assert_eq!(left.to_cell, right.to_cell);
                assert_eq!(left.current_density_unit, right.current_density_unit);
                assert_eq!(left.orientation, right.orientation);
                if left.source_id == "transparent" {
                    assert_eq!(left.incoming_longitudinal_apm2, [0.0; 3]);
                    assert_eq!(left.backflow_longitudinal_apm2, [0.0; 3]);
                    assert_eq!(left.absorbed_transverse_apm2, [0.0; 3]);
                    assert_eq!(left.spin_memory_loss_apm2, [0.0; 3]);
                    assert_eq!(left.sml_reservoir, None);
                    let transmitted_max = left
                        .from_side_outgoing_apm2
                        .into_iter()
                        .chain(left.to_side_transmitted_apm2)
                        .chain(left.negative_cell_flux_positive_axis_apm2)
                        .chain(left.positive_cell_flux_positive_axis_apm2)
                        .map(f64::abs)
                        .fold(0.0_f64, f64::max);
                    assert!(
                        transmitted_max > 1_000.0 * CURRENT_ABS_APM2,
                        "transparent record must carry non-vacuous Q; max={transmitted_max} A/m^2"
                    );
                }
                for (left, right) in left
                    .incoming_longitudinal_apm2
                    .into_iter()
                    .chain(left.backflow_longitudinal_apm2)
                    .chain(left.absorbed_transverse_apm2)
                    .chain(left.spin_memory_loss_apm2)
                    .chain(left.negative_cell_flux_positive_axis_apm2)
                    .chain(left.positive_cell_flux_positive_axis_apm2)
                    .chain(left.from_side_outgoing_apm2)
                    .chain(left.to_side_transmitted_apm2)
                    .zip(
                        right
                            .incoming_longitudinal_apm2
                            .into_iter()
                            .chain(right.backflow_longitudinal_apm2)
                            .chain(right.absorbed_transverse_apm2)
                            .chain(right.spin_memory_loss_apm2)
                            .chain(right.negative_cell_flux_positive_axis_apm2)
                            .chain(right.positive_cell_flux_positive_axis_apm2)
                            .chain(right.from_side_outgoing_apm2)
                            .chain(right.to_side_transmitted_apm2),
                    )
                {
                    close(
                        "interface Q A/m^2",
                        left,
                        right,
                        CURRENT_ABS_APM2,
                        RELATIVE_TOLERANCE,
                    );
                }
                match (&left.sml_reservoir, &right.sml_reservoir) {
                    (None, None) => {}
                    (Some(left), Some(right)) => {
                        for (left, right) in left
                            .reservoir_potential_v
                            .into_iter()
                            .zip(right.reservoir_potential_v)
                        {
                            close(
                                "SML reservoir potential V",
                                left,
                                right,
                                SPIN_POTENTIAL_ABS_V,
                                RELATIVE_TOLERANCE,
                            );
                        }
                        for (left, right) in left
                            .normal_to_reservoir_apm2
                            .into_iter()
                            .chain(left.ferromagnet_to_reservoir_apm2)
                            .chain(left.reservoir_to_lattice_apm2)
                            .zip(
                                right
                                    .normal_to_reservoir_apm2
                                    .into_iter()
                                    .chain(right.ferromagnet_to_reservoir_apm2)
                                    .chain(right.reservoir_to_lattice_apm2),
                            )
                        {
                            close(
                                "SML reservoir current A/m^2",
                                left,
                                right,
                                CURRENT_ABS_APM2,
                                RELATIVE_TOLERANCE,
                            );
                        }
                        close(
                            "SML reservoir surface power W/m^2",
                            left.surface_power_w_per_m2,
                            right.surface_power_w_per_m2,
                            POWER_ABS_W_PER_M2,
                            RELATIVE_TOLERANCE,
                        );
                    }
                    _ => panic!("SML reservoir option mismatch"),
                }
            }
        }

        let cases = [
            vec![ResolvedSpinInterfaceFaceIR {
                source_id: "transparent".into(),
                face: StructuredInternalFaceIR {
                    axis: 0,
                    negative_cell: 1,
                    positive_cell: 2,
                },
                from_cell: 1,
                to_cell: 2,
                law: ResolvedSpinInterfaceLawIR::Transparent,
            }],
            vec![mixing("full", 1, 2, false, 7.0, 3.0)],
            vec![mixing("transverse-only", 1, 2, false, 0.0, 0.0)],
            vec![mixing("reversed", 1, 2, true, 7.0, 3.0)],
            vec![
                mixing("multiple", 2, 3, true, 5.0, 2.0),
                mixing("multiple", 0, 1, false, 7.0, 3.0),
            ],
        ];
        for interfaces in cases {
            let mut fixture = plan();
            let descriptor = fixture.spin_transport_plans[0]
                .fdm_cpu_double
                .as_mut()
                .expect("one-way descriptor");
            let multiple = interfaces.len() > 1;
            descriptor.interfaces = interfaces;
            descriptor.region_ids = if multiple {
                vec![0, 1, 1, 2]
            } else {
                vec![0, 0, 1, 1]
            };
            descriptor.polarization_p = vec![0.2; 4];
            descriptor.theta_sh = vec![0.1; 4];
            descriptor.reactions = vec![
                ResolvedSpinReactionLengthsIR {
                    spin_flip_m: Some(2.0),
                    exchange_m: Some(3.0),
                    dephasing_m: Some(4.0),
                };
                4
            ];
            descriptor.torque_target_cells = vec![true; 4];
            descriptor.spin_boundaries[0].condition =
                ResolvedSpinBoundaryConditionIR::SpecifiedPotential {
                    value_v: [1.0, 2.0, 3.0],
                };
            let expected_charge_interface_count = descriptor
                .interfaces
                .iter()
                .filter(|interface| {
                    matches!(
                        interface.law,
                        ResolvedSpinInterfaceLawIR::MixingConductance { .. }
                    )
                })
                .count();
            let expected_interface_count = descriptor.interfaces.len();
            let reference = solve(fixture.clone(), false);
            let native = solve(fixture, true);
            compare(
                &reference,
                &native,
                expected_charge_interface_count,
                expected_interface_count,
            );
            assert!(reference
                .interface_fluxes
                .iter()
                .all(|observation| observation.sml_reservoir.is_none()));
            assert!(native
                .interface_fluxes
                .iter()
                .all(|observation| observation.sml_reservoir.is_none()));
            type SnapshotMutation = fn(&mut FdmSpinTransportModuleSnapshot);
            let omitted_snapshot_metadata_mutations: [(&str, SnapshotMutation); 7] = [
                ("charge face unit", |snapshot| {
                    snapshot
                        .charge_face_current
                        .as_mut()
                        .expect("charge face snapshot")
                        .unit = "bad".into();
                }),
                ("charge face orientation", |snapshot| {
                    snapshot
                        .charge_face_current
                        .as_mut()
                        .expect("charge face snapshot")
                        .orientation = "bad".into();
                }),
                ("spin face unit", |snapshot| {
                    snapshot
                        .spin_face_current
                        .as_mut()
                        .expect("spin face snapshot")
                        .unit = "bad".into();
                }),
                ("spin face component order", |snapshot| {
                    snapshot
                        .spin_face_current
                        .as_mut()
                        .expect("spin face snapshot")
                        .component_order = "bad".into();
                }),
                ("spin face orientation", |snapshot| {
                    snapshot
                        .spin_face_current
                        .as_mut()
                        .expect("spin face snapshot")
                        .orientation = "bad".into();
                }),
                ("spin reaction unit", |snapshot| {
                    snapshot
                        .spin_reaction_channels
                        .as_mut()
                        .expect("spin reaction snapshot")
                        .unit = "bad".into();
                }),
                ("spin reaction component order", |snapshot| {
                    snapshot
                        .spin_reaction_channels
                        .as_mut()
                        .expect("spin reaction snapshot")
                        .component_order = "bad".into();
                }),
            ];
            for (field, mutate) in omitted_snapshot_metadata_mutations {
                let mut mutated = native.clone();
                mutate(&mut mutated);
                assert!(
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        compare(
                            &reference,
                            &mutated,
                            expected_charge_interface_count,
                            expected_interface_count,
                        )
                    }))
                    .is_err(),
                    "full snapshot comparator must reject mutated {field}"
                );
            }
            let omitted_spin_field_mutations: [(&str, SnapshotMutation); 4] = [
                ("spin current unit", |snapshot| {
                    snapshot.interface_fluxes[0].current_density_unit = "bad".into();
                }),
                ("spin orientation", |snapshot| {
                    snapshot.interface_fluxes[0].orientation = "bad".into();
                }),
                ("spin memory loss channel", |snapshot| {
                    snapshot.interface_fluxes[0].spin_memory_loss_apm2[0] += 1.0;
                }),
                ("unexpected spin memory loss reservoir", |snapshot| {
                    snapshot.interface_fluxes[0].sml_reservoir =
                        Some(FdmSpinMemoryLossReservoirSnapshot {
                            reservoir_potential_v: [1.0; 3],
                            normal_to_reservoir_apm2: [2.0; 3],
                            ferromagnet_to_reservoir_apm2: [3.0; 3],
                            reservoir_to_lattice_apm2: [4.0; 3],
                            surface_power_w_per_m2: 5.0,
                        });
                }),
            ];
            for (field, mutate) in omitted_spin_field_mutations {
                let mut mutated = native.clone();
                mutate(&mut mutated);
                assert!(
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        compare(
                            &reference,
                            &mutated,
                            expected_charge_interface_count,
                            expected_interface_count,
                        )
                    }))
                    .is_err(),
                    "full interface comparator must reject mutated {field}"
                );
            }
            if expected_charge_interface_count > 0 {
                let omitted_charge_field_mutations: [(&str, SnapshotMutation); 3] = [
                    ("charge potential unit", |snapshot| {
                        snapshot.charge_interface_observations[0].potential_unit = "bad".into();
                    }),
                    ("charge current unit", |snapshot| {
                        snapshot.charge_interface_observations[0].current_density_unit =
                            "bad".into();
                    }),
                    ("charge orientation", |snapshot| {
                        snapshot.charge_interface_observations[0].orientation = "bad".into();
                    }),
                ];
                for (field, mutate) in omitted_charge_field_mutations {
                    let mut mutated = native.clone();
                    mutate(&mut mutated);
                    assert!(
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            compare(
                                &reference,
                                &mutated,
                                expected_charge_interface_count,
                                expected_interface_count,
                            )
                        }))
                        .is_err(),
                        "full interface comparator must reject mutated {field}"
                    );
                }
            }
            if native
                .charge_interface_observations
                .iter()
                .any(|observation| observation.g_up_spm2 == 0.0 && observation.g_down_spm2 == 0.0)
            {
                assert!(native
                    .charge_interface_observations
                    .iter()
                    .all(|observation| observation.from_to_current_density_apm2 == 0.0));
            }
        }
    }

    #[test]
    fn native_m1_v1_runtime_preflight_rejects_extended_or_missing_enclosing_mode() {
        let mut extended = plan();
        let descriptor = extended.spin_transport_plans[0]
            .fdm_cpu_double
            .as_mut()
            .expect("one-way descriptor");
        descriptor.realization = fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1;
        descriptor.spin_solver.engine = "native_m1_v1".into();
        descriptor.enclosing_execution_mode = ExecutionMode::Extended;
        let error = FdmSpinTransportWorkflow::from_plan(&extended)
            .expect_err("global extended plus module strict must fail runtime preflight");
        assert!(error.message.contains("enclosing strict mode"));

        let mut missing = plan();
        let descriptor = missing.spin_transport_plans[0]
            .fdm_cpu_double
            .take()
            .expect("one-way descriptor");
        let mut encoded = serde_json::to_value(descriptor).expect("serialize descriptor");
        encoded
            .as_object_mut()
            .expect("descriptor JSON object")
            .remove("enclosing_execution_mode");
        let mut decoded: ResolvedFdmSpinTransportIR =
            serde_json::from_value(encoded).expect("legacy descriptor must deserialize safely");
        assert_eq!(decoded.enclosing_execution_mode, ExecutionMode::Extended);
        decoded.realization = fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1;
        decoded.spin_solver.engine = "native_m1_v1".into();
        missing.spin_transport_plans[0].fdm_cpu_double = Some(decoded);
        let error = FdmSpinTransportWorkflow::from_plan(&missing)
            .expect_err("missing enclosing mode must default fail-closed");
        assert!(error.message.contains("enclosing strict mode"));
    }

    #[test]
    fn resolved_mask_lengths_must_match_the_fdm_grid() {
        type Mutation = fn(&mut ResolvedFdmSpinTransportIR);
        let cases: [(&str, Mutation); 7] = [
            ("short transport", |descriptor| {
                descriptor.transport_active_mask.pop();
            }),
            ("short magnetic", |descriptor| {
                descriptor.magnetic_active_mask.pop();
            }),
            ("short torque target", |descriptor| {
                descriptor.torque_target_masks = vec![ResolvedFdmTorqueTargetMaskIR {
                    torque_module_id: "torque".into(),
                    target: RegionRefIR {
                        object_id: "fm".into(),
                        region_id: None,
                    },
                    active_mask: vec![false; 3],
                }];
            }),
            ("empty transport with new magnetic", |descriptor| {
                descriptor.transport_active_mask.clear();
            }),
            ("empty magnetic with new transport", |descriptor| {
                descriptor.magnetic_active_mask.clear();
            }),
            ("empty torque target record", |descriptor| {
                descriptor.torque_target_masks = vec![ResolvedFdmTorqueTargetMaskIR {
                    torque_module_id: "torque".into(),
                    target: RegionRefIR {
                        object_id: "fm".into(),
                        region_id: None,
                    },
                    active_mask: vec![],
                }];
            }),
            ("target record with legacy main masks", |descriptor| {
                descriptor.transport_active_mask.clear();
                descriptor.magnetic_active_mask.clear();
                descriptor.torque_target_masks = vec![ResolvedFdmTorqueTargetMaskIR {
                    torque_module_id: "torque".into(),
                    target: RegionRefIR {
                        object_id: "fm".into(),
                        region_id: None,
                    },
                    active_mask: vec![false; 4],
                }];
            }),
        ];

        for (field, mutate) in cases {
            let mut invalid = plan();
            let descriptor = invalid.spin_transport_plans[0]
                .fdm_cpu_double
                .as_mut()
                .expect("one-way descriptor");
            mutate(descriptor);
            let error = FdmSpinTransportWorkflow::from_plan(&invalid)
                .expect_err("partial or malformed resolved masks must fail closed");
            assert!(
                error.message.contains("resolved mask"),
                "missing {field} mask diagnostic: {}",
                error.message
            );
        }
    }

    #[test]
    fn torque_target_mask_union_must_match_the_aggregate_mask() {
        type Mutation = fn(&mut ResolvedFdmSpinTransportIR);
        let cases: [(&str, Mutation, bool); 3] = [
            (
                "nonempty per-target union with stale all-false aggregate",
                |descriptor| {
                    descriptor.torque_target_masks = vec![ResolvedFdmTorqueTargetMaskIR {
                        torque_module_id: "torque".into(),
                        target: RegionRefIR {
                            object_id: "fm".into(),
                            region_id: None,
                        },
                        active_mask: vec![true, false, false, false],
                    }];
                    descriptor.torque_target_cells = vec![false; 4];
                },
                false,
            ),
            (
                "empty target list with stale nonempty aggregate",
                |descriptor| {
                    descriptor.torque_target_masks.clear();
                    descriptor.torque_target_cells = vec![true, false, false, false];
                },
                false,
            ),
            (
                "empty target list with exact all-false aggregate",
                |descriptor| {
                    descriptor.torque_target_masks.clear();
                    descriptor.torque_target_cells = vec![false; 4];
                },
                true,
            ),
        ];

        for (case, mutate, accepted) in cases {
            let mut candidate = plan();
            let descriptor = candidate.spin_transport_plans[0]
                .fdm_cpu_double
                .as_mut()
                .expect("one-way descriptor");
            mutate(descriptor);
            let result = FdmSpinTransportWorkflow::from_plan(&candidate);
            if accepted {
                assert!(result
                    .unwrap_or_else(|error| panic!("{case} must be accepted: {error:?}"))
                    .is_some());
            } else {
                let error = result.expect_err(&format!(
                    "{case} must reject before stale torque targets can execute"
                ));
                assert!(
                    error.message.contains("torque target mask union"),
                    "{case} returned the wrong diagnostic: {}",
                    error.message
                );
            }
        }
    }

    #[test]
    fn empty_legacy_resolved_masks_remain_compatible() {
        let mut legacy = plan();
        let descriptor = legacy.spin_transport_plans[0]
            .fdm_cpu_double
            .as_mut()
            .expect("one-way descriptor");
        descriptor.transport_active_mask.clear();
        descriptor.magnetic_active_mask.clear();
        descriptor.torque_target_masks.clear();
        descriptor.torque_target_cells[0] = true;

        assert!(FdmSpinTransportWorkflow::from_plan(&legacy)
            .expect("empty legacy masks must remain accepted")
            .is_some());
    }

    #[cfg(not(feature = "fdm-native-cpu"))]
    #[test]
    fn native_m1_v1_plan_never_falls_back_when_runner_feature_is_absent() {
        let mut plan = plan();
        let descriptor = plan.spin_transport_plans[0]
            .fdm_cpu_double
            .as_mut()
            .expect("one-way descriptor");
        descriptor.realization = fullmag_ir::FdmCpuTransportRealizationIR::NativeM1V1;
        descriptor.spin_solver.engine = "native_m1_v1".into();
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect("plan validation must not select another realization")
            .expect("spin workflow");
        let error = workflow
            .evaluate_stage(&plan.initial_magnetization, 0.0)
            .expect_err("missing native feature must fail without fallback");
        assert!(error.message.contains("fallback is forbidden"));
    }

    #[test]
    fn one_way_current_envelope_is_re_evaluated_at_each_fdm_stage() {
        let mut plan = plan();
        plan.spin_transport_plans[0]
            .fdm_cpu_double
            .as_mut()
            .expect("one-way descriptor")
            .time_envelope = Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 2.0 });
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect("workflow construction")
            .expect("spin workflow");
        let evaluation = workflow
            .evaluate_stage(&plan.initial_magnetization, 2.5e-12)
            .expect("stage solve");
        let module = &evaluation.modules[0];
        assert_eq!(module.evaluated_envelope_multiplier, 2.0);
        for current in &module.current_density_apm2 {
            assert!((current[0] + 1.0).abs() < 1.0e-10);
        }
        for (cell, potential) in module.potential_volts.iter().enumerate() {
            assert!((*potential - 2.0 * (cell as f64 + 0.5) / 4.0).abs() < 1.0e-10);
        }
    }

    #[test]
    fn reciprocal_m2_current_envelope_is_re_evaluated_at_each_fdm_stage() {
        let plan = reciprocal_plan();
        let mut scaled_plan = plan.clone();
        scaled_plan.spin_transport_plans[0]
            .fdm_cpu_double_reciprocal
            .as_mut()
            .expect("reciprocal descriptor")
            .time_envelope = Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 2.0 });

        let mut baseline = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect("baseline workflow construction")
            .expect("baseline spin workflow");
        let baseline_evaluation = baseline
            .evaluate_stage(&plan.initial_magnetization, 2.5e-12)
            .expect("baseline reciprocal stage solve");
        let mut scaled = FdmSpinTransportWorkflow::from_plan(&scaled_plan)
            .expect("scaled workflow construction")
            .expect("scaled spin workflow");
        let scaled_evaluation = scaled
            .evaluate_stage(&scaled_plan.initial_magnetization, 2.5e-12)
            .expect("scaled reciprocal stage solve");

        let baseline_module = &baseline_evaluation.modules[0];
        let scaled_module = &scaled_evaluation.modules[0];
        assert_eq!(scaled_module.evaluated_envelope_multiplier, 2.0);
        for (scaled, baseline) in scaled_module
            .potential_volts
            .iter()
            .zip(&baseline_module.potential_volts)
        {
            assert!((scaled - 2.0 * baseline).abs() < 1.0e-9);
        }
        for (scaled, baseline) in scaled_module
            .current_density_apm2
            .iter()
            .zip(&baseline_module.current_density_apm2)
        {
            for component in 0..3 {
                assert!((scaled[component] - 2.0 * baseline[component]).abs() < 1.0e-9);
            }
        }
    }

    fn analytical_direct_she_evaluation(nz: usize) -> (FdmPlanIR, FdmSpinTransportEvaluation) {
        let nx = 3usize;
        let thickness_m: f64 = 4.0;
        let lambda_sf_m: f64 = 1.1;
        let sigma_spm: f64 = 5.0;
        let sigma_s_spm: f64 = 4.0;
        let theta_sh: f64 = 0.2;
        let cell_count = nx * nz;
        let mut plan = plan();
        plan.grid.cells = [nx as u32, 1, nz as u32];
        plan.cell_size = [1.0, 1.0, thickness_m / nz as f64];
        plan.active_mask = Some(vec![true; cell_count]);
        plan.initial_magnetization = vec![[0.0, 0.0, 1.0]; cell_count];

        let resolved = &mut plan.spin_transport_plans[0];
        resolved.capabilities = vec!["transport.spin.direct_she".into()];
        let descriptor = resolved
            .fdm_cpu_double
            .as_mut()
            .expect("one-way FDM descriptor");
        descriptor.transport_active_mask = vec![true; cell_count];
        descriptor.magnetic_active_mask = vec![true; cell_count];
        descriptor.charge_active_cells = vec![true; cell_count];
        descriptor.charge_conductivity_spm = vec![sigma_spm; cell_count];
        descriptor.charge_boundaries = vec![
            boundary_face(
                StructuredBoundaryFaceIR::XMin,
                ResolvedChargeBoundaryConditionIR::Voltage { potential_v: 1.5 },
            ),
            boundary_face(
                StructuredBoundaryFaceIR::XMax,
                ResolvedChargeBoundaryConditionIR::Voltage { potential_v: -1.5 },
            ),
            boundary_face(
                StructuredBoundaryFaceIR::YMin,
                ResolvedChargeBoundaryConditionIR::Insulating,
            ),
            boundary_face(
                StructuredBoundaryFaceIR::YMax,
                ResolvedChargeBoundaryConditionIR::Insulating,
            ),
            boundary_face(
                StructuredBoundaryFaceIR::ZMin,
                ResolvedChargeBoundaryConditionIR::Insulating,
            ),
            boundary_face(
                StructuredBoundaryFaceIR::ZMax,
                ResolvedChargeBoundaryConditionIR::Insulating,
            ),
        ];
        descriptor.spin_active_cells = vec![true; cell_count];
        descriptor.spin_conductivity_spm = vec![sigma_s_spm; cell_count];
        descriptor.polarization_p = vec![0.0; cell_count];
        descriptor.theta_sh = vec![theta_sh; cell_count];
        descriptor.reactions = vec![
            ResolvedSpinReactionLengthsIR {
                spin_flip_m: Some(lambda_sf_m),
                exchange_m: None,
                dephasing_m: None,
            };
            cell_count
        ];
        descriptor.region_ids = vec![0; cell_count];
        descriptor.spin_boundaries = vec![
            spin_boundary_face(
                StructuredBoundaryFaceIR::XMin,
                ResolvedSpinBoundaryConditionIR::SpinInsulating,
            ),
            spin_boundary_face(
                StructuredBoundaryFaceIR::XMax,
                ResolvedSpinBoundaryConditionIR::SpinInsulating,
            ),
            spin_boundary_face(
                StructuredBoundaryFaceIR::YMin,
                ResolvedSpinBoundaryConditionIR::SpinInsulating,
            ),
            spin_boundary_face(
                StructuredBoundaryFaceIR::YMax,
                ResolvedSpinBoundaryConditionIR::SpinInsulating,
            ),
            spin_boundary_face(
                StructuredBoundaryFaceIR::ZMin,
                ResolvedSpinBoundaryConditionIR::SpinInsulating,
            ),
            spin_boundary_face(
                StructuredBoundaryFaceIR::ZMax,
                ResolvedSpinBoundaryConditionIR::SpinInsulating,
            ),
        ];
        descriptor.torque_target_cells = vec![false; cell_count];
        descriptor.saturation_magnetization_apm = vec![8.0e5; cell_count];

        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect("workflow construction")
            .expect("spin workflow");
        let evaluation = workflow
            .evaluate_stage(&plan.initial_magnetization, 2.5e-12)
            .expect("direct-SHE stage solve");
        (plan, evaluation)
    }

    #[test]
    fn analytical_direct_she_film_materializes_signed_profile_and_flux() {
        let nz = 48usize;
        let nx = 3usize;
        let thickness_m: f64 = 4.0;
        let lambda_sf_m: f64 = 1.1;
        let sigma_spm: f64 = 5.0;
        let sigma_s_spm: f64 = 4.0;
        let theta_sh: f64 = 0.2;
        let cell_count = nx * nz;
        let (plan, evaluation) = analytical_direct_she_evaluation(nz);
        let module = &evaluation.modules[0];
        let amplitude = 2.0 * theta_sh * sigma_spm * 1.0 * lambda_sf_m
            / (sigma_s_spm * (0.5 * thickness_m / lambda_sf_m).cosh());
        let dz = thickness_m / nz as f64;
        for z in 0..nz {
            let cell = 1 + nx * z;
            let coordinate = (z as f64 + 0.5) * dz - 0.5 * thickness_m;
            let exact = amplitude * (coordinate / lambda_sf_m).sinh();
            assert!((module.spin_potential_volts[cell][1] - exact).abs() < 2.0e-4);
            assert!(module.spin_potential_volts[cell][0].abs() < 2.0e-11);
            assert!(module.spin_potential_volts[cell][2].abs() < 2.0e-11);
            assert!((module.current_density_apm2[cell][0] - sigma_spm).abs() < 1.0e-10);
        }
        assert!(module.telemetry.spin_scaled_residual < 1.0e-10);
        assert_eq!(
            module.constitutive_version,
            "transport_constitutive.one_way.fullmag.v1"
        );
        assert_eq!(module.spin_operator_version, "fv_spin_upwind_v1");
        assert_eq!(module.spin_current_tensor_apm2.len(), cell_count);
        assert_eq!(plan.grid.cells, [nx as u32, 1, nz as u32]);
    }

    #[test]
    fn analytical_direct_she_film_converges_on_three_z_resolutions() {
        let nx = 3usize;
        let thickness_m: f64 = 4.0;
        let lambda_sf_m: f64 = 1.1;
        let sigma_spm: f64 = 5.0;
        let sigma_s_spm: f64 = 4.0;
        let theta_sh: f64 = 0.2;
        let amplitude = 2.0 * theta_sh * sigma_spm * lambda_sf_m
            / (sigma_s_spm * (0.5 * thickness_m / lambda_sf_m).cosh());
        let mut relative_errors = Vec::new();
        let mut residuals = Vec::new();
        let mut balance_closures = Vec::new();

        for nz in [24usize, 48, 96] {
            let (plan, evaluation) = analytical_direct_she_evaluation(nz);
            let module = &evaluation.modules[0];
            let dz = thickness_m / nz as f64;
            let mut error_squared = 0.0;
            let mut reference_squared = 0.0;
            for z in 0..nz {
                let cell = 1 + nx * z;
                let coordinate = (z as f64 + 0.5) * dz - 0.5 * thickness_m;
                let exact = amplitude * (coordinate / lambda_sf_m).sinh();
                let error = module.spin_potential_volts[cell][1] - exact;
                error_squared += error * error;
                reference_squared += exact * exact;
                assert!((module.current_density_apm2[cell][0] - sigma_spm).abs() < 1.0e-10);
            }
            relative_errors.push((error_squared / reference_squared).sqrt());
            residuals.push(module.telemetry.spin_scaled_residual);
            balance_closures.push(module.telemetry.spin_relative_balance_closure);
            assert_eq!(plan.grid.cells, [nx as u32, 1, nz as u32]);
        }

        assert!(
            relative_errors[1] < relative_errors[0] && relative_errors[2] < relative_errors[1],
            "direct-SHE profile error must decrease with z refinement: {relative_errors:?}"
        );
        assert!(
            relative_errors[2] < 0.75 * relative_errors[0],
            "three-grid direct-SHE refinement is too weak: {relative_errors:?}"
        );
        assert!(
            residuals.iter().all(|value| *value < 1.0e-10),
            "all refined solves must satisfy the residual gate: {residuals:?}"
        );
        assert!(
            balance_closures.iter().all(|value| *value < 1.0e-10),
            "all refined solves must satisfy the spin balance gate: {balance_closures:?}"
        );
    }

    #[test]
    fn reciprocal_bar_uses_exact_revision_warm_start_and_corrected_stage_lte_gate() {
        let plan = reciprocal_plan();
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect("reciprocal workflow construction")
            .expect("spin workflow");
        let accepted = workflow
            .evaluate_stage(&plan.initial_magnetization, 0.0)
            .expect("initial reciprocal solve");
        workflow
            .commit(accepted)
            .expect("commit initial reciprocal state");

        let predictor = workflow
            .evaluate_stage(&plan.initial_magnetization, 1e-12)
            .expect("predictor reciprocal solve");
        assert_eq!(
            predictor.modules[0].telemetry.warm_start_used,
            Some(true),
            "exact state/operator revision should reuse the accepted coupled state"
        );
        let corrected = workflow
            .evaluate_stage_with_lte(
                &plan.initial_magnetization,
                1e-12,
                Some(TransportStageErrorBudget {
                    dt_s: 1e-12,
                    embedded_error_m: &vec![[1.0, 0.0, 0.0]; plan.initial_magnetization.len()],
                    frozen_cells: None,
                }),
                Some(&predictor),
            )
            .expect("corrected reciprocal solve should satisfy its LTE budget");
        let module = &corrected.modules[0];
        assert_eq!(
            module.constitutive_version,
            "transport_constitutive.reciprocal.fullmag.v1"
        );
        assert!(module.telemetry.nonlinear_iterations.is_some());
        assert_eq!(module.telemetry.transport_outer_error_ratio, Some(0.0));
    }

    #[test]
    fn reciprocal_m2_runner_materializes_ishe_and_direct_she_channels() {
        let mut plan = reciprocal_plan();
        let resolved = &mut plan.spin_transport_plans[0];
        let descriptor = resolved
            .fdm_cpu_double_reciprocal
            .as_mut()
            .expect("reciprocal descriptor fixture");
        for material in &mut descriptor.reciprocal_materials {
            material.theta_sh = 0.2;
        }
        for boundary in &mut descriptor.spin_boundaries {
            boundary.condition = match boundary.face {
                StructuredBoundaryFaceIR::XMin => {
                    ResolvedSpinBoundaryConditionIR::SpecifiedPotential {
                        value_v: [0.0, 0.0, 0.0],
                    }
                }
                StructuredBoundaryFaceIR::XMax => {
                    ResolvedSpinBoundaryConditionIR::SpecifiedPotential {
                        value_v: [0.0, 0.0, 1.0],
                    }
                }
                _ => ResolvedSpinBoundaryConditionIR::SpinInsulating,
            };
        }

        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect("reciprocal workflow construction")
            .expect("spin workflow");
        let evaluation = workflow
            .evaluate_stage(&plan.initial_magnetization, 0.0)
            .expect("reciprocal M2 stage solve");
        let module = &evaluation.modules[0];
        let expected = ReciprocalConstitutiveMaterial {
            sigma_s_per_m: 2.0,
            sigma_spin_s_per_m: 4.0,
            sigma_parallel_s_per_m: 2.0,
            sigma_perpendicular_s_per_m: 2.0,
            sigma_ahe_s_per_m: 0.0,
            polarization: 0.0,
            spin_hall_angle: 0.2,
        }
        .evaluate(
            [-0.25, 0.0, 0.0],
            [[0.0, 0.0, -0.125], [0.0; 3], [0.0; 3]],
            [0.0, 0.0, 1.0],
        )
        .expect("manufactured reciprocal response");

        for cell in 0..4 {
            let expected_potential = (cell as f64 + 0.5) / 4.0;
            assert!((module.potential_volts[cell] - expected_potential).abs() < 1.0e-10);
            assert!((module.spin_potential_volts[cell][2] - expected_potential).abs() < 1.0e-10);
            assert!(module.spin_potential_volts[cell][0].abs() < 1.0e-10);
            assert!(module.spin_potential_volts[cell][1].abs() < 1.0e-10);
            for component in 0..3 {
                assert!(
                    (module.current_density_apm2[cell][component]
                        - expected.charge_current_density_a_per_m2[component])
                        .abs()
                        < 1.0e-10,
                    "cell {cell} charge component {component}: {:?} != {:?}",
                    module.current_density_apm2[cell],
                    expected.charge_current_density_a_per_m2
                );
            }
            let tensor = module.spin_current_tensor_apm2[cell];
            for (index, expected_value) in expected
                .spin_current_density_a_per_m2
                .iter()
                .flatten()
                .enumerate()
            {
                assert!(
                    (tensor[index] - expected_value).abs() < 1.0e-10,
                    "cell {cell} spin tensor component {index}: {tensor:?}"
                );
            }
        }
        assert!(module.current_density_apm2[0][1] > 0.0);
        assert!(module.spin_current_tensor_apm2[0][5] > 0.0);
        assert!(module.telemetry.scaled_charge_residual.unwrap() <= 1.0e-9);
        assert!(module.telemetry.spin_scaled_residual <= 1.0e-9);
        assert!(module.telemetry.charge_balance_relative.unwrap() <= 1.0e-9);
        assert!(module.telemetry.spin_balance_relative.unwrap() <= 1.0e-9);
        assert_eq!(
            module.constitutive_version,
            "transport_constitutive.reciprocal.fullmag.v1"
        );
        assert_eq!(
            module.spin_operator_version,
            "fdm_coupled_charge_spin_fv_block_gmres.v1"
        );
    }

    #[test]
    fn reciprocal_descriptor_fails_closed_when_paired_with_one_way_descriptor() {
        let mut plan = reciprocal_plan();
        // Explicitly materialize the illegal dual-descriptor shape from the
        // canonical one-way fixture.
        let one_way_plan = self::plan();
        let one_way = one_way_plan.spin_transport_plans[0]
            .fdm_cpu_double
            .clone()
            .expect("one-way descriptor fixture");
        plan.spin_transport_plans[0].fdm_cpu_double = Some(one_way);
        let error = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect_err("dual descriptors must fail closed");
        assert!(error.message.contains("exactly one"));
    }

    #[test]
    fn rejected_transport_attempt_restores_revision_and_refresh_counters() {
        let plan = reciprocal_plan();
        let mut workflow = FdmSpinTransportWorkflow::from_plan(&plan)
            .expect("workflow construction")
            .expect("spin workflow");
        let accepted = workflow
            .evaluate_stage(&plan.initial_magnetization, 0.0)
            .expect("accepted solve");
        workflow.commit(accepted).expect("initial commit");
        workflow.begin_attempt().expect("begin attempt");
        let discarded = workflow
            .evaluate_stage(&plan.initial_magnetization, 1e-12)
            .expect("discarded stage");
        assert_eq!(discarded.revision, 2);
        workflow.rollback();
        let retried = workflow
            .evaluate_stage(&plan.initial_magnetization, 1e-12)
            .expect("retried stage");
        assert_eq!(retried.revision, 2);
        assert_eq!(retried.refresh_count, 2);
        assert_eq!(workflow.accepted().unwrap().revision, 1);
    }

    #[test]
    fn reference_runner_executes_fixed_coupled_ars_and_publishes_only_accepted_transient_state() {
        let mut plan = plan();
        let resolved = &mut plan.spin_transport_plans[0];
        let mut steady_operator = resolved.fdm_cpu_double.take().unwrap();
        let count = steady_operator.spin_active_cells.len();
        steady_operator.theta_sh.fill(0.2);
        resolved.capabilities = vec!["transport.spin.transient_drift_diffusion".into()];
        resolved.fdm_cpu_double_transient = Some(ResolvedFdmTransientSpinTransportIR {
            descriptor_schema: "fullmag.fdm.transient_spin_transport_descriptor.v1".into(),
            steady_operator,
            spin_capacitance_as_per_v_m3: vec![2.0; count],
            capacitance_formula_versions: vec![
                "dos_isotropic_nonmagnetic.fullmag.v1".into();
                count
            ],
            transient_formula_version: "transient_spin_balance.fullmag.v1".into(),
            integrator: CoupledSpinIntegratorIR::CoupledImexArk2,
            integrator_version: "coupled_imex_ark2.v1".into(),
        });
        plan.integrator = None;
        plan.fixed_timestep = Some(1.0e-3);
        plan.gyromagnetic_ratio = 2.211e5;
        plan.material = FdmMaterialIR {
            name: "Py".into(),
            saturation_magnetisation: 8.0e5,
            exchange_stiffness: 13.0e-12,
            damping: 0.02,
            ..Default::default()
        };
        plan.enable_exchange = false;
        plan.enable_demag = false;

        let executed =
            super::super::reference::execute_reference_fdm(&plan, 1.0e-3, &[], None, None)
                .expect("fixed coupled ARS run");
        assert_eq!(executed.result.status, crate::types::RunStatus::Completed);
        let artifact = executed
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "transport/spin_transport_accepted.json")
            .expect("accepted transient artifact");
        let document: serde_json::Value = serde_json::from_slice(&artifact.bytes).unwrap();
        assert_eq!(document["schema"], "fullmag.fdm.spin_transport.accepted.v1");
        assert_eq!(document["integrator_version"], "coupled_imex_ark2.v1");
        assert_eq!(
            document["integrator_implementation_revision"],
            "imex_ars_232_step_doubling.fullmag.v1"
        );
        let module = &document["evaluation"]["modules"][0];
        assert_eq!(module["potential_volts"].as_array().unwrap().len(), count);
        assert_eq!(
            module["current_density_apm2"].as_array().unwrap().len(),
            count
        );
        assert_eq!(
            module["spin_potential_volts"].as_array().unwrap().len(),
            count
        );
        assert_eq!(
            module["spin_current_tensor_apm2"].as_array().unwrap().len(),
            count
        );
        let interior_mu = module["spin_potential_volts"][1][0].as_f64().unwrap();
        assert!(
            interior_mu > 0.0 && interior_mu < 0.1,
            "one short transient step must not publish the steady 1/3 V profile: {interior_mu}"
        );
        assert!(module["current_density_apm2"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|value| value.as_array().unwrap())
            .any(|value| value.as_f64().unwrap().abs() > 0.0));
        assert!(module["spin_current_tensor_apm2"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|value| value.as_array().unwrap())
            .any(|value| value.as_f64().unwrap().abs() > 0.0));

        let replay = super::super::reference::execute_reference_fdm(&plan, 1.0e-3, &[], None, None)
            .expect("deterministic fixed coupled ARS replay");
        let replay_artifact = replay
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "transport/spin_transport_accepted.json")
            .expect("replayed accepted transient artifact");
        assert_eq!(artifact.bytes, replay_artifact.bytes);
        assert!(executed
            .auxiliary_artifacts
            .iter()
            .chain(&replay.auxiliary_artifacts)
            .all(|artifact| !artifact.relative_path.contains("rejected")));
    }

    #[test]
    fn reference_runner_adaptive_coupled_ars_uses_full_vs_two_half_and_counts_rejection() {
        let mut plan = plan();
        let resolved = &mut plan.spin_transport_plans[0];
        let steady_operator = resolved.fdm_cpu_double.take().unwrap();
        let count = steady_operator.spin_active_cells.len();
        resolved.capabilities = vec!["transport.spin.transient_drift_diffusion".into()];
        resolved.fdm_cpu_double_transient = Some(ResolvedFdmTransientSpinTransportIR {
            descriptor_schema: "fullmag.fdm.transient_spin_transport_descriptor.v1".into(),
            steady_operator,
            spin_capacitance_as_per_v_m3: vec![2.0; count],
            capacitance_formula_versions: vec![
                "dos_isotropic_nonmagnetic.fullmag.v1".into();
                count
            ],
            transient_formula_version: "transient_spin_balance.fullmag.v1".into(),
            integrator: CoupledSpinIntegratorIR::CoupledImexArk2,
            integrator_version: "coupled_imex_ark2.v1".into(),
        });
        plan.integrator = None;
        plan.fixed_timestep = None;
        plan.adaptive_timestep = Some(AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
            atol: 1.0e-14,
            rtol: 1.0e-14,
            dt_initial: Some(1.0e-3),
            dt_min: 1.0e-8,
            dt_max: Some(1.0e-3),
            safety: 0.8,
            growth_limit: 2.0,
            shrink_limit: 0.1,
            max_spin_rotation: None,
            norm_tolerance: None,
        });
        plan.gyromagnetic_ratio = 2.211e5;
        plan.material = FdmMaterialIR {
            name: "Py".into(),
            saturation_magnetisation: 8.0e5,
            exchange_stiffness: 13.0e-12,
            damping: 0.02,
            ..Default::default()
        };
        plan.enable_exchange = false;
        plan.enable_demag = false;

        let executed =
            super::super::reference::execute_reference_fdm(&plan, 1.0e-3, &[], None, None)
                .expect("adaptive coupled ARS run");
        let artifact = executed
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "transport/spin_transport_accepted.json")
            .unwrap();
        let document: serde_json::Value = serde_json::from_slice(&artifact.bytes).unwrap();
        assert_eq!(document["timestep_mode"], "adaptive");
        assert!(document["accepted_steps"].as_u64().unwrap() >= 1);
        assert!(
            document["rejected_steps"].as_u64().unwrap() >= 1,
            "strict LTE tolerance must exercise rollback before acceptance"
        );
        assert!((executed.result.steps.last().unwrap().time - 1.0e-3).abs() < 1.0e-12);
    }

    #[test]
    fn reference_runner_commits_three_stage_transport_and_persists_artifact() {
        let mut plan = plan();
        plan.fixed_timestep = Some(1e-15);
        plan.integrator = Some(IntegratorChoice::Heun);
        plan.gyromagnetic_ratio = 2.211e5;
        plan.material = FdmMaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 8e5,
            exchange_stiffness: 13e-12,
            damping: 0.02,
            ..Default::default()
        };
        plan.enable_exchange = false;
        plan.enable_demag = false;

        let executed =
            super::super::reference::execute_reference_fdm(&plan, 1e-15, &[], None, None)
                .expect("coupled reference run");

        assert_eq!(executed.result.status, crate::types::RunStatus::Completed);
        let artifact = executed
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "transport/spin_transport_accepted.json")
            .expect("accepted transport artifact");
        let document: serde_json::Value =
            serde_json::from_slice(&artifact.bytes).expect("transport artifact JSON");
        assert_eq!(document["schema"], "fullmag.fdm.spin_transport.accepted.v1");
        assert_eq!(document["evaluation"]["revision"], 3);
        assert_eq!(document["evaluation"]["refresh_count"], 3);
        assert_eq!(
            document["evaluation"]["modules"][0]["spin_current_tensor_apm2"]
                .as_array()
                .expect("spin-current tensor array")
                .len(),
            4
        );
    }

    #[test]
    fn reference_runner_executes_reciprocal_m2_through_corrected_stage_lte_gate() {
        let mut plan = reciprocal_plan();
        plan.fixed_timestep = Some(1e-15);
        plan.integrator = Some(IntegratorChoice::Heun);
        plan.gyromagnetic_ratio = 2.211e5;
        plan.material = FdmMaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 8e5,
            exchange_stiffness: 13e-12,
            damping: 0.02,
            ..Default::default()
        };
        plan.enable_exchange = false;
        plan.enable_demag = false;

        let executed =
            super::super::reference::execute_reference_fdm(&plan, 1e-15, &[], None, None)
                .expect("reciprocal coupled reference run");
        assert_eq!(executed.result.status, crate::types::RunStatus::Completed);
        let artifact = executed
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "transport/spin_transport_accepted.json")
            .expect("accepted reciprocal transport artifact");
        let document: serde_json::Value =
            serde_json::from_slice(&artifact.bytes).expect("transport artifact JSON");
        assert_eq!(document["evaluation"]["refresh_count"], 3);
        assert_eq!(
            document["evaluation"]["modules"][0]["constitutive_version"],
            "transport_constitutive.reciprocal.fullmag.v1"
        );
        assert_eq!(
            document["evaluation"]["modules"][0]["telemetry"]["transport_outer_error_ratio"],
            0.0
        );
    }

    #[test]
    fn reference_runner_publishes_sml_reservoir_balance_and_power() {
        let mut plan = reciprocal_plan();
        let resolved = &mut plan.spin_transport_plans[0];
        let descriptor = resolved
            .fdm_cpu_double_reciprocal
            .as_mut()
            .expect("reciprocal descriptor");
        descriptor.region_ids = vec![0, 0, 1, 1];
        descriptor.interfaces = vec![fullmag_ir::ResolvedSpinInterfaceFaceIR {
            source_id: "sml".into(),
            face: fullmag_ir::StructuredInternalFaceIR {
                axis: 0,
                negative_cell: 1,
                positive_cell: 2,
            },
            from_cell: 1,
            to_cell: 2,
            law: fullmag_ir::ResolvedSpinInterfaceLawIR::MixingConductance {
                g_up_spm2: 2.0,
                g_down_spm2: 3.0,
                g_r_spm2: 4.0,
                g_i_spm2: 0.0,
                g_sml_spm2: 0.0,
                spin_memory_loss: Some(fullmag_ir::SpinMemoryLossReservoirIR {
                    g_n_spm2: 2.0,
                    g_f_spm2: 3.0,
                    g_lattice_spm2: 4.0,
                    formula_version: "sml_reservoir.fullmag.v2".into(),
                }),
                formula_version: "magnetoelectronic.fullmag.v2".into(),
            },
        }];
        resolved
            .capabilities
            .push("transport.spin.memory_loss".into());
        plan.fixed_timestep = Some(1e-15);
        plan.integrator = Some(IntegratorChoice::Heun);
        plan.gyromagnetic_ratio = 2.211e5;
        plan.material = FdmMaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 8e5,
            exchange_stiffness: 13e-12,
            damping: 0.02,
            ..Default::default()
        };
        plan.enable_exchange = false;
        plan.enable_demag = false;

        let executed =
            super::super::reference::execute_reference_fdm(&plan, 1e-15, &[], None, None)
                .expect("SML reservoir reference run");
        let artifact = executed
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "transport/spin_transport_accepted.json")
            .expect("accepted reciprocal transport artifact");
        let document: serde_json::Value =
            serde_json::from_slice(&artifact.bytes).expect("transport artifact JSON");
        let reservoir =
            &document["evaluation"]["modules"][0]["interface_fluxes"][0]["sml_reservoir"];
        assert!(reservoir.is_object(), "{document}");
        assert!(reservoir["surface_power_w_per_m2"].as_f64().unwrap() >= 0.0);
        assert_eq!(
            reservoir["reservoir_to_lattice_apm2"]
                .as_array()
                .expect("lattice flux vector")
                .len(),
            3
        );
    }

    #[test]
    fn static_charge_cache_reuses_solution_across_rk_stages_and_invalidates_on_envelope_change() {
        let base_plan = plan();
        let mut cached_workflow = FdmSpinTransportWorkflow::from_plan(&base_plan)
            .unwrap()
            .expect("steady spin workflow");
        let m0 = vec![[1.0, 0.0, 0.0]; 4];
        let m1 = vec![[0.6, 0.8, 0.0]; 4];
        let m2 = vec![[0.0, 0.6, 0.8]; 4];

        let _eval0 = cached_workflow.evaluate_stage(&m0, 0.0).unwrap();
        let _eval1 = cached_workflow.evaluate_stage(&m1, 0.0).unwrap();
        let eval2 = cached_workflow.evaluate_stage(&m2, 0.0).unwrap();
        assert_eq!(
            cached_workflow.static_charge_cache_stats(),
            (1, 2),
            "unchanged static charge drive across RK stages must solve charge once and reuse twice"
        );

        let mut uncached_workflow = FdmSpinTransportWorkflow::from_plan(&base_plan)
            .unwrap()
            .expect("fresh workflow");
        let fresh = uncached_workflow.evaluate_stage(&m2, 0.0).unwrap();
        assert_eq!(
            eval2.modules[0].potential_volts,
            fresh.modules[0].potential_volts
        );
        assert_eq!(
            eval2.modules[0].current_density_apm2,
            fresh.modules[0].current_density_apm2
        );
        assert_eq!(
            eval2.modules[0].spin_potential_volts,
            fresh.modules[0].spin_potential_volts
        );
        assert_eq!(
            eval2.modules[0].transport_torque_per_s,
            fresh.modules[0].transport_torque_per_s
        );

        let mut pulsed_plan = plan();
        pulsed_plan.spin_transport_plans[0]
            .fdm_cpu_double
            .as_mut()
            .unwrap()
            .time_envelope = Some(fullmag_ir::TimeEnvelopeIR::Pulse {
            amplitude: 2.0,
            t_on_s: 0.0,
            t_off_s: 5.0e-15,
        });
        let mut pulsed_workflow = FdmSpinTransportWorkflow::from_plan(&pulsed_plan)
            .unwrap()
            .expect("pulsed workflow");
        let on_a = pulsed_workflow.evaluate_stage(&m0, 1.0e-15).unwrap();
        let on_b = pulsed_workflow.evaluate_stage(&m1, 2.0e-15).unwrap();
        let off_a = pulsed_workflow.evaluate_stage(&m1, 1.0e-14).unwrap();
        let off_b = pulsed_workflow.evaluate_stage(&m2, 2.0e-14).unwrap();
        assert_eq!(on_a.modules[0].evaluated_envelope_multiplier, 2.0);
        assert_eq!(on_b.modules[0].evaluated_envelope_multiplier, 2.0);
        assert_eq!(off_a.modules[0].evaluated_envelope_multiplier, 0.0);
        assert_eq!(off_b.modules[0].evaluated_envelope_multiplier, 0.0);
        assert_eq!(
            pulsed_workflow.static_charge_cache_stats(),
            (2, 2),
            "envelope change must invalidate cache while constant stages reuse it"
        );
    }
}
