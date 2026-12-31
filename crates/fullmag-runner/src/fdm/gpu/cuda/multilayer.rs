//! CUDA-assisted runner for public multilayer / multi-body FDM problems.
//!
//! Current scope:
//! - body-local exchange / local field observables on CUDA per layer,
//! - global cross-body demag via the existing multilayer convolution runtime,
//! - fixed-step Heun/RK4/RK23 staged native v2 stepping for explicit CUDA execution,
//! - scalar traces and concatenated field snapshots.

use fullmag_engine::{
    multilayer::{
        FdmLayerRuntime, FdmLayerRuntimeF32, KernelPair, KernelPairF32, MultilayerDemagRuntime,
        MultilayerDemagRuntimeF32,
    },
    multilayer_mtj::{accumulate_multilayer_mtj_fields_and_energies, MtjLayerView},
    CellSize, CubicAnisotropyConfig, EffectiveFieldObservables, EffectiveFieldTerms,
    ExchangeLlgProblem, ExchangeLlgState, GridShape, LlgConfig, MaterialParameters,
    UniaxialAnisotropyConfig, MU0,
};
use fullmag_fdm_demag::{
    compute_exact_self_kernel, compute_shifted_kernel, TransferBoundaryPolicy,
    VolumeWeightedTransfer,
};
use fullmag_ir::{
    ExchangeBoundaryCondition, ExecutionPrecision, FdmGridCertificateIR, FdmLayerPlanIR,
    FdmMaterialIR, FdmMultilayerPlanIR, FdmPlanIR, FdmRegionLegendEntryIR, GridDimensions,
    IntegratorChoice, OutputIR, RelaxationAlgorithmIR, ResolvedFrozenSpinsPlanIR,
};
use sha2::{Digest, Sha256};

use crate::artifact_pipeline::{ArtifactPipelineSender, ArtifactRecorder};
use crate::derived_fields::{compute_torque_field, max_torque_residual_apm_from_field};
use crate::fdm::artifacts::select_state_observable_field;
use crate::fdm::cpu::multilayer_mtj_driver::MTJ_ELECTRICAL_FINAL_ARTIFACT_PATH;
use crate::fdm::gpu::cuda::native::{
    is_cuda_available, reject_cuda_multilayer_containment, DeviceInfo, NativeFdmBackend, NativeLayerScalarSnapshot,
};
use crate::fdm::multilayer::make_multilayer_step_stats as make_step_stats;
use crate::fdm::schedules::record_due_fields;
use crate::fdm::validate_multilayer_grid_budget;
use crate::preview::flatten_vectors;
use crate::relaxation::{
    llg_overdamped_uses_pure_damping, RelaxationEnergyPlateauWindow, RelaxationTorqueConfirmation,
};
use crate::schedules::{
    advance_due_schedules, collect_field_schedules, collect_scalar_schedules, is_due, same_time,
};
use crate::types::{
    AuxiliaryArtifact, ExecutedRun, ExecutionProvenance, FdmMultilayerStageTelemetry,
    FdmMultilayerTransferTelemetry, FieldSnapshot, LivePreviewField, RunError, RunResult,
    RunStatus, StateObservables, StepAction, StepStats, StepUpdate,
};

use std::time::Instant;

#[path = "multilayer_bb.rs"]
mod multilayer_bb;

#[derive(Debug, Clone)]
struct LayerContext {
    magnet_name: String,
    origin: [f64; 3],
    convolution_grid: [usize; 3],
    convolution_cell_size: [f64; 3],
    needs_transfer: bool,
    transfer_boundary_policy: TransferBoundaryPolicy,
    problem: ExchangeLlgProblem,
}

fn effective_rotated_interfacial_dmi(
    plan: &FdmMultilayerPlanIR,
    layer: &FdmLayerPlanIR,
) -> Option<f64> {
    layer.rotated_interfacial_dmi.or(plan.rotated_interfacial_dmi)
}

fn has_rotated_interfacial_dmi(plan: &FdmMultilayerPlanIR) -> bool {
    plan.rotated_interfacial_dmi.is_some()
        || plan
            .layers
            .iter()
            .any(|layer| layer.rotated_interfacial_dmi.is_some())
}

fn output_field_was_sampled_at(
    name: &str,
    time: f64,
    field_schedules: &[crate::schedules::OutputSchedule],
) -> bool {
    field_schedules.iter().any(|schedule| {
        schedule.name == name
            && schedule
                .last_sampled_time
                .is_some_and(|sampled_time| sampled_time == time)
    })
}

fn record_accepted_step_autosave_fields(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    backend: &NativeFdmBackend,
    names: &[String],
    observables: &StateObservables,
    step: u64,
    time: f64,
    solver_dt: f64,
    field_schedules: &[crate::schedules::OutputSchedule],
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    for name in names {
        if output_field_was_sampled_at(name, time, field_schedules) {
            continue;
        }
        if let Some(snapshot) = native_multilayer_spatial_output(
            plan, contexts, backend, observables, name, step, time, solver_dt,
        )? {
            artifacts.record_field_snapshot(snapshot)?;
            continue;
        }
        artifacts.record_field_snapshot(FieldSnapshot {
            name: name.clone(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: step.saturating_add(1),
            values: FieldSnapshot::flatten_vec3(select_state_observable_field(
                observables,
                name,
                false,
            )?),
        })?;
    }
    Ok(())
}

fn layer_moment_weighted_m_and_weight(
    problem: &ExchangeLlgProblem,
    magnetization: &[[f64; 3]],
    active_mask: Option<&[bool]>,
    cell_volume: f64,
) -> ([f64; 3], f64) {
    let m_avg = crate::scalar_metrics::moment_weighted_average_magnetization(
        magnetization,
        active_mask,
        problem.ms_field.as_deref(),
    );
    let m_weight = if let Some(ms_field) = problem.ms_field.as_deref() {
        let mut moment = 0.0;
        for (idx, _) in magnetization.iter().enumerate() {
            if active_mask.map(|mask| mask[idx]).unwrap_or(true) {
                let ms = ms_field.get(idx).copied().unwrap_or(0.0);
                if ms.is_finite() && ms > 0.0 {
                    moment += ms * cell_volume;
                }
            }
        }
        moment
    } else {
        active_mask
            .map(|mask| mask.iter().filter(|active| **active).count())
            .unwrap_or_else(|| magnetization.len()) as f64
            * cell_volume
            * problem.material.saturation_magnetisation
    };
    (m_avg, m_weight)
}

struct LayerGpuContext {
    backend: NativeFdmBackend,
    cell_count: usize,
    transfer_counters: CudaTransferCounters,
}

struct NativeMultilayerDemagOperator {
    backend: NativeFdmBackend,
    layer_cell_counts: Vec<usize>,
    transfer_counters: CudaTransferCounters,
    latest_stage_telemetry: Option<FdmMultilayerStageTelemetry>,
}

/// Exact payload accounting for FDM vectors which cross the host/CUDA boundary.
/// Scalar driver calls are not counted as field transfers.
#[derive(Debug, Clone, Copy, Default)]
struct CudaTransferCounters {
    h2d_transfer_count: u64,
    d2h_transfer_count: u64,
    h2d_bytes: u64,
    d2h_bytes: u64,
}

impl CudaTransferCounters {
    fn record_h2d_vector(&mut self, cell_count: usize, scalar_bytes: usize) {
        self.h2d_transfer_count = self
            .h2d_transfer_count
            .checked_add(1)
            .expect("CUDA H2D transfer count overflow");
        self.h2d_bytes = self
            .h2d_bytes
            .checked_add(vector_payload_bytes(cell_count, scalar_bytes))
            .expect("CUDA H2D transfer bytes overflow");
    }

    fn record_d2h_vector(&mut self, cell_count: usize, scalar_bytes: usize) {
        self.d2h_transfer_count = self
            .d2h_transfer_count
            .checked_add(1)
            .expect("CUDA D2H transfer count overflow");
        self.d2h_bytes = self
            .d2h_bytes
            .checked_add(vector_payload_bytes(cell_count, scalar_bytes))
            .expect("CUDA D2H transfer bytes overflow");
    }

    fn merge(&mut self, other: Self) {
        self.h2d_transfer_count = self
            .h2d_transfer_count
            .checked_add(other.h2d_transfer_count)
            .expect("CUDA H2D transfer count overflow");
        self.d2h_transfer_count = self
            .d2h_transfer_count
            .checked_add(other.d2h_transfer_count)
            .expect("CUDA D2H transfer count overflow");
        self.h2d_bytes = self
            .h2d_bytes
            .checked_add(other.h2d_bytes)
            .expect("CUDA H2D transfer bytes overflow");
        self.d2h_bytes = self
            .d2h_bytes
            .checked_add(other.d2h_bytes)
            .expect("CUDA D2H transfer bytes overflow");
    }

    fn assisted_telemetry(self) -> FdmMultilayerTransferTelemetry {
        FdmMultilayerTransferTelemetry {
            execution_shape: "cuda_assisted_multilayer".to_string(),
            data_residency: "host_authoritative_with_cuda_field_roundtrips".to_string(),
            h2d_transfer_count: self.h2d_transfer_count,
            d2h_transfer_count: self.d2h_transfer_count,
            h2d_bytes: self.h2d_bytes,
            d2h_bytes: self.d2h_bytes,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct DeviceResidentMultilayerTransferCounters {
    layer_count: u64,
    host_snapshot_count: u64,
    scalar_bytes: u64,
    setup: CudaTransferCounters,
    observed_snapshots: CudaTransferCounters,
    bb_control_scalars: CudaTransferCounters,
    warm_steps: CudaTransferCounters,
}

impl DeviceResidentMultilayerTransferCounters {
    fn new(layer_count: usize, scalar_bytes: usize) -> Self {
        Self {
            layer_count: u64::try_from(layer_count).expect("CUDA layer count does not fit u64"),
            scalar_bytes: u64::try_from(scalar_bytes)
                .expect("CUDA scalar byte width does not fit u64"),
            ..Default::default()
        }
    }

    fn record_setup_h2d_vector(&mut self, cell_count: usize) {
        self.setup.record_h2d_vector(
            cell_count,
            usize::try_from(self.scalar_bytes).expect("CUDA scalar byte width does not fit usize"),
        );
    }

    fn record_observed_snapshot_d2h_vector(&mut self, cell_count: usize) {
        self.observed_snapshots.record_d2h_vector(
            cell_count,
            usize::try_from(self.scalar_bytes).expect("CUDA scalar byte width does not fit usize"),
        );
    }

    fn finish_host_snapshot(&mut self) {
        self.host_snapshot_count = self
            .host_snapshot_count
            .checked_add(1)
            .expect("CUDA host snapshot count overflow");
    }

    fn telemetry(self, precision: ExecutionPrecision) -> FdmMultilayerTransferTelemetry {
        let mut totals = self.setup;
        totals.merge(self.observed_snapshots);
        totals.merge(self.warm_steps);
        FdmMultilayerTransferTelemetry {
            execution_shape: "cuda_native_multilayer_convolution".to_string(),
            data_residency: "device_resident_with_observed_host_snapshots".to_string(),
            layer_count: self.layer_count,
            host_snapshot_count: self.host_snapshot_count,
            payload_precision: precision_name(precision).to_string(),
            scalar_bytes: self.scalar_bytes,
            setup_h2d_transfer_count: self.setup.h2d_transfer_count,
            setup_h2d_bytes: self.setup.h2d_bytes,
            observed_snapshot_d2h_transfer_count: self.observed_snapshots.d2h_transfer_count,
            observed_snapshot_d2h_bytes: self.observed_snapshots.d2h_bytes,
            warm_step_h2d_transfer_count: self.warm_steps.h2d_transfer_count,
            warm_step_h2d_bytes: self.warm_steps.h2d_bytes,
            warm_step_d2h_transfer_count: self.warm_steps.d2h_transfer_count,
            warm_step_d2h_bytes: self.warm_steps.d2h_bytes,
            h2d_transfer_count: totals.h2d_transfer_count,
            d2h_transfer_count: totals.d2h_transfer_count,
            h2d_bytes: totals.h2d_bytes,
            d2h_bytes: totals.d2h_bytes,
        }
    }

    fn projected_gradient_bb_telemetry(
        self,
        precision: ExecutionPrecision,
    ) -> FdmMultilayerTransferTelemetry {
        let mut telemetry = self.telemetry(precision);
        let mut totals = self.setup;
        totals.merge(self.observed_snapshots);
        totals.merge(self.bb_control_scalars);
        totals.merge(self.warm_steps);
        telemetry.execution_shape =
            "cuda_native_multilayer_projected_gradient_bb_host_controller".to_string();
        telemetry.data_residency =
            "device_resident_bb_vectors_with_observed_host_snapshots".to_string();
        // Control-scalar D2H contributes to totals, not observed vector
        // snapshots or LLG warm-step counters. BB trials stay on the device.
        telemetry.h2d_transfer_count = totals.h2d_transfer_count;
        telemetry.d2h_transfer_count = totals.d2h_transfer_count;
        telemetry.h2d_bytes = totals.h2d_bytes;
        telemetry.d2h_bytes = totals.d2h_bytes;
        telemetry
    }
}

fn vector_payload_bytes(cell_count: usize, scalar_bytes: usize) -> u64 {
    u64::try_from(
        cell_count
            .checked_mul(3)
            .and_then(|components| components.checked_mul(scalar_bytes))
            .expect("CUDA vector transfer payload overflow"),
    )
    .expect("CUDA vector transfer payload does not fit u64")
}

impl LayerGpuContext {
    fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        self.backend.upload_magnetization(magnetization)?;
        self.transfer_counters
            .record_h2d_vector(self.cell_count, std::mem::size_of::<f64>());
        Ok(())
    }

    fn copy_h_ex(&mut self) -> Result<Vec<[f64; 3]>, RunError> {
        let values = self.backend.copy_h_ex(self.cell_count)?;
        self.transfer_counters
            .record_d2h_vector(self.cell_count, std::mem::size_of::<f64>());
        Ok(values)
    }

    fn upload_magnetization_f32(&mut self, magnetization: &[[f32; 3]]) -> Result<(), RunError> {
        self.backend.upload_magnetization_f32(magnetization)?;
        self.transfer_counters
            .record_h2d_vector(self.cell_count, std::mem::size_of::<f32>());
        Ok(())
    }

    fn copy_h_ex_f32(&mut self) -> Result<Vec<[f32; 3]>, RunError> {
        let values = self.backend.copy_h_ex_f32(self.cell_count)?;
        self.transfer_counters
            .record_d2h_vector(self.cell_count, std::mem::size_of::<f32>());
        Ok(values)
    }
}

#[derive(Debug, Clone)]
struct LayerStateSingle {
    magnetization: Vec<[f32; 3]>,
    time_seconds: f64,
}

/// Host-side Frozen Spins carrier for the CUDA-assisted FP32 multilayer lane.
///
/// The native single-grid backend owns an exact f64 reference.  The assisted
/// lane keeps its own f32 reference so a frozen value is restored to the exact
/// representation used by the FP32 staged tableau, including after every
/// normalization and at the final state boundary.
#[derive(Debug, Clone)]
struct FrozenSpinsStateSingle {
    mask: Vec<bool>,
    reference: Vec<[f32; 3]>,
}

impl FrozenSpinsStateSingle {
    fn restore_reference(&self, layers: &mut [Vec<[f32; 3]>]) -> Result<(), RunError> {
        let total_len = layers.iter().map(Vec::len).sum::<usize>();
        if total_len != self.reference.len() || total_len != self.mask.len() {
            return Err(RunError {
                message: format!(
                    "frozen_spins_multilayer_fp32_state_size_mismatch: flattened layer length {total_len} differs from reference/mask length {}/{}",
                    self.reference.len(),
                    self.mask.len()
                ),
            });
        }
        let mut offset = 0usize;
        for layer in layers {
            for value in layer {
                if self.mask[offset] {
                    *value = self.reference[offset];
                }
                offset += 1;
            }
        }
        Ok(())
    }

    fn zero_rhs(&self, layers: &mut [Vec<[f32; 3]>]) -> Result<(), RunError> {
        let total_len = layers.iter().map(Vec::len).sum::<usize>();
        if total_len != self.mask.len() {
            return Err(RunError {
                message: format!(
                    "frozen_spins_multilayer_fp32_rhs_size_mismatch: flattened layer length {total_len} differs from mask length {}",
                    self.mask.len()
                ),
            });
        }
        let mut offset = 0usize;
        for layer in layers {
            for value in layer {
                if self.mask[offset] {
                    *value = [0.0; 3];
                }
                offset += 1;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct NativeStackedLayer {
    magnet_name: String,
    native_grid: [usize; 3],
    offset: [usize; 3],
    context: LayerContext,
}

struct NativeStackedCudaPlan {
    combined_plan: FdmPlanIR,
    layers: Vec<NativeStackedLayer>,
    global_grid: [u32; 3],
}

/// Owner index of every region in the combined single-grid plan: region
/// `layer + 1` belongs to body `layer`. Distinct owners are decoupled by the
/// exchange operator without materializing a rule for every body pair.
fn body_region_owners(layer_count: usize) -> Vec<u32> {
    std::iter::once(0)
        .chain((0..layer_count).map(|layer| layer as u32))
        .collect()
}

fn plan_has_nonzero_body_local_dmi(plan: &FdmMultilayerPlanIR) -> bool {
    [
        plan.interfacial_dmi,
        plan.rotated_interfacial_dmi,
        plan.bulk_dmi,
    ]
    .into_iter()
    .flatten()
    .any(|coefficient| coefficient != 0.0)
}

fn plan_has_mtj_interfaces(plan: &FdmMultilayerPlanIR) -> bool {
    !plan.interlayer_couplings.is_empty()
        || !plan.exchange_bias_interfaces.is_empty()
        || !plan.interfacial_anisotropies.is_empty()
        || plan.mtj_transport.is_some()
        || plan.mtj_circuit.is_some()
        || plan.tier2_spin_transport.is_some()
}

fn plan_has_spatial_material_fields(plan: &FdmMultilayerPlanIR) -> bool {
    plan.layers
        .iter()
        .any(fullmag_plan::fdm_layer_has_spatial_material_fields)
}

fn plan_has_thermal_noise(plan: &FdmMultilayerPlanIR) -> bool {
    plan.temperature.is_some_and(|t| t > 0.0)
}

fn plan_requires_v2_device_resident_multilayer(plan: &FdmMultilayerPlanIR) -> bool {
    plan_has_mtj_interfaces(plan)
        || plan_has_spatial_material_fields(plan)
        || plan_has_thermal_noise(plan)
}

fn cuda_multilayer_kernel_admission_model(
    plan: &FdmMultilayerPlanIR,
) -> fullmag_fdm_demag::KernelAdmissionModel {
    let projected_gradient_bb = plan
        .relaxation
        .as_ref()
        .is_some_and(|control| control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb);
    if !projected_gradient_bb
        && !plan_requires_v2_device_resident_multilayer(plan)
        && plan.planner_summary.requested_strategy == "auto"
        && plan.integrator != IntegratorChoice::Heun
        && fullmag_plan::fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi(
            &plan.layers,
            plan_has_nonzero_body_local_dmi(plan),
        )
    {
        fullmag_fdm_demag::KernelAdmissionModel::CudaNativeSingleGrid
    } else {
        fullmag_fdm_demag::KernelAdmissionModel::CudaAbiV2PairPayload
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PersistentCudaMultilayerSessionStats {
    pub(crate) create_count: usize,
    pub(crate) reuse_count: usize,
    pub(crate) magnetization_upload_count: usize,
    pub(crate) magnetization_upload_skipped_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CudaMultilayerSessionKey {
    cuda_device_index: Option<u32>,
    structural_digest: [u8; 32],
}

impl CudaMultilayerSessionKey {
    fn from_plan(
        cuda_device_index: Option<u32>,
        plan: &FdmMultilayerPlanIR,
        supervisor_active: bool,
    ) -> Result<Self, RunError> {
        use std::io::Write;
        let mut normalized = plan.clone();
        normalized.external_field = None;
        normalized.relaxation = None;
        normalized.fixed_timestep = None;
        if supervisor_active {
            normalized.temperature = None;
            normalized.thermal_seed_config = None;
            normalized.integrator = IntegratorChoice::Heun;
        }
        for layer in &mut normalized.layers {
            layer.initial_magnetization.clear();
            if layer.material.alpha_field.is_none() {
                layer.material.damping = 0.0;
            }
        }
        let mut digest = Sha256::new();
        {
            let mut writer = std::io::BufWriter::new(&mut digest);
            serde_json::to_writer(&mut writer, &normalized).map_err(|error| RunError {
                message: format!(
                    "Cannot identify persistent CUDA multilayer session configuration: {error}"
                ),
            })?;
            writer.flush().map_err(|error| RunError {
                message: format!(
                    "Cannot finish persistent CUDA multilayer session digest: {error}"
                ),
            })?;
        }
        Ok(Self {
            cuda_device_index,
            structural_digest: digest.finalize().into(),
        })
    }
}

pub(crate) struct PersistentCudaMultilayerSession {
    backend: Option<NativeFdmBackend>,
    key: Option<CudaMultilayerSessionKey>,
    resident_magnetization: Option<Vec<[f64; 3]>>,
    stats: PersistentCudaMultilayerSessionStats,
    supervisor_ring_slot_count: u32,
    supervisor_needs_thermal_prealloc: bool,
    supervisor_ring_allocated: bool,
    supervisor_thermal_prepared: bool,
    current_integrator: IntegratorChoice,
    current_thermal_k: f64,
    current_thermal_seed: u64,
}

impl PersistentCudaMultilayerSession {
    pub(crate) fn new() -> Self {
        Self {
            backend: None,
            key: None,
            resident_magnetization: None,
            stats: PersistentCudaMultilayerSessionStats::default(),
            supervisor_ring_slot_count: 0,
            supervisor_needs_thermal_prealloc: false,
            supervisor_ring_allocated: false,
            supervisor_thermal_prepared: false,
            current_integrator: IntegratorChoice::Heun,
            current_thermal_k: 0.0,
            current_thermal_seed: 0,
        }
    }

    pub(crate) fn configure_supervisor(
        &mut self,
        ring_slot_count: u32,
        needs_thermal_prealloc: bool,
    ) {
        self.supervisor_ring_slot_count = ring_slot_count;
        self.supervisor_needs_thermal_prealloc = needs_thermal_prealloc;
    }

    pub(crate) fn has_active_backend(&self) -> bool {
        self.backend.is_some()
    }

    pub(crate) fn supervisor_save_slot(&mut self, slot: u32) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message:
                "CUDA multilayer supervisor_save_slot called without active persistent backend"
                    .to_string(),
        })?;
        backend.supervisor_save_slot(slot)
    }

    pub(crate) fn supervisor_restore_slot(&mut self, slot: u32) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message:
                "CUDA multilayer supervisor_restore_slot called without active persistent backend"
                    .to_string(),
        })?;
        backend.supervisor_restore_slot(slot)?;
        self.resident_magnetization = None;
        Ok(())
    }

    pub(crate) fn supervisor_perturb(
        &mut self,
        angle_rad: f64,
        mode_flags: u32,
        seed: u64,
    ) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message:
                "CUDA multilayer supervisor_perturb called without active persistent backend"
                    .to_string(),
        })?;
        backend.supervisor_perturb(angle_rad, mode_flags, seed)?;
        self.resident_magnetization = None;
        Ok(())
    }

    pub(crate) fn supervisor_set_thermal(
        &mut self,
        temperature_k: f64,
        seed: u64,
    ) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message:
                "CUDA multilayer supervisor_set_thermal called without active persistent backend"
                    .to_string(),
        })?;
        backend.set_thermal(temperature_k, seed)?;
        self.current_thermal_k = temperature_k;
        self.current_thermal_seed = seed;
        Ok(())
    }

    pub(crate) fn copy_resident_m(
        &self,
        plan: &FdmMultilayerPlanIR,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        let backend = self.backend.as_ref().ok_or_else(|| RunError {
            message: "CUDA multilayer copy_resident_m called without active persistent backend"
                .to_string(),
        })?;
        copy_native_multilayer_m(backend, plan)
    }

    pub(crate) fn clear(&mut self) {
        self.backend = None;
        self.key = None;
        self.resident_magnetization = None;
        self.supervisor_ring_allocated = false;
        self.supervisor_thermal_prepared = false;
        self.current_thermal_k = 0.0;
        self.current_thermal_seed = 0;
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> PersistentCudaMultilayerSessionStats {
        self.stats
    }

    fn is_eligible(
        &self,
        plan: &FdmMultilayerPlanIR,
        outputs: &[OutputIR],
        artifact_writer: &Option<ArtifactPipelineSender>,
    ) -> bool {
        let allow_thermal = self.supervisor_needs_thermal_prealloc;
        plan.mtj_circuit.is_none()
            && plan.tier2_spin_transport.is_none()
            && plan.frozen_spins.is_none()
            && (allow_thermal
                || (plan.temperature.unwrap_or(0.0) <= 0.0 && plan.thermal_seed_config.is_none()))
            && plan.elastodynamics.is_none()
            && outputs.is_empty()
            && artifact_writer.is_none()
    }

    pub(super) fn acquire_backend(
        &mut self,
        plan: &FdmMultilayerPlanIR,
        outputs: &[OutputIR],
        artifact_writer: &Option<ArtifactPipelineSender>,
        use_device_state: bool,
    ) -> Result<(NativeFdmBackend, Option<CudaMultilayerSessionKey>, bool), RunError> {
        let cuda_device_index = crate::solver_runtime::selection::fallback_runtime_gpu_index("fdm");
        crate::solver_runtime::selection::sync_native_fdm_thread_cuda_device(cuda_device_index);
        if !self.is_eligible(plan, outputs, artifact_writer) {
            self.clear();
            return Ok((NativeFdmBackend::create_multilayer_v2(plan)?, None, false));
        }
        let supervisor_active =
            self.supervisor_ring_slot_count > 0 || self.supervisor_needs_thermal_prealloc;
        let key = CudaMultilayerSessionKey::from_plan(cuda_device_index, plan, supervisor_active)?;
        let existing_backend = if self.key.as_ref() == Some(&key) {
            self.backend.take()
        } else {
            self.clear();
            None
        };
        let desired_temp_k = plan.temperature.unwrap_or(0.0);
        let desired_thermal_seed = plan
            .thermal_seed_config
            .as_ref()
            .and_then(|cfg| cfg.seed)
            .unwrap_or(0);
        if let Some(mut backend) = existing_backend {
            let resident = self.resident_magnetization.take();
            self.key = None;
            if self.current_integrator != plan.integrator {
                backend.set_integrator(plan.integrator)?;
                self.current_integrator = plan.integrator;
            }
            backend.reconfigure_multilayer_hysteresis_stage(plan)?;
            if self.supervisor_thermal_prepared
                && (desired_temp_k.to_bits() != self.current_thermal_k.to_bits()
                    || (desired_temp_k > 0.0 && desired_thermal_seed != self.current_thermal_seed))
            {
                backend.set_thermal(desired_temp_k, desired_thermal_seed)?;
                self.current_thermal_k = desired_temp_k;
                self.current_thermal_seed = desired_thermal_seed;
            }
            let matches_resident = use_device_state
                || resident.as_deref().is_some_and(|cached| {
                    let mut offset = 0usize;
                    for layer in &plan.layers {
                        let len = layer.initial_magnetization.len();
                        if cached.get(offset..offset + len)
                            != Some(layer.initial_magnetization.as_slice())
                        {
                            return false;
                        }
                        offset += len;
                    }
                    offset == cached.len()
                });
            let reused_without_upload = if matches_resident {
                self.stats.magnetization_upload_skipped_count += 1;
                true
            } else {
                for (layer_idx, layer) in plan.layers.iter().enumerate() {
                    match plan.precision {
                        ExecutionPrecision::Double => {
                            backend.upload_layer_magnetization(
                                layer_idx as u32,
                                &layer.initial_magnetization,
                            )?;
                        }
                        ExecutionPrecision::Single => {
                            let f32_m: Vec<[f32; 3]> = layer
                                .initial_magnetization
                                .iter()
                                .map(|v| [v[0] as f32, v[1] as f32, v[2] as f32])
                                .collect();
                            backend.upload_layer_magnetization_f32(layer_idx as u32, &f32_m)?;
                        }
                    }
                }
                self.stats.magnetization_upload_count += 1;
                false
            };
            self.stats.reuse_count += 1;
            Ok((backend, Some(key), reused_without_upload))
        } else {
            self.clear();
            let mut backend = NativeFdmBackend::create_multilayer_v2(plan)?;
            if self.supervisor_ring_slot_count > 0 {
                backend.supervisor_alloc_ring(self.supervisor_ring_slot_count)?;
                self.supervisor_ring_allocated = true;
            }
            if self.supervisor_needs_thermal_prealloc {
                backend.supervisor_prepare_thermal()?;
                self.supervisor_thermal_prepared = true;
                if desired_temp_k > 0.0 {
                    backend.set_thermal(desired_temp_k, desired_thermal_seed)?;
                }
            }
            self.current_integrator = plan.integrator;
            self.current_thermal_k = desired_temp_k;
            self.current_thermal_seed = desired_thermal_seed;
            self.stats.create_count += 1;
            self.stats.magnetization_upload_count += 1;
            Ok((backend, Some(key), false))
        }
    }

    pub(super) fn release_backend(
        &mut self,
        key: Option<CudaMultilayerSessionKey>,
        backend: NativeFdmBackend,
        status: RunStatus,
        final_magnetization: Option<&[[f64; 3]]>,
    ) {
        if status == RunStatus::Completed {
            if let Some(key) = key {
                self.backend = Some(backend);
                self.key = Some(key);
                self.resident_magnetization = final_magnetization.map(|m| m.to_vec());
                return;
            }
        }
        self.clear();
    }

    pub(crate) fn execute_cuda_fdm_multilayer(
        &mut self,
        plan: &FdmMultilayerPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        live: Option<(
            &[u32; 3],
            crate::LiveFieldCadence,
            Option<&serde_json::Value>,
            &mut dyn FnMut(StepUpdate) -> StepAction,
        )>,
        artifact_writer: Option<ArtifactPipelineSender>,
    ) -> Result<ExecutedRun, RunError> {
        execute_cuda_fdm_multilayer_with_session(
            plan,
            until_seconds,
            outputs,
            live,
            artifact_writer,
            Some(self),
            false,
            false,
        )
    }

    pub(crate) fn execute_cuda_fdm_multilayer_device_resident(
        &mut self,
        plan: &FdmMultilayerPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        use_device_state: bool,
    ) -> Result<ExecutedRun, RunError> {
        execute_cuda_fdm_multilayer_with_session(
            plan,
            until_seconds,
            outputs,
            None,
            None,
            Some(self),
            true,
            use_device_state,
        )
    }
}

#[allow(dead_code)]
pub(crate) fn execute_cuda_fdm_multilayer(
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
) -> Result<ExecutedRun, RunError> {
    execute_cuda_fdm_multilayer_with_live(plan, until_seconds, outputs, None, None)
}

pub(crate) fn execute_cuda_fdm_multilayer_with_live(
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<(&[u32; 3], crate::LiveFieldCadence, Option<&serde_json::Value>, &mut dyn FnMut(StepUpdate) -> StepAction)>,
    artifact_writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    execute_cuda_fdm_multilayer_with_session(
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        None,
        false,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_cuda_fdm_multilayer_with_session(
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<(&[u32; 3], crate::LiveFieldCadence, Option<&serde_json::Value>, &mut dyn FnMut(StepUpdate) -> StepAction)>,
    artifact_writer: Option<ArtifactPipelineSender>,
    mut persistent_session: Option<&mut PersistentCudaMultilayerSession>,
    skip_m_download: bool,
    use_device_state: bool,
) -> Result<ExecutedRun, RunError> {
    if live.is_some() {
        crate::validate_fdm_multilayer_plan_mechanics_execution_support(plan)?;
    }
    crate::fdm::gpu::cuda::elastodynamics_binding::ensure_cuda_elastodynamics_supported(
        plan.elastodynamics.as_ref(),
    )?;
    if plan
        .relaxation
        .as_ref()
        .is_some_and(|control| control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb)
    {
        return multilayer_bb::execute_cuda_fdm_multilayer_projected_bb(
            plan,
            outputs,
            live,
            artifact_writer,
            persistent_session,
            skip_m_download,
            use_device_state,
        );
    }
    if plan
        .elastodynamics
        .as_ref()
        .is_some_and(|e| e.mode != fullmag_ir::FdmMechanicalModeIR::PrescribedStrain)
    {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_gpu_multilayer_elastodynamics_lane_unsupported\"): native CUDA multilayer elastodynamics is supported only on the FP64 ProjectedGradientBb quasistatic relaxation lane; dynamic multilayer, native_stacked, and cuda_assisted_multilayer lanes are not yet wired for GPU elastodynamics".to_string(),
        });
    }
    crate::fdm::reject_adaptive_multilayer_plan(plan)?;
    reject_cuda_multilayer_containment(plan.enable_demag, &plan.mode, &plan.layers)?;
    let memory_model = cuda_multilayer_kernel_admission_model(plan);
    validate_multilayer_grid_budget(plan, memory_model)?;
    validate_cuda_multilayer_execution_contract(plan)?;
    if !is_cuda_available() {
        return Err(RunError {
            message: "FULLMAG_FDM_EXECUTION=cuda requested for multilayer FDM, but CUDA backend is not available".to_string(),
        });
    }
    if until_seconds <= 0.0 {
        return Err(RunError {
            message: "until_seconds must be positive".to_string(),
        });
    }
    // The D-07 lane is deliberately narrow.  It must not erase the existing
    // CUDA-assisted execution path for plans which are executable there but
    // are not yet device-resident qualified (FP32, RK23/RK4, or push/pull).
    // Production recipes reject the assisted provenance; ordinary execution
    // retains it until the corresponding native lane is qualified.
    if prescribed_mode(plan) { validate_device_resident_cuda_multilayer_lane(plan)?; }
    if validate_device_resident_cuda_multilayer_lane(plan).is_ok() {
        return execute_native_device_resident_cuda_multilayer(
            plan,
            until_seconds,
            outputs,
            live,
            artifact_writer,
            persistent_session,
            skip_m_download,
            use_device_state,
        );
    }
    if let Some(session) = persistent_session.as_deref_mut() {
        session.clear();
    }
    if plan_requires_v2_device_resident_multilayer(plan) {
        return Err(RunError {
            message: format!(
                "mtj_strict_gpu_residency_violation: MTJ multilayer plan is ineligible for device-resident CUDA execution ({})",
                validate_device_resident_cuda_multilayer_lane(plan)
                    .err()
                    .map(|e| e.message)
                    .unwrap_or_else(|| "ineligible device-resident lane".to_string())
            ),
        });
    }

    let native_stacked =
        if memory_model == fullmag_fdm_demag::KernelAdmissionModel::CudaNativeSingleGrid {
            resolve_cuda_multilayer_execution_shape(plan)?
        } else {
            None
        };

    if memory_model == fullmag_fdm_demag::KernelAdmissionModel::CudaNativeSingleGrid
        && native_stacked.is_none()
    {
        return Err(RunError {
            message: "CUDA multilayer preflight selected the native single-grid memory model, but the execution shape did not resolve to native-stacked"
                .to_string(),
        });
    }

    if let Some(native_stacked) = native_stacked {
        return execute_native_stacked_cuda_multilayer(
            plan,
            &native_stacked,
            until_seconds,
            outputs,
            live,
            artifact_writer,
        );
    }

    let native_demag = build_native_multilayer_demag_operator(plan)?;
    let gpu_contexts = build_gpu_contexts(plan)?;
    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
    match plan.precision {
        ExecutionPrecision::Double => {
            let (contexts, states) = build_contexts_and_states(plan, pure_damping_relax)?;
            let demag_runtime = if plan.enable_demag && native_demag.is_none() {
                Some(build_multilayer_demag_runtime(plan)?)
            } else {
                None
            };
            execute_cuda_assisted_multilayer_double(
                plan,
                until_seconds,
                outputs,
                live,
                artifact_writer,
                pure_damping_relax,
                contexts,
                states,
                gpu_contexts,
                demag_runtime,
                native_demag,
            )
        }
        ExecutionPrecision::Single => {
            let (contexts, states) = build_contexts_and_states(plan, pure_damping_relax)?;
            let demag_runtime = if plan.enable_demag && native_demag.is_none() {
                Some(build_multilayer_demag_runtime_f32(plan)?)
            } else {
                None
            };
            let single_states = states
                .into_iter()
                .map(|state| LayerStateSingle {
                    magnetization: to_f32_vectors(state.magnetization()),
                    time_seconds: state.time_seconds,
                })
                .collect::<Vec<_>>();
            execute_cuda_assisted_multilayer_single(
                plan,
                until_seconds,
                outputs,
                live,
                artifact_writer,
                pure_damping_relax,
                contexts,
                single_states,
                gpu_contexts,
                demag_runtime,
                native_demag,
            )
        }
    }
}

fn resolve_cuda_multilayer_execution_shape(
    plan: &FdmMultilayerPlanIR,
) -> Result<Option<NativeStackedCudaPlan>, RunError> {
    let native_stacked = build_native_stacked_cuda_plan(plan)?;
    if native_stacked.is_none() {
        if !matches!(
            plan.integrator,
            IntegratorChoice::Heun | IntegratorChoice::Rk4 | IntegratorChoice::Rk23
        ) {
            return Err(RunError {
                message: format!(
                    "the staged v2 CUDA multilayer FDM runner currently supports only 'heun', 'rk4', and fixed-step 'rk23' integrators; {:?} is executable only for native single-grid-compatible multilayer stacks",
                    plan.integrator
                ),
            });
        }
    }
    Ok(native_stacked)
}

fn validate_device_resident_cuda_multilayer_lane(
    plan: &FdmMultilayerPlanIR,
) -> Result<(), RunError> {
    if plan.temperature.is_some_and(|t| !t.is_finite() || t < 0.0) {
        return Err(RunError {
            message: format!(
                "fdm_cuda_device_resident_multilayer_invalid_temperature: {:?}",
                plan.temperature
            ),
        });
    }
    // The v2 multilayer ABI has no frozen-mask/reference payload.  Keep the
    // D-07 device-resident lane fail-closed and route constrained plans to the
    // staged assisted lane (or the native single-grid plan, which carries the
    // already-qualified Frozen Spins ABI).
    if plan.frozen_spins.is_some() {
        return Err(RunError {
            message: "fdm_cuda_device_resident_multilayer_frozen_spins_unqualified: v2 multilayer ABI does not carry Frozen Spins mask/reference; use the staged or native single-grid lane".to_string(),
        });
    }
    // The local CUDA field operator needs no demag embedding. Both native floating
    // types support fixed Heun/RK4/RK23; preserve the other device admission gates.
    if prescribed_mode(plan) && !plan.enable_demag && !plan_requires_v2_device_resident_multilayer(plan)
        && !plan.layers.is_empty() && plan.fixed_timestep.is_some_and(|dt| dt.is_finite() && dt > 0.0)
        && matches!(plan.integrator, IntegratorChoice::Heun | IntegratorChoice::Rk4 | IntegratorChoice::Rk23) {
        return Ok(());
    }
    if plan_requires_v2_device_resident_multilayer(plan) {
        if (plan.mtj_transport.is_some()
            || plan.mtj_circuit.is_some()
            || plan.tier2_spin_transport.is_some()
            || plan_has_spatial_material_fields(plan)
            || plan_has_thermal_noise(plan))
            && plan.precision != ExecutionPrecision::Double
        {
            return Err(RunError {
                message: "fdm_cuda_device_resident_multilayer_fp32_not_qualified: MTJ coupled transport/circuit, spatial-material, and thermal device-resident lane requires precision='double'".to_string(),
            });
        }
        if !matches!(
            plan.integrator,
            IntegratorChoice::Heun | IntegratorChoice::Rk4 | IntegratorChoice::Rk23
        ) || !plan
            .fixed_timestep
            .is_some_and(|dt| dt.is_finite() && dt > 0.0)
        {
            return Err(RunError {
                message: "fdm_cuda_device_resident_multilayer_integrator_not_qualified: MTJ device-resident lane requires fixed-step Heun, RK4, or RK23".to_string(),
            });
        }
        if plan_has_thermal_noise(plan)
            && (plan.integrator != IntegratorChoice::Heun || plan.relaxation.is_some())
        {
            return Err(RunError {
                message: "fdm_cuda_device_resident_multilayer_thermal_integrator_not_qualified: thermal device-resident multilayer lane requires dynamic fixed-step Heun".to_string(),
            });
        }
        let Some(first_layer) = plan.layers.first() else {
            return Err(RunError {
                message: "fdm_cuda_device_resident_multilayer_empty: at least one layer is required"
                    .to_string(),
            });
        };
        if !plan.enable_demag {
            return Ok(());
        }
        if !matches!(plan.mode.as_str(), "three_d" | "two_d_stack")
            || plan.planner_summary.resolved_mode != plan.mode
        {
            return Err(RunError {
                message: "fdm_cuda_device_resident_multilayer_mode_not_qualified: bounded D-07 lane requires resolved three_d or two_d_stack mode".to_string(),
            });
        }
        if let Some(message) = fullmag_plan::fdm_multilayer_cuda_aligned_embedding_error(plan) {
            return Err(RunError { message });
        }
        let common_cell_size = first_layer.convolution_cell_size;
        let is_two_d_stack = plan.mode == "two_d_stack";
        for layer in &plan.layers {
            let identity_cell_ok = layer.native_cell_size == layer.convolution_cell_size
                || (is_two_d_stack
                    && layer.native_grid[2] == 1
                    && layer.convolution_grid[2] == 1
                    && layer.native_cell_size[0] == layer.convolution_cell_size[0]
                    && layer.native_cell_size[1] == layer.convolution_cell_size[1]);
            let transfer_ok = (layer.transfer_kind == "identity"
                && layer.native_grid == layer.convolution_grid
                && identity_cell_ok)
                || layer.transfer_kind == "push_pull";
            if !transfer_ok
                || layer.convolution_grid != plan.common_cells
                || layer.convolution_cell_size != common_cell_size
            {
                return Err(RunError {
                    message: format!(
                        "fdm_cuda_device_resident_multilayer_identity_common_grid_required: layer '{}' must use identity or volume-weighted push_pull on the common convolution grid",
                        layer.layer_id
                    ),
                });
            }
        }
        return Ok(());
    }
    if !plan.enable_demag {
        return Err(RunError {
            message: "fdm_cuda_device_resident_multilayer_requires_demag: bounded D-07 lane requires enable_demag=true".to_string(),
        });
    }
    if (plan_has_spatial_material_fields(plan) || plan_has_thermal_noise(plan))
        && plan.precision != ExecutionPrecision::Double
    {
        return Err(RunError {
            message: "fdm_cuda_device_resident_multilayer_fp32_not_qualified: spatial-material and thermal D-07 lanes require precision='double'".to_string(),
        });
    }
    if plan.integrator != IntegratorChoice::Heun || plan.fixed_timestep.is_none() {
        return Err(RunError {
            message: "fdm_cuda_device_resident_multilayer_integrator_not_qualified: bounded D-07 lane currently requires fixed-step Heun".to_string(),
        });
    }
    if !matches!(plan.mode.as_str(), "three_d" | "two_d_stack")
        || plan.planner_summary.resolved_mode != plan.mode
    {
        return Err(RunError {
            message: "fdm_cuda_device_resident_multilayer_mode_not_qualified: bounded D-07 lane requires resolved three_d or two_d_stack mode".to_string(),
        });
    }
    let Some(first_layer) = plan.layers.first() else {
        return Err(RunError {
            message: "fdm_cuda_device_resident_multilayer_empty: at least one layer is required"
                .to_string(),
        });
    };
    if let Some(message) = fullmag_plan::fdm_multilayer_cuda_aligned_embedding_error(plan) {
        return Err(RunError { message });
    }
    let common_cell_size = first_layer.convolution_cell_size;
    let is_two_d_stack = plan.mode == "two_d_stack";
    for layer in &plan.layers {
        let identity_cell_ok = layer.native_cell_size == layer.convolution_cell_size
            || (is_two_d_stack
                && layer.native_grid[2] == 1
                && layer.convolution_grid[2] == 1
                && layer.native_cell_size[0] == layer.convolution_cell_size[0]
                && layer.native_cell_size[1] == layer.convolution_cell_size[1]);
        let transfer_ok = (layer.transfer_kind == "identity"
            && layer.native_grid == layer.convolution_grid
            && identity_cell_ok)
            || layer.transfer_kind == "push_pull";
        if !transfer_ok
            || layer.convolution_grid != plan.common_cells
            || layer.convolution_cell_size != common_cell_size
        {
            return Err(RunError {
                message: format!(
                    "fdm_cuda_device_resident_multilayer_identity_common_grid_required: layer '{}' must use identity or volume-weighted push_pull on the common convolution grid",
                    layer.layer_id
                ),
            });
        }
    }
    Ok(())
}

/// Pure lane preflight for accepted-state materialization. This intentionally
/// mirrors the dispatch selector without checking device availability or
/// constructing native solver contexts/backends.
pub(crate) fn validate_accepted_fdm_multilayer_cuda_lane(
    plan: &FdmMultilayerPlanIR,
) -> Result<(), RunError> {
    let projected_gradient_bb = plan
        .relaxation
        .as_ref()
        .is_some_and(|control| control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb);
    if !projected_gradient_bb {
        crate::fdm::reject_adaptive_multilayer_plan(plan)?;
    }
    reject_cuda_multilayer_containment(plan.enable_demag, &plan.mode, &plan.layers)?;

    let memory_model = cuda_multilayer_kernel_admission_model(plan);
    validate_multilayer_grid_budget(plan, memory_model)?;
    validate_cuda_multilayer_execution_contract(plan)?;

    // PG-BB is a native pair-payload lane independent of the LLG integrator.
    // Its planner gate and execution contract above are the complete
    // acceptance check; do not pass it through the fixed-Heun D-07 validator.
    if projected_gradient_bb {
        return Ok(());
    }

    // This is the dispatcher's first choice and needs no device probe.
    if validate_device_resident_cuda_multilayer_lane(plan).is_ok() {
        return Ok(());
    }
    if plan_requires_v2_device_resident_multilayer(plan) {
        return Err(RunError {
            message: format!(
                "mtj_strict_gpu_residency_violation: MTJ multilayer plan is ineligible for device-resident CUDA execution ({})",
                validate_device_resident_cuda_multilayer_lane(plan)
                    .err()
                    .map(|e| e.message)
                    .unwrap_or_else(|| "ineligible device-resident lane".to_string())
            ),
        });
    }

    if memory_model == fullmag_fdm_demag::KernelAdmissionModel::CudaNativeSingleGrid {
        // Match the dispatcher's exact native-stacked resolution. This builds
        // host-side plan/context data only; it does not probe or create a CUDA
        // backend/context.
        return match resolve_cuda_multilayer_execution_shape(plan)? {
            Some(_) => Ok(()),
            None => Err(RunError {
                message: "CUDA multilayer selected the native single-grid memory model but its native-stacked shape is not eligible".into(),
            }),
        };
    }

    if !matches!(
        plan.integrator,
        IntegratorChoice::Heun | IntegratorChoice::Rk4 | IntegratorChoice::Rk23
    ) {
        return Err(RunError {
            message: format!(
                "accepted CUDA-assisted multilayer materialization supports only Heun, RK4, and fixed-step RK23, got {:?}",
                plan.integrator
            ),
        });
    }
    Ok(())
}

/// Validate the subset of the multilayer descriptor contract which the
/// current native CUDA runner can execute without changing the physical
/// operator. The entry point validates the grid budget and certificate first;
/// unqualified assisted operators still fail before device probing, allocation,
/// or FFI.
fn validate_cuda_multilayer_execution_contract(plan: &FdmMultilayerPlanIR) -> Result<(), RunError> {
    reject_cuda_multilayer_containment(plan.enable_demag, &plan.mode, &plan.layers)?;
    let projected_gradient_bb = plan
        .relaxation
        .as_ref()
        .is_some_and(|control| control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb);
    let contract_error = if projected_gradient_bb {
        fullmag_plan::fdm_multilayer_cuda_projected_bb_error(plan)
    } else {
        fullmag_plan::fdm_multilayer_cuda_aligned_embedding_error(plan)
    };
    if let Some(message) = contract_error {
        return Err(RunError { message });
    }
    if let Some(message) =
        fullmag_plan::fdm_multilayer_cuda_material_field_errors(plan.precision, &plan.layers)
            .into_iter()
            .next()
    {
        return Err(RunError { message });
    }
    if plan.enable_demag
        && (!matches!(plan.mode.as_str(), "three_d" | "two_d_stack")
            || plan.planner_summary.resolved_mode != plan.mode)
    {
        return Err(RunError {
            message: format!(
                "unsupported_gpu_multilayer_mode: native CUDA multilayer requires resolved_mode in {{'three_d', 'two_d_stack'}}, got plan.mode='{}' resolved_mode='{}'",
                plan.mode, plan.planner_summary.resolved_mode
            ),
        });
    }

    let Some(certificate) = plan.grid_certificate.as_ref() else {
        return Err(RunError {
            message:
                "native CUDA multilayer requires a validated common-grid fingerprint before allocation"
                    .to_string(),
        });
    };
    let topology_tokens = fullmag_ir::fdm_multilayer_topology_tokens(&plan.mode, &plan.layers);
    certificate
        .validate_against_topology_tokens(None, &topology_tokens)
        .map_err(|message| RunError {
            message: format!(
                "native CUDA multilayer descriptor fingerprint rejected before allocation: {message}"
            ),
        })?;
    if certificate.grid_fingerprint.is_empty() {
        return Err(RunError {
            message: "native CUDA multilayer descriptor fingerprint is empty; refusing allocation"
                .to_string(),
        });
    }

    Ok(())
}

/// Return whether the identity-only stacked/assisted selector can represent
/// every layer without a transfer. Centered embedding has a separate resident
/// lane and must never be collapsed into this identity descriptor.
fn native_cuda_identity_descriptor_eligible(plan: &FdmMultilayerPlanIR) -> Result<bool, RunError> {
    for layer in &plan.layers {
        match layer.transfer_kind.as_str() {
            "identity" => {
                if layer.native_grid != layer.convolution_grid
                    || layer.native_cell_size != layer.convolution_cell_size
                {
                    return Err(RunError {
                        message: format!(
                            "native CUDA multilayer identity descriptor mismatch for layer '{}': native grid/cell must equal convolution scratch grid/cell",
                            layer.layer_id
                        ),
                    });
                }
            }
            "push_pull" => return Ok(false),
            other => {
                return Err(RunError {
                    message: format!(
                        "native CUDA multilayer transfer descriptor '{other}' is unsupported for layer '{}'",
                        layer.layer_id
                    ),
                });
            }
        }
    }
    Ok(true)
}

fn build_contexts_and_states(
    plan: &FdmMultilayerPlanIR,
    pure_damping_relax: bool,
) -> Result<(Vec<LayerContext>, Vec<ExchangeLlgState>), RunError> {
    let mut contexts = Vec::with_capacity(plan.layers.len());
    let mut states = Vec::with_capacity(plan.layers.len());

    let fixed_forms = fullmag_engine::fdm::cpu::elastodynamics::prescribed::multilayer_forms(plan)
        .map_err(|e| RunError { message: format!("FDM multilayer prescribed magnetoelasticity: {e}") })?;
    let mut fixed_forms = fixed_forms.map(Vec::into_iter);
    for layer in &plan.layers {
        let grid = GridShape::new(
            layer.native_grid[0] as usize,
            layer.native_grid[1] as usize,
            layer.native_grid[2] as usize,
        )
        .map_err(|error| RunError {
            message: format!("grid for magnet '{}': {}", layer.magnet_name, error),
        })?;
        let cell_size = CellSize::new(
            layer.native_cell_size[0],
            layer.native_cell_size[1],
            layer.native_cell_size[2],
        )
        .map_err(|error| RunError {
            message: format!("cell size for magnet '{}': {}", layer.magnet_name, error),
        })?;
        let material = MaterialParameters::new(
            layer.material.saturation_magnetisation,
            layer.material.exchange_stiffness,
            layer.material.damping,
        )
        .map_err(|error| RunError {
            message: format!("material for magnet '{}': {}", layer.magnet_name, error),
        })?;
        let dynamics = LlgConfig::new(
            plan.gyromagnetic_ratio,
            fullmag_engine::TimeIntegrator::Heun,
        )
        .map_err(|error| RunError {
            message: format!("LLG for magnet '{}': {}", layer.magnet_name, error),
        })?
        .with_precession_enabled(!pure_damping_relax);
        let problem = ExchangeLlgProblem::with_terms_and_mask(
            grid,
            cell_size,
            material,
            dynamics,
            EffectiveFieldTerms {
                exchange: plan.enable_exchange,
                demag: false,
                external_field: plan.external_field,
                per_node_field: None,
                magnetoelastic: fixed_forms.as_mut().and_then(Iterator::next).map(|forms|
                    fullmag_engine::MagnetoelasticTermConfig {
                        params: fullmag_engine::magnetoelastic::MagnetoelasticParams {
                            b1: 0.0, b2: 0.0, ms: layer.material.saturation_magnetisation,
                        },
                        strain: fullmag_engine::magnetoelastic::PrescribedStrainField::Quadratic(forms),
                    }),
                uniaxial_anisotropy: (layer.material.uniaxial_anisotropy_ku1.is_some()
                    || layer.material.uniaxial_anisotropy_ku2.is_some()
                    || layer.material.ku1_field.is_some()
                    || layer.material.ku2_field.is_some())
                .then(|| {
                    UniaxialAnisotropyConfig {
                        ku1: layer.material.uniaxial_anisotropy_ku1.unwrap_or(0.0),
                        ku2: layer.material.uniaxial_anisotropy_ku2.unwrap_or(0.0),
                        axis: layer.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                    }
                }),
                cubic_anisotropy: layer
                    .material
                    .cubic_anisotropy_kc1
                    .or(layer.material.cubic_anisotropy_kc2)
                    .or(layer.material.cubic_anisotropy_kc3)
                    .map(|_| CubicAnisotropyConfig {
                        kc1: layer.material.cubic_anisotropy_kc1.unwrap_or(0.0),
                        kc2: layer.material.cubic_anisotropy_kc2.unwrap_or(0.0),
                        kc3: layer.material.cubic_anisotropy_kc3.unwrap_or(0.0),
                        axis1: layer
                            .material
                            .cubic_anisotropy_axis1
                            .unwrap_or([1.0, 0.0, 0.0]),
                        axis2: layer
                            .material
                            .cubic_anisotropy_axis2
                            .unwrap_or([0.0, 1.0, 0.0]),
                    }),
                interfacial_dmi: plan.interfacial_dmi,
                rotated_interfacial_dmi: layer
                    .rotated_interfacial_dmi
                    .or(plan.rotated_interfacial_dmi),
                bulk_dmi: plan.bulk_dmi,
                zhang_li_stt: None,
                slonczewski_stt: None,
                sot: None,
                oersted_cylinder: None,
            },
            layer.native_active_mask.clone(),
        )
        .map_err(|error| RunError {
            message: format!(
                "problem construction for magnet '{}': {}",
                layer.magnet_name, error
            ),
        })?;
        let exchange_operator = crate::fdm::exchange_operator::build_layer_exchange_operator(
            layer,
            plan.common_cells,
            plan.periodicity.as_ref(),
            plan.enable_exchange,
        )?;
        let problem = problem
            .with_spatial_fields(
                layer.material.ms_field.clone(),
                layer.material.a_field.clone(),
                layer.material.alpha_field.clone(),
            )
            .and_then(|problem| {
                problem.with_anisotropy_fields(
                    layer.material.ku1_field.clone(),
                    layer.material.ku2_field.clone(),
                    layer.material.anisotropy_axis_field.clone(),
                )
            })
            .and_then(|problem| {
                problem.with_dmi_fields(
                    plan.dmi_interface_normal,
                    layer.material.dmi_vector_field.clone(),
                )
            })
            .and_then(|problem| problem.with_exchange_operator(exchange_operator))
            .map_err(|error| RunError {
                message: format!(
                    "spatial material fields for layer '{}' magnet '{}': {}",
                    layer.layer_id, layer.magnet_name, error
                ),
            })?;
        let mut problem = problem;
        if let Some(periodicity) = plan.periodicity.as_ref() {
            // The native grid wraps only when it spans the whole lattice
            // period. Match the device stencil for host-side DMI energies.
            let boundary = |axis| {
                if periodicity.is_periodic(axis) && layer.native_grid[axis] == plan.common_cells[axis] {
                    fullmag_engine::AxisBoundary::Periodic
                } else {
                    fullmag_engine::AxisBoundary::Open
                }
            };
            problem.boundary_policy = fullmag_engine::FdmBoundaryPolicy {
                x: boundary(0),
                y: boundary(1),
                z: boundary(2),
            };
        }
        let state = problem
            .new_state(layer.initial_magnetization.clone())
            .map_err(|error| RunError {
                message: format!(
                    "state construction for magnet '{}': {}",
                    layer.magnet_name, error
                ),
            })?;
        states.push(state);
        contexts.push(LayerContext {
            magnet_name: layer.magnet_name.clone(),
            origin: layer.native_origin,
            convolution_grid: [
                layer.convolution_grid[0] as usize,
                layer.convolution_grid[1] as usize,
                layer.convolution_grid[2] as usize,
            ],
            convolution_cell_size: layer.convolution_cell_size,
            needs_transfer: layer.transfer_kind != "identity",
            transfer_boundary_policy: TransferBoundaryPolicy::from_periodic_axes(
                plan.periodicity
                    .as_ref()
                    .map(|periodicity| {
                        periodicity
                            .axes
                            .map(|axis| matches!(axis, fullmag_ir::AxisBoundary::Periodic))
                    })
                    .unwrap_or([false; 3]),
            ),
            problem,
        });
    }

    Ok((contexts, states))
}

fn build_gpu_contexts(plan: &FdmMultilayerPlanIR) -> Result<Vec<LayerGpuContext>, RunError> {
    plan.layers
        .iter()
        .map(|layer| {
            let single_plan = single_layer_cuda_plan(plan, layer);
            let cell_count = layer.initial_magnetization.len();
            Ok(LayerGpuContext {
                backend: NativeFdmBackend::create_for_multilayer_grid(&single_plan)?,
                cell_count,
                transfer_counters: CudaTransferCounters::default(),
            })
        })
        .collect()
}

fn build_native_multilayer_demag_operator(
    plan: &FdmMultilayerPlanIR,
) -> Result<Option<NativeMultilayerDemagOperator>, RunError> {
    if !plan.enable_demag {
        return Ok(None);
    }
    if plan.mode != "three_d" || plan.planner_summary.resolved_mode != "three_d" {
        return Ok(None);
    }
    if !native_cuda_identity_descriptor_eligible(plan)? {
        return Ok(None);
    }

    let layer_cell_counts = plan
        .layers
        .iter()
        .map(|layer| {
            (layer.native_grid[0] as usize)
                * (layer.native_grid[1] as usize)
                * (layer.native_grid[2] as usize)
        })
        .collect::<Vec<_>>();
    Ok(Some(NativeMultilayerDemagOperator {
        backend: NativeFdmBackend::create_multilayer_v2(plan)?,
        layer_cell_counts,
        transfer_counters: CudaTransferCounters::default(),
        latest_stage_telemetry: None,
    }))
}

impl NativeMultilayerDemagOperator {
    fn compute_demag_fields(
        &mut self,
        states: &[ExchangeLlgState],
    ) -> Result<Vec<Vec<[f64; 3]>>, RunError> {
        for (layer_index, state) in states.iter().enumerate() {
            self.backend
                .upload_layer_magnetization(layer_index as u32, state.magnetization())?;
            self.transfer_counters.record_h2d_vector(
                self.layer_cell_counts[layer_index],
                std::mem::size_of::<f64>(),
            );
        }
        self.backend.refresh_multilayer_demag()?;
        self.latest_stage_telemetry = Some(
            self.backend
                .snapshot_multilayer_demag_stage_telemetry(self.layer_cell_counts.len() as u64)?,
        );
        self.layer_cell_counts
            .iter()
            .enumerate()
            .map(|(layer_index, cell_count)| {
                let values = self
                    .backend
                    .copy_layer_h_demag(layer_index as u32, *cell_count)?;
                self.transfer_counters
                    .record_d2h_vector(*cell_count, std::mem::size_of::<f64>());
                Ok(values)
            })
            .collect()
    }

    fn compute_demag_fields_f32(
        &mut self,
        states: &[LayerStateSingle],
    ) -> Result<Vec<Vec<[f32; 3]>>, RunError> {
        for (layer_index, state) in states.iter().enumerate() {
            self.backend
                .upload_layer_magnetization_f32(layer_index as u32, &state.magnetization)?;
            self.transfer_counters.record_h2d_vector(
                self.layer_cell_counts[layer_index],
                std::mem::size_of::<f32>(),
            );
        }
        self.backend.refresh_multilayer_demag()?;
        self.latest_stage_telemetry = Some(
            self.backend
                .snapshot_multilayer_demag_stage_telemetry(self.layer_cell_counts.len() as u64)?,
        );
        self.layer_cell_counts
            .iter()
            .enumerate()
            .map(|(layer_index, cell_count)| {
                let values = self
                    .backend
                    .copy_layer_h_demag_f32(layer_index as u32, *cell_count)?;
                self.transfer_counters
                    .record_d2h_vector(*cell_count, std::mem::size_of::<f32>());
                Ok(values)
            })
            .collect()
    }
}

fn execute_cuda_assisted_multilayer_double(
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    mut live: Option<(&[u32; 3], crate::LiveFieldCadence, Option<&serde_json::Value>, &mut dyn FnMut(StepUpdate) -> StepAction)>,
    artifact_writer: Option<ArtifactPipelineSender>,
    pure_damping_relax: bool,
    contexts: Vec<LayerContext>,
    mut states: Vec<ExchangeLlgState>,
    mut gpu_contexts: Vec<LayerGpuContext>,
    demag_runtime: Option<MultilayerDemagRuntime>,
    mut native_demag: Option<NativeMultilayerDemagOperator>,
) -> Result<ExecutedRun, RunError> {
    if plan_has_thermal_noise(plan) {
        return Err(RunError {
            message: "fdm_cuda_multilayer_thermal_lane_unqualified: thermal multilayer noise is supported only on the FP64 device-resident v2 Heun lane".to_string(),
        });
    }
    let device_info = gpu_contexts
        .first()
        .and_then(|gpu| gpu.backend.device_info().ok());

    let initial_magnetization = flatten_layers(
        &states
            .iter()
            .map(|state| state.magnetization().to_vec())
            .collect::<Vec<_>>(),
    );
    let active_mask = multilayer_active_mask(plan);
    let frozen_spins = plan
        .frozen_spins
        .as_ref()
        .map(|frozen_plan| {
            fullmag_engine::FrozenSpinsState::capture_at_activation(
                frozen_plan,
                active_mask.as_deref(),
                &initial_magnetization,
            )
            .map_err(|error| RunError {
                message: format!("CUDA-assisted multilayer Frozen Spins activation: {error}"),
            })
        })
        .transpose()?;
    let dt = plan.fixed_timestep.ok_or_else(|| RunError {
        message: "multilayer FDM requires an explicit fixed_timestep".to_string(),
    })?;
    let mut steps: Vec<StepStats> = Vec::new();
    let mut step_count = 0u64;
    let native_demag_enabled = native_demag.is_some();
    let provenance = assisted_multilayer_provenance(
        plan,
        device_info.clone(),
        native_demag_enabled,
        CudaTransferCounters::default(),
        None,
    )?;
    let mut artifacts = if let Some(writer) = artifact_writer {
        ArtifactRecorder::streaming(provenance.clone(), writer)
    } else {
        ArtifactRecorder::in_memory(provenance.clone())
    };

    let mut scalar_schedules = collect_scalar_schedules(outputs)?;
    let mut field_schedules = collect_field_schedules(outputs)?;
    let default_scalar_trace = scalar_schedules.is_empty();

    let initial_observables = observe_multilayer_cuda(
        &contexts,
        &mut gpu_contexts,
        &states,
        demag_runtime.as_ref(),
        native_demag.as_mut(),
    )?;
    if default_scalar_trace {
        let stats = make_step_stats(0, 0.0, 0.0, 0, &initial_observables);
        artifacts.record_scalar(&stats)?;
        steps.push(stats);
    }
    record_due_fields(
        &initial_observables,
        0,
        0.0,
        0.0,
        &mut field_schedules,
        &mut artifacts,
    )?;

    let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();
    let mut cancelled = false;
    let mut paused = false;
    while current_time(&states) < until_seconds {
        let dt_step = dt.min(until_seconds - current_time(&states));
        let wall_start = Instant::now();
        step_multilayer_cuda(
            &contexts,
            &mut gpu_contexts,
            &mut states,
            demag_runtime.as_ref(),
            native_demag.as_mut(),
            dt_step,
            plan.integrator,
            frozen_spins.as_ref(),
        )?;
        let wall_time_ns = wall_start.elapsed().as_nanos() as u64;
        step_count += 1;

        let observables = observe_multilayer_cuda(
            &contexts,
            &mut gpu_contexts,
            &states,
            demag_runtime.as_ref(),
            native_demag.as_mut(),
        )?;
        let latest_stats = make_step_stats(
            step_count,
            current_time(&states),
            dt_step,
            wall_time_ns,
            &observables,
        );

        if default_scalar_trace
            || scalar_schedules
                .iter()
                .any(|schedule| is_due(latest_stats.time, schedule.next_time))
        {
            artifacts.record_scalar(&latest_stats)?;
            steps.push(latest_stats.clone());
            advance_due_schedules(&mut scalar_schedules, latest_stats.time);
        }

        record_due_fields(
            &observables,
            latest_stats.step,
            latest_stats.time,
            latest_stats.dt,
            &mut field_schedules,
            &mut artifacts,
        )?;

        if let Some((grid, field_cadence, layout, on_step)) = live.as_mut() {
            let fields_due = field_cadence.multilayer_field_due_at(latest_stats.step, latest_stats.is_physical_observation().then_some(latest_stats.time));
            let update = make_multilayer_live_step_update(
                plan,
                &contexts,
                Some(&observables),
                &latest_stats,
                [grid[0], grid[1], grid[2]],
                *layout,
                field_cadence.every_n(),
                &crate::quantities::field_materialization_quantity_ids(),
                fields_due,
                false,
                None,
                None,
            );
            let action = on_step(update);
            match action {
                StepAction::Continue => {}
                StepAction::Stop => {
                    cancelled = true;
                }
                StepAction::Pause => {
                    paused = true;
                }
            }
        }

        if cancelled || paused {
            break;
        }

        let energy_plateau_range = energy_plateau.record(latest_stats.e_total);
        let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
            latest_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                || torque_confirmation.observe_stats(
                    control,
                    &latest_stats,
                    energy_plateau_range,
                    plan.gyromagnetic_ratio,
                    average_damping(&contexts),
                    pure_damping_relax,
                )
        });
        if stop_for_relaxation {
            break;
        }
    }

    let final_observables = observe_multilayer_cuda(
        &contexts,
        &mut gpu_contexts,
        &states,
        demag_runtime.as_ref(),
        native_demag.as_mut(),
    )?;
    let final_stats = make_step_stats(
        step_count,
        current_time(&states),
        dt.min(until_seconds.max(dt)),
        0,
        &final_observables,
    );
    if !steps
        .iter()
        .any(|step| step.step == final_stats.step && (step.time - final_stats.time).abs() <= 1e-18)
    {
        artifacts.record_scalar(&final_stats)?;
        steps.push(final_stats.clone());
    }
    for schedule in &mut field_schedules {
        if schedule
            .last_sampled_time
            .map(|time| same_time(time, final_stats.time))
            .unwrap_or(false)
        {
            continue;
        }
        let values = select_state_observable_field(&final_observables, &schedule.name, false)?;
        artifacts.record_field_snapshot(FieldSnapshot {
            name: schedule.name.clone(),
            step: final_stats.step,
            time: final_stats.time,
            solver_dt: final_stats.dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: (final_stats.step as u64).saturating_add(1),
            values: FieldSnapshot::flatten_vec3(values),
        })?;
    }

    if let Some((grid, field_cadence, layout, on_step)) = live.as_mut() {
        emit_multilayer_terminal_step_updates(
            plan,
            &contexts,
            Some(&final_observables),
            &final_stats,
            [grid[0], grid[1], grid[2]],
            *layout,
            field_cadence.every_n(),
            None,
            None,
            &mut **on_step,
        );
    }

    let transfer_counters = assisted_transfer_counters(&gpu_contexts, native_demag.as_ref());
    let stage_telemetry = native_demag
        .as_ref()
        .and_then(|operator| operator.latest_stage_telemetry.clone());
    artifacts.replace_provenance_synchronously(assisted_multilayer_provenance(
        plan,
        device_info,
        native_demag_enabled,
        transfer_counters,
        stage_telemetry,
    )?)?;
    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    let status = if paused {
        RunStatus::Paused
    } else if cancelled {
        RunStatus::Cancelled
    } else {
        RunStatus::Completed
    };
    let completion = crate::relaxation::resolve_stage_completion(
        status,
        plan.relaxation.as_ref(),
        crate::relaxation::RelaxationCompletionMetrics {
            max_torque_apm: Some(final_stats.max_torque_Apm),
            torque_confirmed: torque_confirmation.confirmed(),
            accepted_energy_plateau_range_j: energy_plateau.range(),
            steps: final_stats.step,
            relaxation_time_s: Some(final_stats.time),
            numerical_stagnation: false,
        },
    );

    Ok(ExecutedRun {
        result: RunResult {
            status,
            steps,
            final_magnetization: flatten_layers(
                &states
                    .iter()
                    .map(|state| state.magnetization().to_vec())
                    .collect::<Vec<_>>(),
            ),
            completion: Some(completion),
        },
        initial_magnetization,
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts: Vec::new(),
        provenance,
    })
}

fn execute_cuda_assisted_multilayer_single(
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    mut live: Option<(&[u32; 3], crate::LiveFieldCadence, Option<&serde_json::Value>, &mut dyn FnMut(StepUpdate) -> StepAction)>,
    artifact_writer: Option<ArtifactPipelineSender>,
    pure_damping_relax: bool,
    contexts: Vec<LayerContext>,
    mut states: Vec<LayerStateSingle>,
    mut gpu_contexts: Vec<LayerGpuContext>,
    demag_runtime: Option<MultilayerDemagRuntimeF32>,
    mut native_demag: Option<NativeMultilayerDemagOperator>,
) -> Result<ExecutedRun, RunError> {
    if plan_has_thermal_noise(plan) {
        return Err(RunError {
            message: "fdm_cuda_multilayer_thermal_lane_unqualified: thermal multilayer noise is supported only on the FP64 device-resident v2 Heun lane".to_string(),
        });
    }
    let device_info = gpu_contexts
        .first()
        .and_then(|gpu| gpu.backend.device_info().ok());

    let initial_magnetization = flatten_layers_single(&states);
    let active_mask = multilayer_active_mask(plan);
    let frozen_spins = capture_frozen_spins_single(plan, active_mask.as_deref(), &states)?;
    let dt = plan.fixed_timestep.ok_or_else(|| RunError {
        message: "multilayer FDM requires an explicit fixed_timestep".to_string(),
    })?;
    let mut steps: Vec<StepStats> = Vec::new();
    let mut step_count = 0u64;
    let native_demag_enabled = native_demag.is_some();
    let provenance = assisted_multilayer_provenance(
        plan,
        device_info.clone(),
        native_demag_enabled,
        CudaTransferCounters::default(),
        None,
    )?;
    let mut artifacts = if let Some(writer) = artifact_writer {
        ArtifactRecorder::streaming(provenance.clone(), writer)
    } else {
        ArtifactRecorder::in_memory(provenance.clone())
    };

    let mut scalar_schedules = collect_scalar_schedules(outputs)?;
    let mut field_schedules = collect_field_schedules(outputs)?;
    let default_scalar_trace = scalar_schedules.is_empty();

    let initial_observables = observe_multilayer_cuda_single(
        &contexts,
        &mut gpu_contexts,
        &states,
        demag_runtime.as_ref(),
        native_demag.as_mut(),
    )?;
    if default_scalar_trace {
        let stats = make_step_stats(0, 0.0, 0.0, 0, &initial_observables);
        artifacts.record_scalar(&stats)?;
        steps.push(stats);
    }
    record_due_fields(
        &initial_observables,
        0,
        0.0,
        0.0,
        &mut field_schedules,
        &mut artifacts,
    )?;

    let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();
    let mut cancelled = false;
    let mut paused = false;
    while current_time_single(&states) < until_seconds {
        let dt_step = dt.min(until_seconds - current_time_single(&states));
        let wall_start = Instant::now();
        step_multilayer_cuda_single(
            &contexts,
            &mut gpu_contexts,
            &mut states,
            demag_runtime.as_ref(),
            native_demag.as_mut(),
            dt_step,
            plan.integrator,
            frozen_spins.as_ref(),
        )?;
        let wall_time_ns = wall_start.elapsed().as_nanos() as u64;
        step_count += 1;

        let observables = observe_multilayer_cuda_single(
            &contexts,
            &mut gpu_contexts,
            &states,
            demag_runtime.as_ref(),
            native_demag.as_mut(),
        )?;
        let latest_stats = make_step_stats(
            step_count,
            current_time_single(&states),
            dt_step,
            wall_time_ns,
            &observables,
        );

        if default_scalar_trace
            || scalar_schedules
                .iter()
                .any(|schedule| is_due(latest_stats.time, schedule.next_time))
        {
            artifacts.record_scalar(&latest_stats)?;
            steps.push(latest_stats.clone());
            advance_due_schedules(&mut scalar_schedules, latest_stats.time);
        }

        record_due_fields(
            &observables,
            latest_stats.step,
            latest_stats.time,
            latest_stats.dt,
            &mut field_schedules,
            &mut artifacts,
        )?;

        if let Some((grid, field_cadence, layout, on_step)) = live.as_mut() {
            let fields_due = field_cadence.multilayer_field_due_at(latest_stats.step, latest_stats.is_physical_observation().then_some(latest_stats.time));
            let update = make_multilayer_live_step_update(
                plan,
                &contexts,
                Some(&observables),
                &latest_stats,
                [grid[0], grid[1], grid[2]],
                *layout,
                field_cadence.every_n(),
                &crate::quantities::field_materialization_quantity_ids(),
                fields_due,
                false,
                None,
                None,
            );
            let action = on_step(update);
            match action {
                StepAction::Continue => {}
                StepAction::Stop => {
                    cancelled = true;
                }
                StepAction::Pause => {
                    paused = true;
                }
            }
        }

        if cancelled || paused {
            break;
        }

        let energy_plateau_range = energy_plateau.record(latest_stats.e_total);
        let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
            latest_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                || torque_confirmation.observe_stats(
                    control,
                    &latest_stats,
                    energy_plateau_range,
                    plan.gyromagnetic_ratio,
                    average_damping(&contexts),
                    pure_damping_relax,
                )
        });
        if stop_for_relaxation {
            break;
        }
    }

    let final_observables = observe_multilayer_cuda_single(
        &contexts,
        &mut gpu_contexts,
        &states,
        demag_runtime.as_ref(),
        native_demag.as_mut(),
    )?;
    let final_stats = make_step_stats(
        step_count,
        current_time_single(&states),
        dt.min(until_seconds.max(dt)),
        0,
        &final_observables,
    );
    if let Some((grid, field_cadence, layout, on_step)) = live.as_mut() {
        emit_multilayer_terminal_step_updates(
            plan,
            &contexts,
            Some(&final_observables),
            &final_stats,
            [grid[0], grid[1], grid[2]],
            *layout,
            field_cadence.every_n(),
            None,
            None,
            &mut **on_step,
        );
    }
    if !steps
        .iter()
        .any(|step| step.step == final_stats.step && (step.time - final_stats.time).abs() <= 1e-18)
    {
        artifacts.record_scalar(&final_stats)?;
        steps.push(final_stats.clone());
    }
    for schedule in &mut field_schedules {
        if schedule
            .last_sampled_time
            .map(|time| same_time(time, final_stats.time))
            .unwrap_or(false)
        {
            continue;
        }
        let values = select_state_observable_field(&final_observables, &schedule.name, false)?;
        artifacts.record_field_snapshot(FieldSnapshot {
            name: schedule.name.clone(),
            step: final_stats.step,
            time: final_stats.time,
            solver_dt: final_stats.dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: (final_stats.step as u64).saturating_add(1),
            values: FieldSnapshot::flatten_vec3(values),
        })?;
    }

    let transfer_counters = assisted_transfer_counters(&gpu_contexts, native_demag.as_ref());
    let stage_telemetry = native_demag
        .as_ref()
        .and_then(|operator| operator.latest_stage_telemetry.clone());
    artifacts.replace_provenance_synchronously(assisted_multilayer_provenance(
        plan,
        device_info,
        native_demag_enabled,
        transfer_counters,
        stage_telemetry,
    )?)?;
    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    let status = if paused {
        RunStatus::Paused
    } else if cancelled {
        RunStatus::Cancelled
    } else {
        RunStatus::Completed
    };
    let completion = crate::relaxation::resolve_stage_completion(
        status,
        plan.relaxation.as_ref(),
        crate::relaxation::RelaxationCompletionMetrics {
            max_torque_apm: Some(final_stats.max_torque_Apm),
            torque_confirmed: torque_confirmation.confirmed(),
            accepted_energy_plateau_range_j: energy_plateau.range(),
            steps: final_stats.step,
            relaxation_time_s: Some(final_stats.time),
            numerical_stagnation: false,
        },
    );

    Ok(ExecutedRun {
        result: RunResult {
            status,
            steps,
            final_magnetization: flatten_layers_single(&states),
            completion: Some(completion),
        },
        initial_magnetization,
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts: Vec::new(),
        provenance,
    })
}

fn prescribed_mode(plan: &FdmMultilayerPlanIR) -> bool {
    plan.elastodynamics.as_ref().is_some_and(|p| p.mode == fullmag_ir::FdmMechanicalModeIR::PrescribedStrain)
}

fn native_multilayer_spatial_output(plan: &FdmMultilayerPlanIR, contexts: &[LayerContext], backend: &NativeFdmBackend,
    observables: &StateObservables, name: &str, step: u64, time: f64, dt: f64) -> Result<Option<FieldSnapshot>, RunError> {
    if prescribed_mode(plan) && matches!(name, "H_mel" | "eden_mel") {
        return super::elastodynamics_binding::copy_cuda_mechanical_field_snapshot(backend,
            plan.elastodynamics.as_ref().expect("prescribed plan"), observables.magnetization.len(), name, step, time, dt).map(Some);
    }
    if !matches!(name, "eden_ex" | "eden_total") {
        return Ok(None);
    }
    let values = accepted_multilayer_scalar_field(plan, contexts, observables, name)?;
    Ok(Some(FieldSnapshot::spatial_scalar(name, step, time, dt, values)))
}

fn record_native_multilayer_due_fields(plan: &FdmMultilayerPlanIR, contexts: &[LayerContext], backend: &NativeFdmBackend,
    observables: &StateObservables, step: u64, time: f64, dt: f64, schedules: &mut [crate::schedules::OutputSchedule],
    artifacts: &mut ArtifactRecorder) -> Result<(), RunError> {
    if !prescribed_mode(plan) && !schedules.iter().any(|s| matches!(s.name.as_str(), "eden_ex" | "eden_total")) {
        return record_due_fields(observables, step, time, dt, schedules, artifacts);
    }
    for schedule in schedules {
        if !is_due(time, schedule.next_time) { continue; }
        if let Some(snap) = native_multilayer_spatial_output(plan, contexts, backend, observables, &schedule.name, step, time, dt)? {
            artifacts.record_field_snapshot(snap)?;
            advance_due_schedules(std::slice::from_mut(schedule), time);
        } else {
            record_due_fields(observables, step, time, dt, std::slice::from_mut(schedule), artifacts)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn execute_native_device_resident_cuda_multilayer(
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    mut live: Option<(&[u32; 3], crate::LiveFieldCadence, Option<&serde_json::Value>, &mut dyn FnMut(StepUpdate) -> StepAction)>,
    artifact_writer: Option<ArtifactPipelineSender>,
    mut persistent_session: Option<&mut PersistentCudaMultilayerSession>,
    skip_m_download: bool,
    use_device_state: bool,
) -> Result<ExecutedRun, RunError> {
    validate_device_resident_cuda_multilayer_lane(plan)?;
    let (contexts, _) = build_contexts_and_states(
        plan,
        llg_overdamped_uses_pure_damping(plan.relaxation.as_ref()),
    )?;
    let (mut backend, persistent_key, reused_without_upload) =
        if let Some(session) = persistent_session.as_deref_mut() {
            session.acquire_backend(plan, outputs, &artifact_writer, use_device_state)?
        } else {
            (NativeFdmBackend::create_multilayer_v2(plan)?, None, false)
        };
    let device_info = backend.device_info().ok();
    let mut stage_telemetry = None;
    let scalar_bytes = match plan.precision {
        ExecutionPrecision::Single => std::mem::size_of::<f32>(),
        ExecutionPrecision::Double => std::mem::size_of::<f64>(),
    };
    let mut transfer_counters = DeviceResidentMultilayerTransferCounters::new(
        plan.layers.len(),
        scalar_bytes,
    );
    if !reused_without_upload {
        for layer in &plan.layers {
            transfer_counters.record_setup_h2d_vector(layer.initial_magnetization.len());
        }
    }
    let provenance = device_resident_multilayer_provenance(
        plan,
        device_info.clone(),
        stage_telemetry.clone(),
        transfer_counters,
        backend.resolved_thermal_seed(),
    )?;
    let mut artifacts = if let Some(writer) = artifact_writer {
        ArtifactRecorder::streaming(provenance.clone(), writer)
    } else {
        ArtifactRecorder::in_memory(provenance.clone())
    };
    let mut scalar_schedules = collect_scalar_schedules(outputs)?;
    let mut field_schedules = collect_field_schedules(outputs)?;
    let default_scalar_trace = scalar_schedules.is_empty();
    let dt = plan.fixed_timestep.ok_or_else(|| RunError {
        message: "device-resident multilayer FDM requires fixed_timestep".to_string(),
    })?;
    let initial_magnetization = flatten_layers(
        &plan
            .layers
            .iter()
            .map(|layer| layer.initial_magnetization.clone())
            .collect::<Vec<_>>(),
    );

    let magnet_names: Vec<&str> = contexts
        .iter()
        .map(|context| context.magnet_name.as_str())
        .collect();
    let track_vortex =
        crate::fdm::multilayer::outputs_request_vortex_core(outputs) || artifacts.requests_vortex_core();
    let can_snapshot_electrical = plan.mtj_transport.is_some() && plan.mtj_circuit.is_some();
    let configure_mtj_obs = can_snapshot_electrical || track_vortex;
    if configure_mtj_obs {
        let vortex_tracker = artifacts
            .vortex_tracker_params()
            .cloned()
            .unwrap_or_else(|| crate::fdm::multilayer::resolve_vortex_tracker_params(plan, None));
        backend.configure_mtj_observables_v1(
            plan,
            vortex_tracker.target_layer_index,
            track_vortex,
            &vortex_tracker.config,
        )?;
    }
    if plan.enable_demag {
        backend.refresh_multilayer_demag()?;
        stage_telemetry =
            Some(backend.snapshot_multilayer_demag_stage_telemetry(plan.layers.len() as u64)?);
    }
    let initial_autosave_fields = artifacts.due_accepted_step_fields(0, false);
    let initial_field_output_due = !initial_autosave_fields.is_empty()
        || field_schedules
            .iter()
            .any(|schedule| is_due(0.0, schedule.next_time));
    let (mut initial_stats, mut latest_observables) = if initial_field_output_due {
        let initial_observables = snapshot_native_multilayer_observables(
            plan,
            &contexts,
            &backend,
            &mut transfer_counters,
        )?;
        let initial_stats = make_step_stats(0, 0.0, 0.0, 0, &initial_observables);
        record_native_multilayer_due_fields(plan, &contexts, &backend,
            &initial_observables,
            0,
            0.0,
            0.0,
            &mut field_schedules,
            &mut artifacts,
        )?;
        record_accepted_step_autosave_fields(
            plan,
            &contexts,
            &backend,
            &initial_autosave_fields,
            &initial_observables,
            0,
            0.0,
            0.0,
            &field_schedules,
            &mut artifacts,
        )?;
        (initial_stats, Some((0u64, 0.0f64, initial_observables)))
    } else {
        let layer_scalars = backend.snapshot_multilayer_scalars(plan.layers.len())?;
        let initial_stats = make_step_stats_from_gpu_layer_scalars(
            0,
            0.0,
            0.0,
            0,
            None,
            &magnet_names,
            &layer_scalars,
            true,
        );
        (initial_stats, None)
    };
    if configure_mtj_obs {
        let (mtj_elec, vortex_core) =
            backend.snapshot_mtj_observables_v1(can_snapshot_electrical, track_vortex)?;
        initial_stats.mtj_electrical = mtj_elec;
        initial_stats.vortex_core = vortex_core;
    }
    let mut steps = Vec::new();
    if default_scalar_trace {
        artifacts.record_scalar(&initial_stats)?;
        steps.push(initial_stats.clone());
    }

    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
    let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();
    let mut current_time = 0.0;
    let mut latest_native_stats = None;
    let mut latest_scalar_stats: Option<StepStats> = Some(initial_stats);
    let mut cancelled = false;
    let mut paused = false;
    while current_time < until_seconds {
        let dt_step = dt.min(until_seconds - current_time);
        let native_stats = backend.step(dt_step)?;
        current_time = native_stats.time;
        if plan.enable_demag {
            stage_telemetry =
                Some(backend.snapshot_multilayer_demag_stage_telemetry(plan.layers.len() as u64)?);
        }

        let autosave_fields = artifacts.due_accepted_step_fields(native_stats.step, false);
        let field_output_due = !autosave_fields.is_empty()
            || field_schedules
                .iter()
                .any(|schedule| is_due(native_stats.time, schedule.next_time));
        // Admit once per accepted step; the live block below reuses it.
        let live_snapshot_due = live.as_mut().is_some_and(|(_, field_cadence, _, _)| {
            field_cadence.multilayer_field_due_at(native_stats.step, Some(native_stats.time))
        });
        let full_field_snapshot_due = field_output_due || live_snapshot_due;
        let scalar_due = default_scalar_trace
            || scalar_schedules
                .iter()
                .any(|schedule| is_due(native_stats.time, schedule.next_time))
            || plan.relaxation.is_some()
            || live.is_some();
        let mut live_observation_error = None;
        let observables = if full_field_snapshot_due {
            match snapshot_native_multilayer_observables(
                plan,
                &contexts,
                &backend,
                &mut transfer_counters,
            ) {
                Ok(observables) => Some(observables),
                Err(error) if !field_output_due => {
                    eprintln!(
                        "[fullmag-runner] CUDA multilayer optional live observation: {}",
                        error.message
                    );
                    live_observation_error = Some(error.message);
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        let mut stats = if let Some(observables) = observables.as_ref() {
            make_step_stats(
                native_stats.step,
                native_stats.time,
                native_stats.dt,
                native_stats.wall_time_ns,
                observables,
            )
        } else if scalar_due {
            let layer_scalars = backend.snapshot_multilayer_scalars(plan.layers.len())?;
            make_step_stats_from_gpu_layer_scalars(
                native_stats.step,
                native_stats.time,
                native_stats.dt,
                native_stats.wall_time_ns,
                native_stats.dt_suggested,
                &magnet_names,
                &layer_scalars,
                true,
            )
        } else {
            native_stats.clone()
        };
        if configure_mtj_obs && (observables.is_some() || scalar_due) {
            let (mtj_elec, vortex_core) =
                backend.snapshot_mtj_observables_v1(can_snapshot_electrical, track_vortex)?;
            stats.mtj_electrical = mtj_elec;
            stats.vortex_core = vortex_core;
        }

        if default_scalar_trace
            || scalar_schedules
                .iter()
                .any(|schedule| is_due(stats.time, schedule.next_time))
        {
            artifacts.record_scalar(&stats)?;
            steps.push(stats.clone());
            advance_due_schedules(&mut scalar_schedules, stats.time);
        }
        if let Some(observables) = observables.as_ref() {
            record_native_multilayer_due_fields(plan, &contexts, &backend,
                observables,
                stats.step,
                stats.time,
                stats.dt,
                &mut field_schedules,
                &mut artifacts,
            )?;
            record_accepted_step_autosave_fields(
                plan,
                &contexts,
                &backend,
                &autosave_fields,
                observables,
                stats.step,
                stats.time,
                stats.dt,
                &field_schedules,
                &mut artifacts,
            )?;
        }

        if let Some((grid, field_cadence, layout, on_step)) = live.as_mut() {
            let fields_due = live_snapshot_due;
            let magnetization_override = if observables.is_none() && fields_due {
                match copy_native_multilayer_m(&backend, plan) {
                    Ok(magnetization) => Some(magnetization),
                    Err(error) => {
                        live_observation_error = Some(match live_observation_error.take() {
                            Some(previous) => format!("{previous}; exact M copy failed: {}", error.message),
                            None => format!("exact M copy failed: {}", error.message),
                        });
                        None
                    }
                }
            } else {
                None
            };
            let update = make_multilayer_live_step_update(
                plan,
                &contexts,
                observables.as_ref(),
                &stats,
                [grid[0], grid[1], grid[2]],
                *layout,
                field_cadence.every_n(),
                &crate::quantities::field_materialization_quantity_ids(),
                fields_due,
                false,
                magnetization_override.as_deref(),
                live_observation_error.as_deref(),
            );
            match on_step(update) {
                StepAction::Continue => {}
                StepAction::Stop => cancelled = true,
                StepAction::Pause => paused = true,
            }
        }

        let plateau_range = energy_plateau.record(stats.e_total);
        let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
            stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                || torque_confirmation.observe_stats(
                    control,
                    &stats,
                    plateau_range,
                    plan.gyromagnetic_ratio,
                    average_damping(&contexts),
                    pure_damping_relax,
                )
        });
        let has_scalars = observables.is_some() || scalar_due;
        if let Some(observables) = observables {
            latest_observables = Some((stats.step, stats.time, observables));
        }
        if has_scalars {
            latest_scalar_stats = Some(stats);
        }
        latest_native_stats = Some(native_stats);
        if cancelled || paused || stop_for_relaxation {
            break;
        }
    }

    let final_native_stats = latest_native_stats.unwrap_or_default();
    let final_autosave_fields = artifacts.due_accepted_step_fields(final_native_stats.step, true);
    let final_field_output_due = !final_autosave_fields.is_empty()
        || field_schedules.iter().any(|schedule| {
            !schedule
                .last_sampled_time
                .is_some_and(|time| same_time(time, final_native_stats.time))
        });
    let need_terminal_observables = final_field_output_due || live.is_some();
    let mut terminal_observation_error = None;
    let final_observables = if need_terminal_observables {
        match latest_observables {
            Some((step, time, observables))
                if step == final_native_stats.step && same_time(time, final_native_stats.time) =>
            {
                Some(observables)
            }
            _ => match snapshot_native_multilayer_observables(
                plan,
                &contexts,
                &backend,
                &mut transfer_counters,
            ) {
                Ok(observables) => Some(observables),
                Err(error) if !final_field_output_due => {
                    eprintln!(
                        "[fullmag-runner] CUDA multilayer terminal observation unavailable: {}",
                        error.message
                    );
                    terminal_observation_error = Some(error.message);
                    None
                }
                Err(error) => return Err(error),
            },
        }
    } else {
        None
    };
    let mut final_stats = if let Some(observables) = final_observables.as_ref() {
        make_step_stats(
            final_native_stats.step,
            final_native_stats.time,
            final_native_stats.dt,
            final_native_stats.wall_time_ns,
            observables,
        )
    } else if let Some(cached) = latest_scalar_stats.as_ref().filter(|cached| {
        cached.step == final_native_stats.step
            && same_time(cached.time, final_native_stats.time)
    }) {
        cached.clone()
    } else {
        let layer_scalars = backend.snapshot_multilayer_scalars(plan.layers.len())?;
        make_step_stats_from_gpu_layer_scalars(
            final_native_stats.step,
            final_native_stats.time,
            final_native_stats.dt,
            final_native_stats.wall_time_ns,
            final_native_stats.dt_suggested,
            &magnet_names,
            &layer_scalars,
            true,
        )
    };
    if configure_mtj_obs
        && (final_stats.mtj_electrical.is_none() && can_snapshot_electrical
            || final_stats.vortex_core.is_none() && track_vortex)
    {
        let (mtj_elec, vortex_core) =
            backend.snapshot_mtj_observables_v1(can_snapshot_electrical, track_vortex)?;
        final_stats.mtj_electrical = mtj_elec;
        final_stats.vortex_core = vortex_core;
    }
    let final_magnetization = if skip_m_download {
        Vec::new()
    } else {
        match final_observables.as_ref() {
            Some(observables) => observables.magnetization.clone(),
            None => copy_native_multilayer_m(&backend, plan)?,
        }
    };
    if let Some((grid, field_cadence, layout, on_step)) = live.as_mut() {
        let magnetization_override = final_observables
            .is_none()
            .then_some(final_magnetization.as_slice());
        emit_multilayer_terminal_step_updates(
            plan,
            &contexts,
            final_observables.as_ref(),
            &final_stats,
            [grid[0], grid[1], grid[2]],
            *layout,
            field_cadence.every_n(),
            magnetization_override,
            terminal_observation_error.as_deref(),
            &mut **on_step,
        );
    }
    if !steps
        .iter()
        .any(|step| step.step == final_stats.step && same_time(step.time, final_stats.time))
    {
        artifacts.record_scalar(&final_stats)?;
        steps.push(final_stats.clone());
    }
    for schedule in &mut field_schedules {
        if schedule
            .last_sampled_time
            .is_some_and(|time| same_time(time, final_stats.time))
        {
            continue;
        }
        if let Some(obs) = final_observables.as_ref() {
            if let Some(snap) = native_multilayer_spatial_output(
                plan, &contexts, &backend, obs, &schedule.name,
                final_stats.step, final_stats.time, final_stats.dt,
            )? {
                artifacts.record_field_snapshot(snap)?;
                schedule.last_sampled_time = Some(final_stats.time);
                continue;
            }
        }
        artifacts.record_field_snapshot(FieldSnapshot {
            name: schedule.name.clone(),
            step: final_stats.step,
            time: final_stats.time,
            solver_dt: final_stats.dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: final_stats.step.saturating_add(1),
            values: FieldSnapshot::flatten_vec3({
                let obs = final_observables.as_ref().ok_or_else(|| RunError {
                    message: terminal_observation_error
                        .clone()
                        .unwrap_or_else(|| "CUDA multilayer terminal field snapshot is unavailable".into()),
                })?;
                select_state_observable_field(obs, &schedule.name, !obs.oersted_field.is_empty())?
            }),
        })?;
        schedule.last_sampled_time = Some(final_stats.time);
    }
    if !final_autosave_fields.is_empty() {
        let observables = final_observables.as_ref().ok_or_else(|| RunError {
            message: terminal_observation_error.clone().unwrap_or_else(|| {
                "CUDA multilayer terminal autosave field snapshot is unavailable".into()
            }),
        })?;
        record_accepted_step_autosave_fields(
            plan,
            &contexts,
            &backend,
            &final_autosave_fields,
            observables,
            final_stats.step,
            final_stats.time,
            final_stats.dt,
            &field_schedules,
            &mut artifacts,
        )?;
    }

    let mut final_prov = device_resident_multilayer_provenance(
        plan,
        device_info,
        stage_telemetry,
        transfer_counters,
        backend.resolved_thermal_seed(),
    )?;
    if let Some(elasto) = plan.elastodynamics.as_ref().filter(|e| e.has_piezoelectricity) {
        let pz = backend.get_piezo_scalars()?;
        final_prov.piezoelectric_telemetry =
            crate::fdm::cpu::elastodynamics_driver::build_fdm_piezo_telemetry(
                elasto,
                pz.e_elec_j,
                pz.h_piezo_j,
                pz.gauss_residual_norm,
                pz.max_abs_phi_e_v,
            );
    }
    artifacts.replace_provenance_synchronously(final_prov)?;
    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    let status = if paused {
        RunStatus::Paused
    } else if cancelled {
        RunStatus::Cancelled
    } else {
        RunStatus::Completed
    };
    let completion = crate::relaxation::resolve_stage_completion(
        status,
        plan.relaxation.as_ref(),
        crate::relaxation::RelaxationCompletionMetrics {
            max_torque_apm: Some(final_stats.max_torque_Apm),
            torque_confirmed: torque_confirmation.confirmed(),
            accepted_energy_plateau_range_j: energy_plateau.range(),
            steps: final_stats.step,
            relaxation_time_s: Some(final_stats.time),
            numerical_stagnation: false,
        },
    );

    let mut auxiliary_artifacts = Vec::new();
    if let Some(electrical_artifact) = backend.build_cuda_mtj_final_electrical_artifact(plan)? {
        let payload = serde_json::to_vec_pretty(&electrical_artifact).map_err(|error| RunError {
            message: format!("serialize CUDA MTJ final electrical artifact failed: {error}"),
        })?;
        auxiliary_artifacts.push(AuxiliaryArtifact {
            relative_path: MTJ_ELECTRICAL_FINAL_ARTIFACT_PATH.to_string(),
            bytes: payload,
        });
    }
    if let Some(tier2_artifact) =
        backend.build_cuda_tier2_final_artifact(plan, final_stats.time)?
    {
        let payload = serde_json::to_vec_pretty(&tier2_artifact).map_err(|error| RunError {
            message: format!("serialize CUDA Tier-2 final artifact failed: {error}"),
        })?;
        auxiliary_artifacts.push(AuxiliaryArtifact {
            relative_path:
                crate::fdm::cpu::multilayer_tier2_driver::MTJ_TIER2_FINAL_ARTIFACT_PATH.to_string(),
            bytes: payload,
        });
    }

    if let Some(session) = persistent_session {
        session.release_backend(
            persistent_key,
            backend,
            status,
            (!skip_m_download).then_some(final_magnetization.as_slice()),
        );
    }

    Ok(ExecutedRun {
        result: RunResult {
            status,
            steps,
            final_magnetization,
            completion: Some(completion),
        },
        initial_magnetization,
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts,
        provenance,
    })
}

fn device_resident_multilayer_provenance(
    plan: &FdmMultilayerPlanIR,
    device_info: Option<DeviceInfo>,
    stage_telemetry: Option<FdmMultilayerStageTelemetry>,
    transfer_counters: DeviceResidentMultilayerTransferCounters,
    resolved_thermal_seed: Option<u64>,
) -> Result<ExecutionProvenance, RunError> {
    let timestep_policy = crate::resolve_timestep_policy(
        Some(plan.integrator),
        plan.fixed_timestep,
        None,
        crate::types::TimestepExecutionLane::fdm_cuda(plan.precision),
    )?;
    let fdm_fft_execution =
        crate::fdm::resolve_cuda_fft_execution_for_demag(plan.enable_demag, plan.fft.as_ref())?;
    let precision = match plan.precision {
        ExecutionPrecision::Single => "single",
        ExecutionPrecision::Double => "double",
    }
    .to_string();
    Ok(ExecutionProvenance {
        charge_transport: None,
        execution_engine: "cuda_native_multilayer_convolution".to_string(),
        precision,
        fdm_fft_execution,
        demag_operator_kind: plan
            .enable_demag
            .then(|| "native_multilayer_tensor_fft_newell".to_string()),
        fft_backend: plan.enable_demag.then(|| "cuFFT".to_string()),
        device_name: device_info.as_ref().map(|info| info.name.clone()),
        compute_capability: device_info
            .as_ref()
            .map(|info| info.compute_capability.clone()),
        cuda_driver_version: device_info.as_ref().map(|info| info.driver_version),
        cuda_runtime_version: device_info.as_ref().map(|info| info.runtime_version),
        timestep_policy: Some(timestep_policy),
        fdm_multilayer_transfer_telemetry: Some(transfer_counters.telemetry(plan.precision)),
        fdm_multilayer_stage_telemetry: stage_telemetry,
        random_seed: resolved_thermal_seed,
        ..Default::default()
    })
}

/// Persistent device-resident CUDA multilayer MTJ session reusing cuFFT plans, FVM charge
/// transport buffers, circuit DAE state, and observable workspaces across sweep/hysteresis points
/// with zero warm-step full-vector H2D/D2H transfers.
pub(crate) struct PersistentCudaMultilayerMtjSession {
    plan: FdmMultilayerPlanIR,
    backend: NativeFdmBackend,
    magnet_names: Vec<String>,
    device_info: Option<DeviceInfo>,
    stage_telemetry: Option<FdmMultilayerStageTelemetry>,
    transfer_counters: DeviceResidentMultilayerTransferCounters,
    can_snapshot_electrical: bool,
    track_vortex: bool,
    current_time_s: f64,
    step_count: u64,
}

impl PersistentCudaMultilayerMtjSession {
    pub(crate) fn create(
        plan: &FdmMultilayerPlanIR,
        tracker: &crate::fdm::multilayer::ResolvedVortexTrackerParams,
        track_vortex: bool,
    ) -> Result<Self, RunError> {
        validate_device_resident_cuda_multilayer_lane(plan)?;
        let mut backend = NativeFdmBackend::create_multilayer_v2(plan)?;
        let device_info = backend.device_info().ok();
        let can_snapshot_electrical = plan.mtj_transport.is_some() && plan.mtj_circuit.is_some();
        if can_snapshot_electrical || track_vortex {
            backend.configure_mtj_observables_v1(
                plan,
                tracker.target_layer_index,
                track_vortex,
                &tracker.config,
            )?;
        }
        let scalar_bytes = match plan.precision {
            ExecutionPrecision::Single => std::mem::size_of::<f32>(),
            ExecutionPrecision::Double => std::mem::size_of::<f64>(),
        };
        let mut transfer_counters =
            DeviceResidentMultilayerTransferCounters::new(plan.layers.len(), scalar_bytes);
        for layer in &plan.layers {
            transfer_counters.record_setup_h2d_vector(layer.initial_magnetization.len());
        }
        let mut stage_telemetry = None;
        if plan.enable_demag {
            backend.refresh_multilayer_demag()?;
            stage_telemetry =
                Some(backend.snapshot_multilayer_demag_stage_telemetry(plan.layers.len() as u64)?);
        }
        let magnet_names = plan.layers.iter().map(|l| l.magnet_name.clone()).collect();
        Ok(Self {
            plan: plan.clone(),
            backend,
            magnet_names,
            device_info,
            stage_telemetry,
            transfer_counters,
            can_snapshot_electrical,
            track_vortex,
            current_time_s: 0.0,
            step_count: 0,
        })
    }

    pub(crate) fn current_time(&self) -> f64 {
        self.current_time_s
    }

    pub(crate) fn step_count(&self) -> u64 {
        self.step_count
    }

    pub(crate) fn plan(&self) -> &FdmMultilayerPlanIR {
        &self.plan
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reconfigure_circuit(
        &mut self,
        circ: &fullmag_ir::mtj::ResolvedFdmExternalCircuitIR,
        external_field_am: Option<[f64; 3]>,
        reset_lockin: bool,
        reset_reactive_state: bool,
        lockin_window_start_s: f64,
        lockin_window_end_s: Option<f64>,
        v_dc_baseline_v: f64,
    ) -> Result<(), RunError> {
        if let Some(h) = external_field_am {
            self.plan.external_field = Some(h);
        }
        self.plan.mtj_circuit = Some(circ.clone());
        self.can_snapshot_electrical = self.plan.mtj_transport.is_some();
        self.backend.reconfigure_multilayer_mtj_circuit_v1(
            circ,
            external_field_am,
            reset_lockin,
            reset_reactive_state,
            lockin_window_start_s,
            lockin_window_end_s,
            v_dc_baseline_v,
        )
    }

    pub(crate) fn upload_flat_magnetization(&mut self, flat_m: &[[f64; 3]]) -> Result<(), RunError> {
        let mut offset = 0usize;
        for (layer_index, layer) in self.plan.layers.iter().enumerate() {
            let count = layer.initial_magnetization.len();
            let end = offset.checked_add(count).ok_or_else(|| RunError {
                message: "CUDA persistent MTJ session magnetization slice overflow".to_string(),
            })?;
            let slice = flat_m.get(offset..end).ok_or_else(|| RunError {
                message: format!(
                    "CUDA persistent MTJ session magnetization length mismatch: expected at least {end}, got {}",
                    flat_m.len()
                ),
            })?;
            self.backend
                .upload_layer_magnetization(layer_index as u32, slice)?;
            offset = end;
        }
        if offset != flat_m.len() {
            return Err(RunError {
                message: format!(
                    "CUDA persistent MTJ session magnetization length mismatch: expected {offset}, got {}",
                    flat_m.len()
                ),
            });
        }
        if self.plan.enable_demag {
            self.backend.refresh_multilayer_demag()?;
        }
        Ok(())
    }

    pub(crate) fn step(&mut self, dt_s: f64, include_vortex: bool) -> Result<StepStats, RunError> {
        let native_stats = self.backend.step(dt_s)?;
        self.current_time_s = native_stats.time;
        self.step_count = native_stats.step;
        if self.plan.enable_demag {
            self.stage_telemetry = Some(
                self.backend
                    .snapshot_multilayer_demag_stage_telemetry(self.plan.layers.len() as u64)?,
            );
        }
        let magnet_refs: Vec<&str> = self.magnet_names.iter().map(String::as_str).collect();
        let layer_scalars = self.backend.snapshot_multilayer_scalars(self.plan.layers.len())?;
        let mut stats = make_step_stats_from_gpu_layer_scalars(
            native_stats.step,
            native_stats.time,
            native_stats.dt,
            native_stats.wall_time_ns,
            native_stats.dt_suggested,
            &magnet_refs,
            &layer_scalars,
            true,
        );
        let want_vortex = include_vortex && self.track_vortex;
        if self.can_snapshot_electrical || want_vortex {
            let (mtj_elec, vortex_core) = self
                .backend
                .snapshot_mtj_observables_v1(self.can_snapshot_electrical, want_vortex)?;
            stats.mtj_electrical = mtj_elec;
            stats.vortex_core = vortex_core;
        }
        Ok(stats)
    }

    pub(crate) fn snapshot_observables(&mut self, include_vortex: bool) -> Result<StepStats, RunError> {
        let magnet_refs: Vec<&str> = self.magnet_names.iter().map(String::as_str).collect();
        let layer_scalars = self.backend.snapshot_multilayer_scalars(self.plan.layers.len())?;
        let mut stats = make_step_stats_from_gpu_layer_scalars(
            self.step_count,
            self.current_time_s,
            0.0,
            0,
            None,
            &magnet_refs,
            &layer_scalars,
            true,
        );
        let want_vortex = include_vortex && self.track_vortex;
        if self.can_snapshot_electrical || want_vortex {
            let (mtj_elec, vortex_core) = self
                .backend
                .snapshot_mtj_observables_v1(self.can_snapshot_electrical, want_vortex)?;
            stats.mtj_electrical = mtj_elec;
            stats.vortex_core = vortex_core;
        }
        Ok(stats)
    }

    pub(crate) fn per_layer_m_avg(&mut self) -> Result<std::collections::BTreeMap<String, [f64; 3]>, RunError> {
        let layer_scalars = self.backend.snapshot_multilayer_scalars(self.plan.layers.len())?;
        let mut map = std::collections::BTreeMap::new();
        for (name, layer) in self.magnet_names.iter().zip(layer_scalars.rows.iter()) {
            map.insert(name.clone(), [layer.mx, layer.my, layer.mz]);
        }
        Ok(map)
    }

    pub(crate) fn get_electrical_detail(
        &self,
    ) -> Result<
        (
            fullmag_fdm_sys::fullmag_mtj_circuit_stage_state_v1,
            fullmag_fdm_sys::fullmag_mtj_electrical_observables_v1,
            fullmag_fdm_sys::fullmag_fdm_mtj_breakdown_info_v1,
        ),
        RunError,
    > {
        self.backend.get_multilayer_mtj_electrical_v1()
    }

    pub(crate) fn copy_layer_m_for_snapshot(
        &mut self,
        layer_index: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        let layer = self.plan.layers.get(layer_index).ok_or_else(|| RunError {
            message: format!("CUDA snapshot layer_index {layer_index} out of range"),
        })?;
        let count = layer.initial_magnetization.len();
        let m = self.backend.copy_layer_m(layer_index as u32, count)?;
        self.transfer_counters
            .record_observed_snapshot_d2h_vector(count);
        self.transfer_counters.finish_host_snapshot();
        Ok(m)
    }

    pub(crate) fn copy_final_m(&self) -> Result<Vec<[f64; 3]>, RunError> {
        copy_native_multilayer_m(&self.backend, &self.plan)
    }

    pub(crate) fn provenance(&self) -> Result<ExecutionProvenance, RunError> {
        device_resident_multilayer_provenance(
            &self.plan,
            self.device_info.clone(),
            self.stage_telemetry.clone(),
            self.transfer_counters,
            self.backend.resolved_thermal_seed(),
        )
    }
}

fn snapshot_native_multilayer_observables(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    backend: &NativeFdmBackend,
    transfer_counters: &mut DeviceResidentMultilayerTransferCounters,
) -> Result<StateObservables, RunError> {
    let mut magnetization = Vec::new();
    let mut exchange_field = Vec::new();
    let mut demag_field = Vec::new();
    let mut external_field = Vec::new();
    let mut anisotropy_field = Vec::new();
    let mut dmi_field = Vec::new();
    let mut rotated_dmi_field = Vec::new();
    let mut oersted_field = Vec::new();
    let mut effective_field = Vec::new();
    let mut torque_field = Vec::new();
    let mut exchange_energy = 0.0;
    let mut demag_energy = 0.0;
    let mut external_energy = 0.0;
    let mut anisotropy_energy = 0.0;
    let mut dmi_energy = 0.0;
    let mut rotated_dmi_energy = 0.0;
    let mut max_dm_dt: f64 = 0.0;
    let mut max_h_eff: f64 = 0.0;
    let mut max_h_demag: f64 = 0.0;
    let mut per_object_scalars = std::collections::HashMap::new();

    let has_mtj_oersted = plan.mtj_transport.as_ref().is_some_and(|transport| {
        transport.oersted.enabled || transport.oersted.field_line_basis.is_some()
    });
    let has_live_vcma = plan
        .mtj_transport
        .as_ref()
        .is_some_and(|transport| !transport.vcma_bindings.is_empty());
    let gpu_vcma_layer_scalars = if has_live_vcma {
        Some(backend.snapshot_multilayer_scalars(plan.layers.len())?)
    } else {
        None
    };

    let mut fixed_field = Vec::new();
    let mut layer_m = Vec::with_capacity(plan.layers.len());
    for (layer_index, layer) in plan.layers.iter().enumerate() {
        let cell_count = layer.initial_magnetization.len();
        layer_m.push(backend.copy_layer_m(layer_index as u32, cell_count)?);
    }
    let mtj_accum = if !plan.interlayer_couplings.is_empty()
        || !plan.exchange_bias_interfaces.is_empty()
        || !plan.interfacial_anisotropies.is_empty()
    {
        let views: Vec<MtjLayerView<'_>> = contexts
            .iter()
            .zip(layer_m.iter())
            .map(|(context, m)| MtjLayerView {
                magnetization: m,
                active_mask: context.problem.active_mask.as_deref(),
                ms_scalar: context.problem.material.saturation_magnetisation,
                ms_field: context.problem.ms_field.as_deref(),
                cell_volume_m3: context.problem.cell_size.volume(),
            })
            .collect();
        Some(accumulate_multilayer_mtj_fields_and_energies(
            &views,
            &plan.interlayer_couplings,
            &plan.exchange_bias_interfaces,
            &plan.interfacial_anisotropies,
        ))
    } else {
        None
    };

    for (layer_index, ((layer, context), m)) in plan
        .layers
        .iter()
        .zip(contexts.iter())
        .zip(layer_m.into_iter())
        .enumerate()
    {
        let cell_count = layer.initial_magnetization.len();
        let mut h_demag = backend.copy_layer_h_demag(layer_index as u32, cell_count)?;
        let mut h_ex = backend.copy_layer_h_ex(layer_index as u32, cell_count)?;
        let mut h_ani = backend.copy_layer_h_ani(layer_index as u32, cell_count)?;
        let mut h_dmi = backend.copy_layer_h_dmi(layer_index as u32, cell_count)?;
        let mut h_rotated_dmi = if has_rotated_interfacial_dmi(plan) {
            backend.copy_layer_h_rotated_dmi(layer_index as u32, cell_count)?
        } else {
            vec![[0.0; 3]; cell_count]
        };
        let mut h_oersted = if has_mtj_oersted {
            Some(backend.copy_layer_h_oersted(layer_index as u32, cell_count)?)
        } else {
            None
        };
        let mut native_h_eff = backend.copy_layer_h_eff(layer_index as u32, cell_count)?;
        let active_mask = context.problem.active_mask.as_deref();
        // The native multilayer ABI materializes the uniform Zeeman field in
        // the host-side copy helper (and may copy only its uint8 active mask
        // from the device).  It is therefore not a vector D2H payload.  Build
        // the same field from the canonical plan and count only the six
        // actual vector copies below.
        let mut h_ext = plan
            .external_field
            .map(|field| {
                (0..cell_count)
                    .map(|index| {
                        if active_mask.is_none_or(|mask| mask[index]) {
                            field
                        } else {
                            [0.0; 3]
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| vec![[0.0; 3]; cell_count]);
        let mut h_mtj = mtj_accum
            .as_ref()
            .map(|acc| acc.fields[layer_index].clone());
        // H_rotated_dmi is a real native observable only when the plan
        // contains the rotated term.  Keep the receipt count exact for
        // conventional-DMI snapshots (six fields) while retaining the
        // seventh device-to-host vector for an active rDMI term and one
        // additional vector when dynamic MTJ Oersted is enabled.
        let observed_vector_fields =
            observed_snapshot_vector_field_count(has_rotated_interfacial_dmi(plan))
                + u64::from(has_mtj_oersted);
        for _ in 0..observed_vector_fields {
            transfer_counters.record_observed_snapshot_d2h_vector(cell_count);
        }
        for field in [
            &mut h_demag,
            &mut h_ex,
            &mut h_ext,
            &mut h_ani,
            &mut h_dmi,
            &mut h_rotated_dmi,
            &mut native_h_eff,
        ] {
            zero_outside_active(field, active_mask);
        }
        if let Some(ref mut mtj_field) = h_mtj {
            zero_outside_active(mtj_field, active_mask);
        }
        if let Some(ref mut oe_field) = h_oersted {
            zero_outside_active(oe_field, active_mask);
        }
        let h_eff = if plan.elastodynamics.is_some() {
            // Native GPU multilayer H_eff already includes H_mel pulled from the
            // unified mechanical mesh via DeviceMultilayerPullMap.
            if native_h_eff
                .iter()
                .any(|v| !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite())
            {
                return Err(RunError {
                    message: format!(
                        "native multilayer snapshot H_eff for '{}' contains non-finite values",
                        layer.layer_id
                    ),
                });
            }
            native_h_eff
        } else if has_live_vcma {
            // Live VCMA modulates interfacial anisotropy K_{s,eff} = K_s + xi * delta_phi / t_b
            // directly inside GPU H_eff while host mtj_accum evaluates K_s only.
            native_h_eff
        } else {
            let mut terms: Vec<&[[f64; 3]]> = vec![
                &h_ex,
                &h_demag,
                &h_ext,
                &h_ani,
                &h_dmi,
                &h_rotated_dmi,
            ];
            if let Some(ref mtj_field) = h_mtj {
                terms.push(mtj_field.as_slice());
            }
            if let Some(ref oe_field) = h_oersted {
                terms.push(oe_field.as_slice());
            }
            canonical_snapshot_effective_field(
                &native_h_eff,
                &terms,
                plan.precision,
                &layer.layer_id,
            )?
        };

        let cell_volume = context.problem.cell_size.volume();
        let mtj_exchange_energy = mtj_accum
            .as_ref()
            .map_or(0.0, |acc| acc.exchange_energy_delta_j[layer_index]);
        let mtj_anisotropy_energy = mtj_accum
            .as_ref()
            .map_or(0.0, |acc| acc.anisotropy_energy_delta_j[layer_index]);
        let local_exchange_energy = m
            .iter()
            .zip(h_ex.iter())
            .enumerate()
            .map(|(cell, (m, h))| -0.5 * MU0 * context.problem.ms_at(cell) * cell_volume * dot(*m, *h))
            .sum::<f64>()
            + mtj_exchange_energy;
        let local_demag_energy = m
            .iter()
            .zip(h_demag.iter())
            .enumerate()
            .map(|(cell, (m, h))| -0.5 * MU0 * context.problem.ms_at(cell) * cell_volume * dot(*m, *h))
            .sum::<f64>();
        // Non-variational Oersted H_oe MUST NEVER enter conservative external/total energy.
        let local_external_energy = m
            .iter()
            .zip(h_ext.iter())
            .enumerate()
            .map(|(cell, (m, h))| -MU0 * context.problem.ms_at(cell) * cell_volume * dot(*m, *h))
            .sum::<f64>();
        // Local energies must not call problem.observe(): that convenience
        // method constructs a CPU FFT/Newell workspace even with demag off.
        // Use the canonical local energy functionals without recomputing fields,
        // or the GPU-reduced layer e_ani when live VCMA is active.
        let local_anisotropy_energy = if let Some(ref scalars) = gpu_vcma_layer_scalars {
            scalars.rows[layer_index].e_ani
        } else {
            context
                .problem
                .anisotropy_energy_density_from_vectors(&m)
                .into_iter()
                .sum::<f64>()
                * cell_volume
                + mtj_anisotropy_energy
        };
        let local_dmi_energy = context.problem
            .dmi_energy_density_from_vectors(&m)
            .into_iter().sum::<f64>() * cell_volume;
        let local_rotated_dmi_energy = context.problem
            .rotated_interfacial_dmi_energy_from_vectors(&m);
        let rhs = llg_rhs_for_layer(context, &m, &h_eff);
        let local_torque = compute_torque_field(
            &m,
            &h_eff,
            context.problem.material.damping,
            context.problem.dynamics.precession_enabled,
        );
        let ([mx, my, mz], m_weight) = layer_moment_weighted_m_and_weight(
            &context.problem,
            &m,
            active_mask,
            cell_volume,
        );
        let local_mel = context.problem.magnetoelastic_energy(&m);
        if context.problem.terms.magnetoelastic.is_some() {
            fixed_field.extend(context.problem.magnetoelastic_field(&m));
        }
        let local_total = local_mel + local_exchange_energy
            + local_demag_energy
            + local_external_energy
            + local_anisotropy_energy
            + local_dmi_energy;
        per_object_scalars.insert(
            context.magnet_name.clone(),
            std::collections::HashMap::from([
                ("e_ex".to_string(), local_exchange_energy),
                ("e_demag".to_string(), local_demag_energy),
                ("e_ext".to_string(), local_external_energy),
                ("e_ani".to_string(), local_anisotropy_energy),
                ("e_dmi".to_string(), local_dmi_energy),
                ("e_rotated_dmi".to_string(), local_rotated_dmi_energy),
                ("e_total".to_string(), local_total),
                ("e_mel".to_string(), local_mel),
                ("mx".to_string(), mx),
                ("my".to_string(), my),
                ("mz".to_string(), mz),
                ("m_weight".to_string(), m_weight),
            ]),
        );

        exchange_energy += local_exchange_energy;
        demag_energy += local_demag_energy;
        external_energy += local_external_energy;
        anisotropy_energy += local_anisotropy_energy;
        dmi_energy += local_dmi_energy;
        rotated_dmi_energy += local_rotated_dmi_energy;
        max_dm_dt = max_dm_dt.max(max_norm(&rhs));
        max_h_eff = max_h_eff.max(max_norm(&h_eff));
        max_h_demag = max_h_demag.max(max_norm(&h_demag));
        magnetization.extend(m);
        exchange_field.extend(h_ex);
        demag_field.extend(h_demag);
        external_field.extend(h_ext);
        anisotropy_field.extend(h_ani);
        dmi_field.extend(h_dmi);
        rotated_dmi_field.extend(h_rotated_dmi);
        if let Some(oe_field) = h_oersted {
            oersted_field.extend(oe_field);
        }
        effective_field.extend(h_eff);
        torque_field.extend(local_torque);
    }

    for values in per_object_scalars.values_mut() {
        values.insert("max_dm_dt".to_string(), max_dm_dt);
        values.insert("max_h_eff".to_string(), max_h_eff);
        values.insert("max_h_demag".to_string(), max_h_demag);
    }
    let max_torque_apm = max_torque_residual_apm_from_field(&magnetization, &effective_field);
    let mech_energy = if let Some(elasto) = plan.elastodynamics.as_ref() {
        let (e_el, e_kin_el, e_mel, _, _, _) = backend.get_mech_scalars()?;
        let mech_pot = if elasto.has_piezoelectricity {
            let pz = backend.get_piezo_scalars()?;
            if pz.piezo_active != 0 {
                pz.h_piezo_j
            } else {
                e_el
            }
        } else {
            e_el
        };
        mech_pot + e_kin_el + e_mel
    } else {
        0.0
    };
    let total_energy = exchange_energy
        + demag_energy
        + external_energy
        + anisotropy_energy
        + dmi_energy
        + mech_energy;
    let observables = StateObservables {
        magnetization,
        torque_field,
        exchange_field,
        demag_field,
        external_field,
        antenna_field: vec![[0.0; 3]; effective_field.len()],
        drive_field: vec![[0.0; 3]; effective_field.len()],
        effective_field,
        anisotropy_field,
        dmi_field,
        rotated_dmi_field,
        magnetoelastic_field: fixed_field,
        cubic_anisotropy_field: Vec::new(),
        bulk_dmi_field: Vec::new(),
        oersted_field,
        thermal_field: Vec::new(),
        exchange_energy,
        demag_energy,
        external_energy,
        drive_energy: 0.0,
        anisotropy_energy,
        dmi_energy,
        rotated_dmi_energy,
        total_energy,
        max_dm_dt,
        max_rhs_all_norm_per_s: max_dm_dt,
        max_h_eff,
        max_h_demag,
        max_torque_Apm: max_torque_apm,
        max_torque_all_Apm: max_torque_apm,
        per_object_scalars,
    };
    transfer_counters.finish_host_snapshot();
    Ok(observables)
}

fn copy_native_multilayer_m(
    backend: &NativeFdmBackend,
    plan: &FdmMultilayerPlanIR,
) -> Result<Vec<[f64; 3]>, RunError> {
    let mut layers = Vec::with_capacity(plan.layers.len());
    for (layer_index, layer) in plan.layers.iter().enumerate() {
        let layer_index = u32::try_from(layer_index).map_err(|_| RunError {
            message: "CUDA multilayer layer index exceeds the native ABI range".into(),
        })?;
        let magnetization = backend.copy_layer_m(
            layer_index,
            layer.initial_magnetization.len(),
        )?;
        if magnetization.len() != layer.initial_magnetization.len() {
            return Err(RunError {
                message: format!(
                    "CUDA multilayer layer {layer_index} returned an incomplete exact M carrier"
                ),
            });
        }
        layers.push(magnetization);
    }
    Ok(flatten_layers(&layers))
}

/// Snapshot an accepted multilayer FDM state on the same CUDA execution route
/// that produced it. Assisted multilayer observations retain their host-assisted
/// residency and original engine identity.
pub(crate) fn snapshot_accepted_multilayer_observables(
    plan: &FdmMultilayerPlanIR,
    accepted_m: &[[f64; 3]],
    quantities: &[&str],
    execution_engine: &str,
) -> Result<(StateObservables, Vec<crate::types::LivePreviewField>), RunError> {
    if let Some(layer) = plan.layers.iter().find(|layer| {
        layer.native_active_mask.as_ref().is_some_and(|mask| {
            mask.len() != layer.initial_magnetization.len()
        })
    }) {
        return Err(RunError {
            message: format!(
                "accepted CUDA multilayer active mask for layer '{}' does not match its native grid",
                layer.layer_id
            ),
        });
    }
    if accepted_m.iter().flatten().any(|value| !value.is_finite()) {
        return Err(RunError {
            message: "accepted CUDA multilayer magnetization contains nonfinite values".into(),
        });
    }
    let native_cell_count = plan.layers.iter().try_fold(0usize, |count, layer| {
        count.checked_add(layer.initial_magnetization.len())
    }).ok_or_else(|| RunError {
        message: "accepted CUDA multilayer cell count overflows usize".into(),
    })?;
    if accepted_m.len() != native_cell_count {
        return Err(RunError {
            message: format!(
                "accepted CUDA multilayer M has {} samples, expected {native_cell_count} in native-layer order",
                accepted_m.len()
            ),
        });
    }

    validate_accepted_multilayer_observation_cuda_lane(plan, execution_engine)?;
    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
    let (contexts, default_states) = build_contexts_and_states(plan, pure_damping_relax)?;
    let observables = match execution_engine {
        "cuda_native_multilayer_convolution" => {
            let mut backend = NativeFdmBackend::create_multilayer_v2(plan)?;
            let mut offset = 0usize;
            for (layer_index, layer) in plan.layers.iter().enumerate() {
                let end = offset.checked_add(layer.initial_magnetization.len()).ok_or_else(|| RunError {
                    message: "accepted CUDA multilayer layer offset overflows usize".into(),
                })?;
                backend.upload_layer_magnetization(
                    layer_index as u32,
                    accepted_m.get(offset..end).ok_or_else(|| RunError {
                        message: "accepted CUDA multilayer M does not cover a layer".into(),
                    })?,
                )?;
                offset = end;
            }
            if offset != accepted_m.len() {
                return Err(RunError {
                    message: "accepted CUDA multilayer layer map is incomplete".into(),
                });
            }
            backend.refresh_multilayer_demag()?;
            let scalar_bytes = match plan.precision {
                ExecutionPrecision::Single => std::mem::size_of::<f32>(),
                ExecutionPrecision::Double => std::mem::size_of::<f64>(),
            };
            let mut transfer_counters = DeviceResidentMultilayerTransferCounters::new(
                plan.layers.len(),
                scalar_bytes,
            );
            snapshot_native_multilayer_observables(
                plan,
                &contexts,
                &backend,
                &mut transfer_counters,
            )?
        }
        "cuda_native_multilayer_single_grid" => {
            let native = build_native_stacked_cuda_plan(plan)?.ok_or_else(|| RunError {
                message: "accepted CUDA multilayer state is not eligible for the native stacked-grid evaluator".into(),
            })?;
            let global_grid = native.global_grid;
            let global_count = usize::try_from(
                u64::from(global_grid[0])
                    .checked_mul(u64::from(global_grid[1]))
                    .and_then(|value| value.checked_mul(u64::from(global_grid[2])))
                    .ok_or_else(|| RunError {
                        message: "accepted CUDA native-stacked grid size overflows u64".into(),
                    })?,
            ).map_err(|_| RunError {
                message: "accepted CUDA native-stacked grid is not addressable".into(),
            })?;
            let mut global_m = native.combined_plan.initial_magnetization.clone();
            if global_m.len() != global_count || native.layers.len() != plan.layers.len() {
                return Err(RunError {
                    message: "accepted CUDA native-stacked plan has an inconsistent layer/grid map".into(),
                });
            }
            let global_dims = [global_grid[0] as usize, global_grid[1] as usize, global_grid[2] as usize];
            let mut source_offset = 0usize;
            for (layer, mapping) in plan.layers.iter().zip(native.layers.iter()) {
                let layer_count = layer.initial_magnetization.len();
                let source_end = source_offset.checked_add(layer_count).ok_or_else(|| RunError {
                    message: "accepted CUDA native-stacked source offset overflows usize".into(),
                })?;
                let local_m = accepted_m.get(source_offset..source_end).ok_or_else(|| RunError {
                    message: "accepted CUDA native-stacked M does not cover a layer".into(),
                })?;
                let [nx, ny, nz] = mapping.native_grid;
                if local_m.len() != nx.checked_mul(ny).and_then(|n| n.checked_mul(nz)).ok_or_else(|| RunError {
                    message: "accepted CUDA native-stacked layer grid overflows usize".into(),
                })? {
                    return Err(RunError {
                        message: format!("accepted CUDA native-stacked layer '{}' has an invalid local grid", layer.layer_id),
                    });
                }
                for z in 0..nz {
                    for y in 0..ny {
                        for x in 0..nx {
                            let local_index = z * ny * nx + y * nx + x;
                            if layer.native_active_mask.as_ref().is_some_and(|mask| !mask[local_index]) {
                                continue;
                            }
                            let gx = mapping.offset[0].checked_add(x).ok_or_else(|| RunError {
                                message: "accepted CUDA native-stacked x offset overflows usize".into(),
                            })?;
                            let gy = mapping.offset[1].checked_add(y).ok_or_else(|| RunError {
                                message: "accepted CUDA native-stacked y offset overflows usize".into(),
                            })?;
                            let gz = mapping.offset[2].checked_add(z).ok_or_else(|| RunError {
                                message: "accepted CUDA native-stacked z offset overflows usize".into(),
                            })?;
                            if gx >= global_dims[0] || gy >= global_dims[1] || gz >= global_dims[2] {
                                return Err(RunError {
                                    message: "accepted CUDA native-stacked layer maps outside the global grid".into(),
                                });
                            }
                            let global_index = gz * global_dims[1] * global_dims[0] + gy * global_dims[0] + gx;
                            global_m[global_index] = local_m[local_index];
                        }
                    }
                }
                source_offset = source_end;
            }
            if source_offset != accepted_m.len() {
                return Err(RunError {
                    message: "accepted CUDA native-stacked layer map is incomplete".into(),
                });
            }
            let mut backend = NativeFdmBackend::create_for_multilayer_grid(&native.combined_plan)?;
            backend.upload_magnetization(&global_m)?;
            backend.refresh_observables()?;
            observe_native_stacked_cuda(&backend, &native)?
        }
        "cuda_assisted_multilayer" => {
            let assisted_dispatch_selected =
                !validate_device_resident_cuda_multilayer_lane(plan).is_ok()
                    && validate_accepted_fdm_multilayer_cuda_lane(plan).is_ok()
                    && !(plan.planner_summary.requested_strategy == "auto"
                        && plan.integrator != IntegratorChoice::Heun
                        && fullmag_plan::fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi(
                            &plan.layers,
                            plan_has_nonzero_body_local_dmi(plan),
                        ));
            if !assisted_dispatch_selected {
                return Err(RunError {
                    message: "accepted CUDA multilayer engine does not match CUDA-assisted dispatch".into(),
                });
            }
            let mut states = default_states;
            let mut offset = 0usize;
            for (layer, state) in plan.layers.iter().zip(states.iter_mut()) {
                let end = offset.checked_add(layer.initial_magnetization.len()).ok_or_else(|| RunError {
                    message: "accepted CUDA-assisted layer offset overflows usize".into(),
                })?;
                let values = accepted_m.get(offset..end).ok_or_else(|| RunError {
                    message: "accepted CUDA-assisted M does not cover a layer".into(),
                })?;
                state.magnetization_mut().copy_from_slice(values);
                offset = end;
            }
            if offset != accepted_m.len() {
                return Err(RunError {
                    message: "accepted CUDA-assisted layer map is incomplete".into(),
                });
            }

            let mut native_demag = build_native_multilayer_demag_operator(plan)?;
            let mut gpu_contexts = build_gpu_contexts(plan)?;
            let observables = match plan.precision {
                ExecutionPrecision::Double => {
                    let demag_runtime = if plan.enable_demag && native_demag.is_none() {
                        Some(build_multilayer_demag_runtime(plan)?)
                    } else {
                        None
                    };
                    observe_multilayer_cuda(
                        &contexts,
                        &mut gpu_contexts,
                        &states,
                        demag_runtime.as_ref(),
                        native_demag.as_mut(),
                    )?
                }
                ExecutionPrecision::Single => {
                    let single_states = states
                        .iter()
                        .map(|state| LayerStateSingle {
                            magnetization: to_f32_vectors(state.magnetization()),
                            time_seconds: state.time_seconds,
                        })
                        .collect::<Vec<_>>();
                    let demag_runtime = if plan.enable_demag && native_demag.is_none() {
                        Some(build_multilayer_demag_runtime_f32(plan)?)
                    } else {
                        None
                    };
                    observe_multilayer_cuda_single(
                        &contexts,
                        &mut gpu_contexts,
                        &single_states,
                        demag_runtime.as_ref(),
                        native_demag.as_mut(),
                    )?
                }
            };
            observables
        }
        other => {
            return Err(RunError {
                message: format!("accepted CUDA multilayer materialization does not support execution engine '{other}'"),
            });
        }
    };

    let sample_count = observables.magnetization.len();
    if sample_count != native_cell_count {
        return Err(RunError {
            message: "accepted CUDA multilayer snapshot changed native-layer sample count".into(),
        });
    }
    let fields = build_multilayer_live_preview_fields(
        plan,
        &contexts,
        &observables,
        quantities,
        None,
    )?;
    Ok((observables, fields))
}

/// Validate the accepted source lane before reconstructing a target-only field.
/// Observation evaluates the demag operator without advancing its integrator.
fn validate_accepted_multilayer_observation_cuda_lane(
    plan: &FdmMultilayerPlanIR,
    execution_engine: &str,
) -> Result<(), RunError> {
    validate_accepted_fdm_multilayer_cuda_lane(plan)?;
    // The accepted PG-BB pair-payload lane does not advance an LLG
    // integrator. Its operator, geometry, material and budget gates have
    // already been checked above; D-07's fixed-Heun gate is unrelated here.
    if plan.relaxation.as_ref().is_some_and(|control| {
        control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb
    }) {
        return if execution_engine == "cuda_native_multilayer_convolution" {
            Ok(())
        } else {
            Err(RunError {
                message: "accepted CUDA multilayer BB Airbox observation requires its native pair-payload engine".into(),
            })
        };
    }
    match execution_engine {
        "cuda_native_multilayer_convolution" => {
            validate_device_resident_cuda_multilayer_lane(plan)?;
        }
        "cuda_native_multilayer_single_grid" => {
            if plan_requires_v2_device_resident_multilayer(plan) {
                return Err(RunError {
                    message: "mtj_strict_gpu_residency_violation: MTJ multilayer execution requires cuda_native_multilayer_convolution".into(),
                });
            }
            if validate_device_resident_cuda_multilayer_lane(plan).is_ok()
                || build_native_stacked_cuda_plan(plan)?.is_none()
            {
                return Err(RunError {
                    message: "accepted CUDA multilayer engine does not match native single-grid dispatch".into(),
                });
            }
        }
        "cuda_assisted_multilayer" => {
            if plan_requires_v2_device_resident_multilayer(plan) {
                return Err(RunError {
                    message: "mtj_strict_gpu_residency_violation: MTJ multilayer execution requires cuda_native_multilayer_convolution".into(),
                });
            }
            if validate_device_resident_cuda_multilayer_lane(plan).is_ok()
                || (plan.planner_summary.requested_strategy == "auto"
                    && plan.integrator != IntegratorChoice::Heun
                    && fullmag_plan::fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi(
                        &plan.layers, plan_has_nonzero_body_local_dmi(plan),
                    ))
            {
                return Err(RunError {
                    message: "accepted CUDA multilayer engine does not match CUDA-assisted dispatch".into(),
                });
            }
        }
        other => {
            return Err(RunError {
                message: format!("GPU Airbox observation does not support execution engine '{other}'"),
            });
        }
    }

    Ok(())
}

struct PeriodicAirboxObservation {
    workspace: fullmag_ir::ResolvedPeriodicImagesIR,
    source_offsets: Vec<[usize; 3]>,
}

fn periodic_airbox_observation(
    plan: &FdmMultilayerPlanIR,
    target: &crate::fdm::cpu::airbox_observation::AirboxObservationTarget,
    target_grid: [u32; 3],
) -> Result<Option<PeriodicAirboxObservation>, RunError> {
    use fullmag_ir::{AxisBoundary, FdmDemagPeriodicityIR};

    let Some(periodicity) = plan.periodicity.as_ref().filter(|policy| policy.has_any_periodic()) else {
        if plan.resolved_periodic_images.is_some() {
            return Err(RunError {
                message: "Airbox has resolved periodic images without a periodic source".into(),
            });
        }
        return Ok(None);
    };
    if periodicity.axes != [AxisBoundary::Periodic, AxisBoundary::Periodic, AxisBoundary::Open]
        || periodicity.demag != FdmDemagPeriodicityIR::TruncatedImages
        || plan.precision != ExecutionPrecision::Double
        || !plan.relaxation.as_ref().is_some_and(|control| {
            control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb
        })
    {
        return Err(RunError {
            message: "periodic Airbox requires the CUDA FP64 PG-BB XY truncated-image lane with open Z".into(),
        });
    }
    let source_workspace = periodicity
        .resolve_periodic_images(plan.common_cells, plan.precision)
        .map_err(|message| RunError { message })?;
    if source_workspace.is_none() || source_workspace != plan.resolved_periodic_images {
        return Err(RunError {
            message: "periodic Airbox source image resolution does not match the accepted plan".into(),
        });
    }
    let first_layer = plan.layers.first().ok_or_else(|| RunError {
        message: "periodic Airbox requires at least one source layer".into(),
    })?;
    if target_grid[..2] != plan.common_cells[..2]
        || target.spacing_m != first_layer.convolution_cell_size
    {
        return Err(RunError {
            message: "periodic Airbox must span one complete common XY period at the common cell pitch".into(),
        });
    }
    for axis in 0..2 {
        if aligned_airbox_cell_offset(
            first_layer.convolution_origin[axis],
            target.origin_m[axis],
            target.spacing_m[axis],
            target.shape[axis],
            target.shape[axis],
        ) != Some(0) {
            return Err(RunError {
                message: "periodic Airbox XY origin must match the common lattice origin".into(),
            });
        }
    }

    let mut source_offsets = Vec::with_capacity(plan.layers.len());
    for layer in &plan.layers {
        if layer.native_cell_size != target.spacing_m {
            return Err(RunError {
                message: format!("periodic Airbox source '{}' has a different native pitch", layer.layer_id),
            });
        }
        let mut offset = [0; 3];
        for axis in 0..3 {
            offset[axis] = aligned_airbox_cell_offset(
                layer.native_origin[axis],
                target.origin_m[axis],
                target.spacing_m[axis],
                layer.native_grid[axis] as usize,
                target.shape[axis],
            ).ok_or_else(|| RunError {
                message: format!(
                    "periodic Airbox source '{}' must have a fully contained integer-cell window on axis {axis}",
                    layer.layer_id,
                ),
            })?;
        }
        source_offsets.push(offset);
    }
    let workspace = periodicity
        .resolve_periodic_images(target_grid, plan.precision)
        .map_err(|message| RunError { message })?
        .ok_or_else(|| RunError {
            message: "periodic Airbox target image resolution is unavailable".into(),
        })?;
    Ok(Some(PeriodicAirboxObservation { workspace, source_offsets }))
}

fn aligned_airbox_cell_offset(
    source_origin: f64,
    target_origin: f64,
    pitch: f64,
    source_cells: usize,
    target_cells: usize,
) -> Option<usize> {
    let last_offset = target_cells.checked_sub(source_cells)?;
    let actual = (source_origin - target_origin) / pitch;
    let offset = actual.round();
    let scale = (source_origin / pitch).abs()
        .max((target_origin / pitch).abs())
        .max(target_cells as f64)
        .max(1.0);
    // Large absolute coordinates must never turn a fractional cell offset
    // into an accepted lattice match.
    let tolerance = (64.0 * f64::EPSILON * scale).min(1e-6);
    if !actual.is_finite() || !scale.is_finite() || offset < 0.0 || offset > last_offset as f64
        || (actual - offset).abs() > tolerance
    {
        return None;
    }
    Some(offset as usize)
}

fn embed_periodic_airbox_source(
    target: &mut [[f64; 3]],
    [tx, ty, _]: [usize; 3],
    [nx, ny, nz]: [usize; 3],
    [ox, oy, oz]: [usize; 3],
    physical_m: &[[f64; 3]],
    active_mask: Option<&[bool]>,
) {
    for z in 0..nz {
        for y in 0..ny {
            let target_row = ((z + oz) * ty + y + oy) * tx + ox;
            let source_row = (z * ny + y) * nx;
            for x in 0..nx {
                let source = source_row + x;
                if active_mask.is_none_or(|mask| mask[source]) {
                    for (sum, value) in target[target_row + x].iter_mut().zip(physical_m[source]) {
                        *sum += value;
                    }
                }
            }
        }
    }
}

/// Materialize the target-only Airbox H_demag field for an accepted CUDA
/// multilayer state. Open grids use host-side overlap transfer, while XY
/// periodic grids use exact aligned insertion. Convolution and field copy are performed
/// by a native CUDA FDM backend. The original execution engine is retained in
/// the manifest, including the host-assisted lane identity.
pub(crate) fn materialize_airbox_observation_snapshot_gpu(
    problem: &fullmag_ir::ProblemIR,
    plan: &FdmMultilayerPlanIR,
    execution_engine: &str,
) -> Result<Vec<crate::types::AuxiliaryArtifact>, RunError> {
    let target = crate::fdm::cpu::airbox_observation::airbox_observation_target(problem, plan)
        .map_err(|message| RunError { message })?;
    let Some(target) = target else {
        return Ok(Vec::new());
    };
    if !plan.enable_demag {
        return Err(RunError {
            message: "Airbox observation requires demagnetization enabled".into(),
        });
    }
    validate_accepted_multilayer_observation_cuda_lane(plan, execution_engine)?;
    let target_grid = [
        u32::try_from(target.shape[0]).map_err(|_| RunError {
            message: "GPU Airbox target grid x-axis exceeds u32".into(),
        })?,
        u32::try_from(target.shape[1]).map_err(|_| RunError {
            message: "GPU Airbox target grid y-axis exceeds u32".into(),
        })?,
        u32::try_from(target.shape[2]).map_err(|_| RunError {
            message: "GPU Airbox target grid z-axis exceeds u32".into(),
        })?,
    ];
    let target_cost = fullmag_plan::checked_fdm_grid_cost(
        target_grid,
        fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
    )
    .map_err(|error| RunError {
        message: format!("GPU Airbox target grid budget rejected before allocation: {error}"),
    })?;
    let target_cells = usize::try_from(target_cost.cells).map_err(|_| RunError {
        message: format!(
            "GPU Airbox target cell count {} is not addressable",
            target_cost.cells
        ),
    })?;
    let periodic_observation = periodic_airbox_observation(plan, &target, target_grid)?;
    let target_region_mask = vec![0u32; target_cells];
    let target_grid_certificate = FdmGridCertificateIR::new_with_masks(
        target.origin_m,
        target_grid,
        target.spacing_m,
        target_cost.cells,
        target_cost.estimated_bytes,
        None,
        &target_region_mask,
    )
    .map_err(|message| RunError {
        message: format!("GPU Airbox target grid certificate is invalid: {message}"),
    })?;

    let mut projected_m = vec![[0.0; 3]; target_cells];
    let mut source_offset = 0usize;
    for (layer_index, layer) in plan.layers.iter().enumerate() {
        let native_grid = layer.native_grid.map(|axis| axis as usize);
        let native_cells = native_grid.iter().try_fold(1usize, |count, axis| {
            count.checked_mul(*axis)
        }).ok_or_else(|| RunError {
            message: format!("GPU Airbox source grid for '{}' overflows usize", layer.layer_id),
        })?;
        let source_end = source_offset.checked_add(native_cells).ok_or_else(|| RunError {
            message: "GPU Airbox source layer offset overflows usize".into(),
        })?;
        let local_m = &layer.initial_magnetization;
        if layer.initial_magnetization.len() != native_cells {
            return Err(RunError {
                message: format!("GPU Airbox source layer '{}' M length differs from its native grid", layer.layer_id),
            });
        }
        if local_m.iter().flatten().any(|value| !value.is_finite()) {
            return Err(RunError {
                message: format!("GPU Airbox source layer '{}' magnetization contains nonfinite values", layer.layer_id),
            });
        }
        if layer.native_active_mask.as_ref().is_some_and(|mask| mask.len() != native_cells) {
            return Err(RunError {
                message: format!("GPU Airbox source layer '{}' active mask differs from its native grid", layer.layer_id),
            });
        }
        if layer.material.ms_field.as_ref().is_some_and(|field| {
            field.len() != native_cells || field.iter().any(|value| !value.is_finite() || *value <= 0.0)
        }) {
            return Err(RunError {
                message: format!("GPU Airbox source layer '{}' Ms field is invalid", layer.layer_id),
            });
        }
        if !layer.material.saturation_magnetisation.is_finite()
            || layer.material.saturation_magnetisation <= 0.0
        {
            return Err(RunError {
                message: format!("GPU Airbox source layer '{}' saturation magnetisation is invalid", layer.layer_id),
            });
        }
        let physical_m = local_m
            .iter()
            .enumerate()
            .map(|(index, magnetization)| {
                let ms = layer
                    .material
                    .ms_field
                    .as_ref()
                    .map(|field| field[index])
                    .unwrap_or(layer.material.saturation_magnetisation);
                [magnetization[0] * ms, magnetization[1] * ms, magnetization[2] * ms]
            })
            .collect::<Vec<_>>();
        if physical_m.iter().flatten().any(|value| !value.is_finite()) {
            return Err(RunError {
                message: format!("GPU Airbox source layer '{}' physical M contains nonfinite values", layer.layer_id),
            });
        }
        if let Some(periodic) = periodic_observation.as_ref() {
            embed_periodic_airbox_source(
                &mut projected_m,
                target.shape,
                native_grid,
                periodic.source_offsets[layer_index],
                &physical_m,
                layer.native_active_mask.as_deref(),
            );
            source_offset = source_end;
            continue;
        }
        let transfer = VolumeWeightedTransfer::new(
            native_grid,
            layer.native_cell_size,
            layer.native_origin,
            target.shape,
            target.spacing_m,
            target.origin_m,
            TransferBoundaryPolicy { periodic_axes: [false; 3] },
        ).map_err(|message| RunError {
            message: format!("GPU Airbox source transfer for '{}': {message}", layer.layer_id),
        })?;
        let layer_target_m = transfer
            .push_m(&physical_m, layer.native_active_mask.as_deref())
            .map_err(|message| RunError {
                message: format!("GPU Airbox source transfer for '{}': {message}", layer.layer_id),
            })?;
        if layer_target_m.len() != target_cells {
            return Err(RunError {
                message: format!("GPU Airbox source transfer for '{}' produced an invalid target length", layer.layer_id),
            });
        }
        for (sum, contribution) in projected_m.iter_mut().zip(layer_target_m) {
            for component in 0..3 {
                sum[component] += contribution[component];
            }
        }
        source_offset = source_end;
    }
    let expected_source_cells = plan.layers.iter().try_fold(0usize, |count, layer| {
        count.checked_add(layer.initial_magnetization.len())
    }).ok_or_else(|| RunError {
        message: "GPU Airbox source cell count overflows usize".into(),
    })?;
    if source_offset != expected_source_cells || projected_m.iter().flatten().any(|value| !value.is_finite()) {
        return Err(RunError {
            message: "GPU Airbox projected source M is incomplete or nonfinite".into(),
        });
    }

    let first_layer = plan.layers.first().ok_or_else(|| RunError {
        message: "GPU Airbox observation requires at least one source layer".into(),
    })?;
    let mut target_plan = single_layer_cuda_plan(plan, first_layer);
    target_plan.origin_m = target.origin_m;
    target_plan.grid.cells = target_grid;
    target_plan.grid_certificate = Some(target_grid_certificate);
    target_plan.cell_size = target.spacing_m;
    target_plan.region_mask = target_region_mask;
    target_plan.active_mask = None;
    target_plan.initial_magnetization = projected_m;
    target_plan.material = FdmMaterialIR {
        name: "airbox-observation".to_string(),
        saturation_magnetisation: 1.0,
        exchange_stiffness: 0.0,
        damping: 0.0,
        ..Default::default()
    };
    target_plan.enable_exchange = false;
    target_plan.enable_demag = true;
    target_plan.external_field = None;
    if let Some(periodic) = periodic_observation.as_ref() {
        target_plan.periodicity = plan.periodicity.clone();
        target_plan.resolved_periodic_images = Some(periodic.workspace.clone());
    }
    target_plan.boundary_correction = None;
    target_plan.boundary_phi_floor = None;
    target_plan.boundary_delta_min = None;
    target_plan.boundary_geometry = None;
    target_plan.interfacial_dmi = None;
    target_plan.rotated_interfacial_dmi = None;
    target_plan.bulk_dmi = None;
    target_plan.dind_field = None;
    target_plan.dbulk_field = None;
    target_plan.antenna_zeeman_masks.clear();
    target_plan.solved_antenna_drive_bases.clear();
    target_plan.field_drives.clear();
    target_plan.regional_field_drive_bases.clear();
    target_plan.temperature = None;
    target_plan.thermal_seed_config = None;
    target_plan.has_oersted_cylinder = false;
    target_plan.oersted_current = None;
    target_plan.oersted_radius = None;
    target_plan.oersted_center = None;
    target_plan.oersted_axis = None;
    target_plan.static_external_field_xyz = None;
    target_plan.oersted_field_xyz = None;
    target_plan.oersted_realization = None;

    let mut backend = if periodic_observation.is_some() {
        NativeFdmBackend::create_periodic_xy_observation(&target_plan)?
    } else {
        NativeFdmBackend::create_for_multilayer_grid(&target_plan)?
    };
    backend.refresh_observables()?;
    let field = backend.copy_h_demag(target_cells)?;
    let observation_device = backend.device_info().ok();
    let (demag_operator_kind, fft_backend) = match execution_engine {
        "cuda_native_multilayer_convolution" if periodic_observation.is_some() => {
            ("native_multilayer_periodic_xy_tensor_fft_newell", "cuFFT")
        }
        "cuda_native_multilayer_convolution" => {
            ("native_multilayer_tensor_fft_newell", "cuFFT")
        }
        "cuda_native_multilayer_single_grid" => ("tensor_fft_newell", "cuFFT"),
        "cuda_assisted_multilayer" => {
            let native_multilayer_demag = plan.mode == "three_d"
                && plan.planner_summary.resolved_mode == "three_d"
                && native_cuda_identity_descriptor_eligible(plan)?;
            if native_multilayer_demag {
                ("native_multilayer_tensor_fft_newell", "cuFFT")
            } else {
                ("multilayer_tensor_fft_newell", "rustfft")
            }
        }
        _ => unreachable!("execution engine was checked above"),
    };
    let build_identity = crate::artifacts::build_identity_json();
    let mut source_runtime_identity = serde_json::json!({
        "execution_engine": execution_engine,
        "precision": precision_name(plan.precision),
        "demag_operator_kind": demag_operator_kind,
        "fft_backend": fft_backend,
        "problem_source_hash": problem.problem_meta.source_hash,
        "run_status": "accepted_state",
        "build_identity": build_identity,
        "observation_execution_engine": "native_cuda_fdm_single_grid",
        "observation_precision": precision_name(plan.precision),
        "observation_source_projection": if periodic_observation.is_some() {
            "host_aligned_integer_embedding"
        } else {
            "host_volume_weighted_transfer"
        },
    });
    if let Some(device_name) = observation_device
        .as_ref()
        .map(|device| device.name.as_str())
        .filter(|name| !name.is_empty())
    {
        source_runtime_identity["device"] = serde_json::json!(device_name);
        source_runtime_identity["observation_device"] = serde_json::json!(device_name);
    }
    crate::fdm::cpu::airbox_observation::build_airbox_observation_artifacts(
        problem,
        plan,
        &target,
        &field,
        source_runtime_identity,
        periodic_observation.as_ref().map(|periodic| &periodic.workspace),
    )
    .map_err(|message| RunError { message })
}

fn accepted_multilayer_scalar_field(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    observables: &StateObservables,
    quantity: &str,
) -> Result<Vec<f64>, RunError> {
    let sample_count = observables.magnetization.len();
    if quantity == "frozen_spins" {
        let frozen = plan.frozen_spins.as_ref().ok_or_else(|| RunError {
            message: "accepted CUDA multilayer frozen_spins is unavailable".into(),
        })?;
        if frozen.frozen_mask.len() != sample_count {
            return Err(RunError {
                message: "accepted CUDA multilayer frozen_spins does not cover the M carrier".into(),
            });
        }
        return Ok(frozen
            .frozen_mask
            .iter()
            .map(|value| if *value { 1.0 } else { 0.0 })
            .collect());
    }

    let mut offset = 0usize;
    let mut values = Vec::with_capacity(sample_count);
    for (layer, context) in plan.layers.iter().zip(contexts) {
        let count = layer.initial_magnetization.len();
        let end = offset.checked_add(count).ok_or_else(|| RunError {
            message: "accepted CUDA multilayer scalar offset overflows usize".into(),
        })?;
        let m = observables.magnetization.get(offset..end).ok_or_else(|| RunError {
            message: "accepted CUDA multilayer scalar M is shorter than its layer map".into(),
        })?;
        let density = match quantity {
            "eden_mel" => context.problem.magnetoelastic_energy_density_from_vectors(m),
            "mat_ms" => (0..count).map(|i| context.problem.ms_at(i)).collect(),
            "mat_aex" => (0..count).map(|i| context.problem.a_at(i)).collect(),
            "mat_alpha" => (0..count).map(|i| context.problem.alpha_at(i)).collect(),
            "eden_ex" => {
                if plan.enable_exchange {
                    let h_ex = observables.exchange_field.get(offset..end).ok_or_else(|| RunError {
                        message: "accepted CUDA multilayer H_ex is shorter than its layer map".into(),
                    })?;
                    context.problem.exchange_energy_density_from_field(m, h_ex)
                } else {
                    vec![0.0; count]
                }
            }
            "eden_demag" => {
                if plan.enable_demag {
                    let h_demag = observables.demag_field.get(offset..end).ok_or_else(|| RunError {
                        message: "accepted CUDA multilayer H_demag is shorter than its layer map".into(),
                    })?;
                    context.problem.demag_energy_density_from_fields(m, h_demag)
                } else {
                    vec![0.0; count]
                }
            }
            "eden_ext" => {
                if plan.external_field.is_some() {
                    let h_ext = observables.external_field.get(offset..end).ok_or_else(|| RunError {
                        message: "accepted CUDA multilayer H_ext is shorter than its layer map".into(),
                    })?;
                    context.problem.external_energy_density_from_fields(m, h_ext)
                } else {
                    vec![0.0; count]
                }
            }
            "eden_ani" => context.problem.anisotropy_energy_density_from_vectors(m),
            "eden_dmi" => context.problem.dmi_energy_density_from_vectors(m),
            "eden_rotated_dmi" => {
                context.problem.rotated_interfacial_dmi_energy_density_from_vectors(m)
            }
            "eden_total" => {
                let mut total = vec![0.0; count];
                if plan.enable_exchange {
                    let h_ex = observables.exchange_field.get(offset..end).ok_or_else(|| RunError {
                        message: "accepted CUDA multilayer H_ex is shorter than its layer map".into(),
                    })?;
                    add_multilayer_energy_density(
                        &mut total,
                        context.problem.exchange_energy_density_from_field(m, h_ex),
                        quantity,
                    )?;
                }
                if plan.enable_demag {
                    let h_demag = observables.demag_field.get(offset..end).ok_or_else(|| RunError {
                        message: "accepted CUDA multilayer H_demag is shorter than its layer map".into(),
                    })?;
                    add_multilayer_energy_density(
                        &mut total,
                        context.problem.demag_energy_density_from_fields(m, h_demag),
                        quantity,
                    )?;
                }
                if plan.external_field.is_some() {
                    let h_ext = observables.external_field.get(offset..end).ok_or_else(|| RunError {
                        message: "accepted CUDA multilayer H_ext is shorter than its layer map".into(),
                    })?;
                    add_multilayer_energy_density(
                        &mut total,
                        context.problem.external_energy_density_from_fields(m, h_ext),
                        quantity,
                    )?;
                }
                add_multilayer_energy_density(
                    &mut total,
                    context.problem.anisotropy_energy_density_from_vectors(m),
                    quantity,
                )?;
                add_multilayer_energy_density(
                    &mut total,
                    context.problem.dmi_energy_density_from_vectors(m),
                    quantity,
                )?;
                if context.problem.terms.magnetoelastic.is_some() {
                    add_multilayer_energy_density(&mut total, context.problem.magnetoelastic_energy_density_from_vectors(m), quantity)?;
                }
                total
            }
            other => {
                return Err(RunError {
                    message: format!("accepted CUDA multilayer scalar '{other}' is unavailable"),
                });
            }
        };
        if density.len() != count {
            return Err(RunError {
                message: format!(
                    "accepted CUDA multilayer scalar '{quantity}' evaluator returned an invalid layer length"
                ),
            });
        }
        values.extend(density);
        offset = end;
    }
    if offset != sample_count {
        return Err(RunError {
            message: "accepted CUDA multilayer scalar map does not cover the complete M carrier".into(),
        });
    }
    if matches!(quantity, "eden_ex" | "eden_total") && !plan.interlayer_couplings.is_empty() {
        let mut start = 0;
        let mut views = Vec::with_capacity(contexts.len());
        for (layer, context) in plan.layers.iter().zip(contexts) {
            let end = start + layer.initial_magnetization.len();
            views.push(MtjLayerView {
                magnetization: &observables.magnetization[start..end],
                active_mask: context.problem.active_mask.as_deref(),
                ms_scalar: context.problem.material.saturation_magnetisation,
                ms_field: context.problem.ms_field.as_deref(),
                cell_volume_m3: context.problem.cell_size.volume(),
            });
            start = end;
        }
        let density = crate::fdm::cpu::multilayer_reference::interlayer_energy_density(
            &views, &plan.interlayer_couplings,
        );
        for (value, interface) in values.iter_mut().zip(density.iter().flatten()) {
            *value += interface;
        }
    }
    Ok(values)
}

fn add_multilayer_energy_density(
    total: &mut [f64],
    density: Vec<f64>,
    quantity: &str,
) -> Result<(), RunError> {
    if density.len() != total.len() {
        return Err(RunError {
            message: format!(
                "accepted CUDA multilayer energy-density term for '{quantity}' returned an invalid layer length"
            ),
        });
    }
    for (sum, value) in total.iter_mut().zip(density) {
        *sum += value;
    }
    Ok(())
}

fn build_multilayer_live_preview_fields(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    observables: &StateObservables,
    requested_quantities: &[&str],
    source_clock: Option<&StepStats>,
) -> Result<Vec<LivePreviewField>, RunError> {
    let sample_count = observables.magnetization.len();
    let grid_axis = u32::try_from(sample_count).map_err(|_| RunError {
        message: "CUDA multilayer live field carrier exceeds the supported u32 grid axis".into(),
    })?;
    let carrier_grid = [grid_axis, 1, 1];
    let active_mask = accepted_multilayer_active_mask(plan);
    let quantities = crate::quantities::active_fdm_multilayer_preview_quantities(
        plan,
        requested_quantities,
    );
    let mut fields = Vec::with_capacity(quantities.len());
    for id in quantities {
        let spec = crate::quantities::quantity_spec(id).ok_or_else(|| RunError {
            message: format!("CUDA multilayer live quantity '{id}' has no catalog entry"),
        })?;
        let values = match spec.shape {
            fullmag_quantities::QuantityShape::VectorField => {
                select_multilayer_preview_vector_field(plan, contexts, observables, id)?
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
            }
            fullmag_quantities::QuantityShape::SpatialScalar => {
                accepted_multilayer_scalar_field(plan, contexts, observables, id)?
            }
            _ => {
                return Err(RunError {
                    message: format!("CUDA multilayer live quantity '{id}' is not a spatial field"),
                });
            }
        };
        let expected = sample_count.checked_mul(spec.n_comp as usize).ok_or_else(|| RunError {
            message: format!("CUDA multilayer live quantity '{id}' length overflows usize"),
        })?;
        if values.len() != expected || values.iter().any(|value| !value.is_finite()) {
            return Err(RunError {
                message: format!(
                    "CUDA multilayer live quantity '{id}' is not a complete finite native-layer field"
                ),
            });
        }
        fields.push(LivePreviewField {
            config_revision: 0,
            source_step: source_clock.map_or(0, |clock| clock.step),
            source_time_seconds: source_clock.map(|clock| clock.time),
            source_revision: source_clock.map_or(0, |clock| clock.step),
            materialized_at_unix_ms: 0,
            materialization_wall_time_ns: 0,
            quantity: id.to_string(),
            unit: crate::quantities::quantity_unit(id).to_string(),
            spatial_kind: "fdm_multilayer".into(),
            quantity_domain: crate::quantities::quantity_spatial_domain(id).into(),
            preview_grid: carrier_grid,
            original_grid: carrier_grid,
            vector_field_values: values,
            x_chosen_size: 0,
            y_chosen_size: 0,
            applied_x_chosen_size: 0,
            applied_y_chosen_size: 0,
            applied_layer_stride: 1,
            auto_downscaled: false,
            auto_downscale_message: None,
            active_mask: active_mask.clone(),
        });
    }
    Ok(fields)
}

fn select_multilayer_preview_vector_field(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    observables: &StateObservables,
    quantity: &str,
) -> Result<Vec<[f64; 3]>, RunError> {
    if !matches!(quantity, "H_ani_cubic" | "H_dmi_bulk") {
        return crate::fdm::artifacts::select_state_observable_field(observables, quantity, false);
    }

    // The native multilayer payload exposes total H_eff and its native terms,
    // but not these two separate catalog components. Derive only those local
    // components from the exact accepted M and layer material; this does not
    // replace native H_demag/H_eff or the source execution engine.
    let mut output = Vec::with_capacity(observables.magnetization.len());
    let mut offset = 0usize;
    for (layer, context) in plan.layers.iter().zip(contexts) {
        let end = offset.checked_add(layer.initial_magnetization.len()).ok_or_else(|| RunError {
            message: format!("CUDA multilayer '{quantity}' layer offset overflows usize"),
        })?;
        let magnetization = observables
            .magnetization
            .get(offset..end)
            .ok_or_else(|| RunError {
                message: format!("CUDA multilayer '{quantity}' M carrier is shorter than its layer map"),
            })?;
        let field = match quantity {
            "H_ani_cubic" => context.problem.anisotropy_field_components(magnetization).1,
            "H_dmi_bulk" => context.problem.bulk_dmi_field(magnetization),
            _ => unreachable!(),
        };
        if field.len() != magnetization.len() {
            return Err(RunError {
                message: format!("CUDA multilayer '{quantity}' evaluator returned an invalid layer length"),
            });
        }
        output.extend(field);
        offset = end;
    }
    if offset != observables.magnetization.len() {
        return Err(RunError {
            message: format!("CUDA multilayer '{quantity}' layer map does not cover the full M carrier"),
        });
    }
    Ok(output)
}

fn make_multilayer_live_step_update(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    observables: Option<&StateObservables>,
    stats: &StepStats,
    grid: [u32; 3],
    layout: Option<&serde_json::Value>,
    field_every_n: u64,
    requested_quantities: &[&str],
    fields_due: bool,
    terminal: bool,
    magnetization_override: Option<&[[f64; 3]]>,
    source_error: Option<&str>,
) -> StepUpdate {
    // Live (non-terminal) generations carry only the demanded quantities.
    let demanded_quantities;
    let requested_quantities = if terminal {
        requested_quantities
    } else {
        demanded_quantities =
            crate::live_demand::retain_demanded_live_quantities(requested_quantities.to_vec());
        demanded_quantities.as_slice()
    };
    let publish_magnetization = fields_due || terminal;
    let publish_full_catalog = terminal || (field_every_n == 1 && fields_due);
    let mut update_stats = stats.clone();
    let magnetization = if publish_magnetization {
        observables
            .map(|observables| flatten_vectors(&observables.magnetization))
            .or_else(|| magnetization_override.map(flatten_vectors))
    } else {
        None
    };
    let magnetization_carrier = if magnetization.is_some() {
        crate::types::fdm_multilayer_live_magnetization_carrier(layout, &update_stats)
    } else {
        None
    };
    let cached_preview_fields = if publish_full_catalog {
        let materialization = match (observables, magnetization_carrier.is_some()) {
            (Some(observables), true) => build_multilayer_live_preview_fields(
                plan,
                contexts,
                observables,
                requested_quantities,
                Some(&update_stats),
            ),
            (None, _) => Err(RunError {
                message: source_error
                    .unwrap_or("CUDA multilayer live field capture is missing its source observables")
                    .to_string(),
            }),
            (_, false) => Err(RunError {
                message: "CUDA multilayer live field capture has no valid native-layer layout carrier".into(),
            }),
        };
        let active_quantities = crate::quantities::active_fdm_multilayer_preview_quantities(
            plan,
            requested_quantities,
        );
        match materialization {
            Ok(fields) => {
                let statuses = fields
                    .iter()
                    .map(|field| crate::types::LiveFieldMaterializationStatus {
                        quantity: field.quantity.clone(),
                        source_step: update_stats.step,
                        request_revision: update_stats.step,
                        state: crate::types::LiveFieldMaterializationState::Complete,
                        error: None,
                    })
                    .collect();
                merge_multilayer_live_field_statuses(&mut update_stats, statuses);
                Some(fields)
            }
            Err(error) => {
                eprintln!(
                    "[fullmag-runner] CUDA multilayer live observation: {}",
                    error.message
                );
                let statuses = active_quantities
                    .into_iter()
                    .map(|quantity| crate::types::LiveFieldMaterializationStatus {
                        quantity: quantity.into(),
                        source_step: update_stats.step,
                        request_revision: update_stats.step,
                        state: crate::types::LiveFieldMaterializationState::Error,
                        error: Some(error.message.clone()),
                    })
                    .collect();
                merge_multilayer_live_field_statuses(&mut update_stats, statuses);
                None
            }
        }
    } else {
        None
    };
    StepUpdate {
        coupled_checkpoint: None,
        stats: update_stats,
        grid,
        fem_mesh_generation_id: None,
        magnetization,
        preview_field: None,
        cached_preview_fields,
        hysteresis_field_m_t: None,
        hysteresis_point_index: None,
        hysteresis_settle_step_index: None,
        hysteresis_settle_step_kind: None,
        hysteresis_settle_step_method: None,
        scalar_row_due: terminal,
        terminal_field_snapshot: terminal,
        finished: false,
        magnetization_carrier,
    }
}

fn emit_multilayer_terminal_step_updates(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    observables: Option<&StateObservables>,
    stats: &StepStats,
    grid: [u32; 3],
    layout: Option<&serde_json::Value>,
    field_every_n: u64,
    magnetization_override: Option<&[[f64; 3]]>,
    source_error: Option<&str>,
    on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
) {
    let catalog_quantities = crate::quantities::field_materialization_quantity_ids();
    let active_quantities = crate::quantities::active_fdm_multilayer_preview_quantities(
        plan,
        &catalog_quantities,
    );
    if active_quantities.is_empty() {
        let update = make_multilayer_live_step_update(
            plan,
            contexts,
            observables,
            stats,
            grid,
            layout,
            field_every_n,
            &[],
            false,
            true,
            magnetization_override,
            source_error,
        );
        let _ = on_step(update);
        return;
    }
    for quantity in active_quantities {
        let update = make_multilayer_live_step_update(
            plan,
            contexts,
            observables,
            stats,
            grid,
            layout,
            field_every_n,
            &[quantity],
            false,
            true,
            magnetization_override,
            source_error,
        );
        let _ = on_step(update);
    }
}

fn merge_multilayer_live_field_statuses(
    stats: &mut StepStats,
    refreshed: Vec<crate::types::LiveFieldMaterializationStatus>,
) {
    let refreshed_quantities = refreshed
        .iter()
        .map(|status| status.quantity.clone())
        .collect::<std::collections::HashSet<_>>();
    stats
        .field_materialization_states
        .retain(|status| !refreshed_quantities.contains(&status.quantity));
    stats.field_materialization_states.extend(refreshed);
}

fn accepted_multilayer_active_mask(plan: &FdmMultilayerPlanIR) -> Option<Vec<bool>> {
    let has_mask = plan.layers.iter().any(|layer| layer.native_active_mask.is_some());
    has_mask.then(|| {
        let mut mask = Vec::new();
        for layer in &plan.layers {
            if let Some(layer_mask) = layer.native_active_mask.as_deref() {
                mask.extend_from_slice(layer_mask);
            } else {
                mask.extend(std::iter::repeat(true).take(layer.initial_magnetization.len()));
            }
        }
        mask
    })
}

fn canonical_snapshot_effective_field(
    native_h_eff: &[[f64; 3]],
    terms: &[&[[f64; 3]]],
    precision: ExecutionPrecision,
    layer_id: &str,
) -> Result<Vec<[f64; 3]>, RunError> {
    if terms.iter().any(|term| term.len() != native_h_eff.len()) {
        return Err(RunError {
            message: format!(
                "native multilayer snapshot for '{layer_id}' has inconsistent effective-field lengths"
            ),
        });
    }
    let rel_tol = match precision {
        ExecutionPrecision::Double => 64.0 * f64::EPSILON,
        ExecutionPrecision::Single => 64.0 * f64::from(f32::EPSILON),
    };
    native_h_eff
        .iter()
        .enumerate()
        .map(|(index, native)| {
            let mut canonical = [0.0; 3];
            for component in 0..3 {
                canonical[component] = terms
                    .iter()
                    .map(|term| term[index][component])
                    .sum::<f64>();
                let scale = terms
                    .iter()
                    .map(|term| term[index][component].abs())
                    .sum::<f64>()
                    .max(native[component].abs())
                    .max(1.0);
                let tolerance = rel_tol * scale;
                if !canonical[component].is_finite()
                    || !native[component].is_finite()
                    || (native[component] - canonical[component]).abs() > tolerance
                {
                    return Err(RunError {
                        message: format!(
                            "native multilayer snapshot H_eff mismatch for '{layer_id}' at cell {index}, component {component}: native={}, canonical_sum={}, tolerance={tolerance}",
                            native[component], canonical[component]
                        ),
                    });
                }
            }
            Ok(canonical)
        })
        .collect()
}

fn assisted_multilayer_provenance(
    plan: &FdmMultilayerPlanIR,
    device_info: Option<DeviceInfo>,
    native_demag_enabled: bool,
    transfer_counters: CudaTransferCounters,
    stage_telemetry: Option<FdmMultilayerStageTelemetry>,
) -> Result<ExecutionProvenance, RunError> {
    let timestep_policy = crate::resolve_timestep_policy(
        Some(plan.integrator),
        plan.fixed_timestep,
        None,
        crate::types::TimestepExecutionLane::fdm_cuda(plan.precision),
    )?;
    let fdm_fft_execution = if native_demag_enabled {
        crate::fdm::resolve_cuda_fft_execution_for_demag(plan.enable_demag, plan.fft.as_ref())?
    } else {
        crate::fdm::cpu::reference::resolve_cpu_fft_execution_for_demag(
            plan.enable_demag,
            plan.fft.as_ref(),
        )?
    };
    Ok(ExecutionProvenance {
        charge_transport: None,
        execution_engine: "cuda_assisted_multilayer".to_string(),
        precision: precision_name(plan.precision).to_string(),
        fdm_fft_execution,
        demag_operator_kind: if plan.enable_demag {
            Some(
                if native_demag_enabled {
                    "native_multilayer_tensor_fft_newell"
                } else {
                    "multilayer_tensor_fft_newell"
                }
                .to_string(),
            )
        } else {
            None
        },
        fft_backend: if plan.enable_demag {
            Some(
                if native_demag_enabled {
                    "cuFFT"
                } else {
                    "rustfft"
                }
                .to_string(),
            )
        } else {
            None
        },
        device_name: device_info.as_ref().map(|info| info.name.clone()),
        compute_capability: device_info
            .as_ref()
            .map(|info| info.compute_capability.clone()),
        cuda_driver_version: device_info.as_ref().map(|info| info.driver_version),
        cuda_runtime_version: device_info.as_ref().map(|info| info.runtime_version),
        timestep_policy: Some(timestep_policy),
        fdm_multilayer_transfer_telemetry: Some(transfer_counters.assisted_telemetry()),
        fdm_multilayer_stage_telemetry: stage_telemetry,
        ..Default::default()
    })
}

fn assisted_transfer_counters(
    gpu_contexts: &[LayerGpuContext],
    native_demag: Option<&NativeMultilayerDemagOperator>,
) -> CudaTransferCounters {
    let mut counters = CudaTransferCounters::default();
    for context in gpu_contexts {
        counters.merge(context.transfer_counters);
    }
    if let Some(native_demag) = native_demag {
        counters.merge(native_demag.transfer_counters);
    }
    counters
}

fn build_native_stacked_cuda_plan(
    plan: &FdmMultilayerPlanIR,
) -> Result<Option<NativeStackedCudaPlan>, RunError> {
    crate::fdm::reject_adaptive_multilayer_plan(plan)?;
    if plan.planner_summary.requested_strategy == "multilayer_convolution" {
        return Ok(None);
    }
    if plan.mode != "three_d" || plan.planner_summary.resolved_mode != "three_d" {
        return Ok(None);
    }
    if !native_cuda_identity_descriptor_eligible(plan)? {
        return Ok(None);
    }
    if !fullmag_plan::fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi(
        &plan.layers,
        plan_has_nonzero_body_local_dmi(plan),
    ) {
        return Ok(None);
    }
    let Some(first_layer) = plan.layers.first() else {
        return Ok(None);
    };

    let stacked_rotated_interfacial_dmi =
        effective_rotated_interfacial_dmi(plan, first_layer);
    if plan.layers.iter().skip(1).any(|layer| {
        effective_rotated_interfacial_dmi(plan, layer)
            != stacked_rotated_interfacial_dmi
    }) {
        return Ok(None);
    }

    let reference_material = &first_layer.material;
    let reference_cell_size = first_layer.native_cell_size;
    if plan.layers.iter().any(|layer| {
        layer.material != *reference_material || layer.native_cell_size != reference_cell_size
    }) {
        return Ok(None);
    }
    let (layer_contexts, _) = build_contexts_and_states(plan, false)?;

    let mut min_origin = first_layer.native_origin;
    let mut max_extent = [
        first_layer.native_origin[0] + first_layer.native_grid[0] as f64 * reference_cell_size[0],
        first_layer.native_origin[1] + first_layer.native_grid[1] as f64 * reference_cell_size[1],
        first_layer.native_origin[2] + first_layer.native_grid[2] as f64 * reference_cell_size[2],
    ];
    for layer in plan.layers.iter().skip(1) {
        for axis in 0..3 {
            min_origin[axis] = min_origin[axis].min(layer.native_origin[axis]);
            max_extent[axis] = max_extent[axis].max(
                layer.native_origin[axis]
                    + layer.native_grid[axis] as f64 * reference_cell_size[axis],
            );
        }
    }

    let mut global_grid = [0u32; 3];
    for axis in 0..3 {
        let cells = (max_extent[axis] - min_origin[axis]) / reference_cell_size[axis];
        let rounded = cells.round();
        if (cells - rounded).abs() > 1e-6 || rounded < 1.0 {
            return Ok(None);
        }
        global_grid[axis] = rounded as u32;
    }

    let global_grid_usize = [
        global_grid[0] as usize,
        global_grid[1] as usize,
        global_grid[2] as usize,
    ];
    let global_grid_cost = fullmag_plan::checked_fdm_grid_cost(
        global_grid,
        fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
    )
    .map_err(|error| RunError {
        message: format!("native stacked global grid budget rejected before allocation: {error}"),
    })?;
    let total_cells = usize::try_from(global_grid_cost.cells).map_err(|_| RunError {
        message: format!(
            "native stacked global grid cell count {} is not addressable",
            global_grid_cost.cells
        ),
    })?;
    let frozen_plan = if let Some(frozen) = plan.frozen_spins.as_ref() {
        frozen.validate_intrinsic().map_err(|message| RunError {
            message: format!(
                "native stacked Frozen Spins plan is intrinsically invalid before materialization: {message}"
            ),
        })?;
        let expected_len = plan
            .layers
            .iter()
            .map(|layer| layer.initial_magnetization.len())
            .try_fold(0usize, usize::checked_add)
            .ok_or_else(|| RunError {
                message: "native stacked Frozen Spins local mask length overflows usize"
                    .to_string(),
            })?;
        if frozen.frozen_mask.len() != expected_len {
            return Err(RunError {
                message: format!(
                    "native stacked Frozen Spins mask has {} entries, expected {expected_len} in native-layer order",
                    frozen.frozen_mask.len()
                ),
            });
        }
        Some(frozen)
    } else {
        None
    };
    let mut active_mask = vec![false; total_cells];
    let mut region_mask = vec![0u32; total_cells];
    let mut initial_magnetization = vec![[0.0, 0.0, 0.0]; total_cells];
    let mut global_frozen_mask = vec![false; total_cells];
    let mut frozen_local_offset = 0usize;
    let mut layers = Vec::with_capacity(plan.layers.len());

    for (layer_index, layer) in plan.layers.iter().enumerate() {
        let native_grid = [
            layer.native_grid[0] as usize,
            layer.native_grid[1] as usize,
            layer.native_grid[2] as usize,
        ];
        let mut offset = [0usize; 3];
        for axis in 0..3 {
            let offset_cells =
                (layer.native_origin[axis] - min_origin[axis]) / reference_cell_size[axis];
            let rounded = offset_cells.round();
            if (offset_cells - rounded).abs() > 1e-6 || rounded < 0.0 {
                return Ok(None);
            }
            offset[axis] = rounded as usize;
        }

        for z in 0..native_grid[2] {
            for y in 0..native_grid[1] {
                for x in 0..native_grid[0] {
                    let local_index = z * native_grid[1] * native_grid[0] + y * native_grid[0] + x;
                    let is_active = layer
                        .native_active_mask
                        .as_ref()
                        .map_or(true, |mask| mask[local_index]);
                    let is_frozen = frozen_plan.is_some_and(|frozen| {
                        frozen.frozen_mask[frozen_local_offset + local_index]
                    });
                    if is_frozen && !is_active {
                        return Err(RunError {
                            message: format!(
                                "native stacked Frozen Spins mask selects inactive local cell {local_index} in layer '{}'",
                                layer.layer_id
                            ),
                        });
                    }
                    if !is_active {
                        continue;
                    }

                    let gx = offset[0] + x;
                    let gy = offset[1] + y;
                    let gz = offset[2] + z;
                    if gx >= global_grid_usize[0]
                        || gy >= global_grid_usize[1]
                        || gz >= global_grid_usize[2]
                    {
                        return Ok(None);
                    }
                    let global_index = gz * global_grid_usize[1] * global_grid_usize[0]
                        + gy * global_grid_usize[0]
                        + gx;
                    if active_mask[global_index] {
                        return Err(RunError {
                            message: format!(
                                "native single-grid multilayer CUDA fast path encountered overlapping active cells between bodies near global cell ({gx}, {gy}, {gz})"
                            ),
                        });
                    }
                    active_mask[global_index] = true;
                    global_frozen_mask[global_index] = is_frozen;
                    region_mask[global_index] = (layer_index + 1) as u32;
                    initial_magnetization[global_index] = layer.initial_magnetization[local_index];
                }
            }
        }

        frozen_local_offset = frozen_local_offset
            .checked_add(layer.initial_magnetization.len())
            .ok_or_else(|| RunError {
                message: "native stacked Frozen Spins local offset overflows usize".to_string(),
            })?;

        layers.push(NativeStackedLayer {
            magnet_name: layer.magnet_name.clone(),
            native_grid,
            offset,
            context: layer_contexts[layer_index].clone(),
        });
    }

    if let Some(frozen) = frozen_plan {
        if frozen_local_offset != frozen.frozen_mask.len() {
            return Err(RunError {
                message: format!(
                    "native stacked Frozen Spins local offset {} differs from mask length {}",
                    frozen_local_offset,
                    frozen.frozen_mask.len()
                ),
            });
        }
    }

    let active_cells = active_mask.iter().filter(|active| **active).count() as u64;
    let global_region_legend = plan
        .layers
        .iter()
        .enumerate()
        .map(|(index, layer)| FdmRegionLegendEntryIR {
            numeric_id: (index + 1) as u32,
            object_id: layer.object_id.clone(),
            region_id: format!("native_stacked:{}", layer.layer_id),
            priority: index as i32,
        })
        .collect::<Vec<_>>();
    let global_grid_certificate = FdmGridCertificateIR::new_with_topology_tokens(
        min_origin,
        global_grid,
        reference_cell_size,
        active_cells,
        global_grid_cost.estimated_bytes,
        Some(&active_mask),
        &region_mask,
    )
    .map_err(|message| RunError {
        message: format!(
            "native stacked global grid certificate construction failed before CUDA allocation: {message}"
        ),
    })?
    .with_region_legend(global_region_legend);
    let mapped_frozen_spins = frozen_plan.map(|frozen| {
        let frozen_dof_count = global_frozen_mask
            .iter()
            .filter(|is_frozen| **is_frozen)
            .count() as u64;
        let free_dof_count = active_cells.saturating_sub(frozen_dof_count);
        let mask_sha256 = frozen_mask_sha256(&global_frozen_mask);
        let reference_sha256 = frozen_reference_sha256(&global_frozen_mask, &initial_magnetization);
        let inactive_candidate_dof_count = (total_cells as u64).saturating_sub(active_cells);
        let mut certificate = frozen.certificate.clone();
        certificate.raw_candidate_dof_count = frozen_dof_count + inactive_candidate_dof_count;
        certificate.inactive_candidate_dof_count = inactive_candidate_dof_count;
        certificate.active_dof_count = active_cells;
        certificate.frozen_dof_count = frozen_dof_count;
        certificate.free_dof_count = free_dof_count;
        certificate.grid_or_mesh_fingerprint = global_grid_certificate.grid_fingerprint.clone();
        certificate.mask_sha256 = mask_sha256.clone();
        certificate.resolved_reference_sha256 = reference_sha256;
        certificate
            .warnings
            .push("mapped_to_native_stacked_global_grid".to_string());
        ResolvedFrozenSpinsPlanIR {
            schema_version: frozen.schema_version.clone(),
            constraint_ids: frozen.constraint_ids.clone(),
            frozen_mask: global_frozen_mask.clone(),
            active_dof_count: active_cells,
            frozen_dof_count,
            free_dof_count,
            mask_sha256,
            grid_or_mesh_fingerprint: global_grid_certificate.grid_fingerprint.clone(),
            source_state_revision: frozen.source_state_revision,
            all_active_dofs_frozen: active_cells > 0 && free_dof_count == 0,
            certificate,
        }
    });

    Ok(Some(NativeStackedCudaPlan {
        combined_plan: FdmPlanIR {
            origin_m: min_origin,
            grid: GridDimensions { cells: global_grid },
            cell_size: reference_cell_size,
            grid_certificate: Some(global_grid_certificate),
            region_mask,
            active_mask: Some(active_mask),
            spin_transport_plans: Vec::new(),
            fdm_gpu_charge_transports: Vec::new(),
            initial_magnetization,
            frozen_spins: mapped_frozen_spins,
            material: reference_material.clone(),
            enable_exchange: plan.enable_exchange,
            enable_demag: plan.enable_demag,
            fft: plan.fft.clone(),
            external_field: plan.external_field,
            antenna_zeeman_masks: Vec::new(),
            solved_antenna_drive_bases: Vec::new(),
            field_drives: Vec::new(),
            regional_field_drive_bases: Vec::new(),
            mask_field_term_bases: Vec::new(),
            time_stage: Default::default(),
            gyromagnetic_ratio: plan.gyromagnetic_ratio,
            precision: plan.precision,
            precision_policy: plan.precision_policy.clone(),
            exchange_bc: plan.exchange_bc,
            periodicity: plan.periodicity.clone(),
            resolved_periodic_images: plan.resolved_periodic_images.clone(),
            integrator: Some(plan.integrator),
            projection_policy: None,
            fixed_timestep: plan.fixed_timestep,
            adaptive_timestep: None,
            field_refresh: plan.field_refresh.clone(),
            relaxation: plan.relaxation.clone(),
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            boundary_geometry: None,
            zhang_li_formula_version: None,
            zhang_li_operator_version: None,
            zhang_li_target: None,
            zhang_li_lande_g: None,
            inter_region_exchange: Vec::new(),
            region_owner: body_region_owners(plan.layers.len()),
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            stt_thickness: None,
            stt_fixed_layer_position: None,
            slonczewski_formula_version: None,
            slonczewski_stack_normal: None,
            slonczewski_target: None,
            slonczewski_active_mask: None,
            slonczewski_time_expression: None,
            sot_current_density: None,
            sot_xi_dl: None,
            sot_xi_fl: None,
            sot_sigma: None,
            sot_thickness: None,
            sot_formula_version: None,
            sot_target: None,
            sot_active_mask: None,
            sot_envelope: None,
            sot_drive: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            temperature: None,
            thermal_seed_config: None,
            interfacial_dmi: plan.interfacial_dmi,
            dmi_interface_normal: plan.dmi_interface_normal,
            rotated_interfacial_dmi: stacked_rotated_interfacial_dmi,
            bulk_dmi: plan.bulk_dmi,
            dind_field: None,
            dbulk_field: None,
            mel_b1: None,
            mel_b2: None,
            mel_uniform_strain: None,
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
            elastodynamics: None,
            voronoi_realizations: Vec::new(),
            allow_zero_ms: false,
            llb: None,
            vdw_exchange_monotonicity: None,
        },
        layers,
        global_grid,
    }))
}

fn execute_native_stacked_cuda_multilayer(
    plan: &FdmMultilayerPlanIR,
    native: &NativeStackedCudaPlan,
    until_seconds: f64,
    outputs: &[OutputIR],
    mut live: Option<(&[u32; 3], crate::LiveFieldCadence, Option<&serde_json::Value>, &mut dyn FnMut(StepUpdate) -> StepAction)>,
    artifact_writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    if plan_has_thermal_noise(plan) {
        return Err(RunError {
            message: "fdm_cuda_multilayer_thermal_lane_unqualified: thermal multilayer noise is supported only on the FP64 device-resident v2 Heun lane".to_string(),
        });
    }
    crate::fdm::reject_adaptive_multilayer_plan(plan)?;
    let mut backend = NativeFdmBackend::create_for_multilayer_grid(&native.combined_plan)?;
    let preview_contexts = native
        .layers
        .iter()
        .map(|layer| layer.context.clone())
        .collect::<Vec<_>>();
    let device_info = backend.device_info().ok();
    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
    let mut steps: Vec<StepStats> = Vec::new();
    let timestep_policy = crate::resolve_timestep_policy(
        native.combined_plan.integrator,
        native.combined_plan.fixed_timestep,
        native.combined_plan.adaptive_timestep.as_ref(),
        crate::types::TimestepExecutionLane::fdm_cuda(native.combined_plan.precision),
    )?;
    let fdm_fft_execution = crate::fdm::resolve_cuda_fft_execution_for_demag(
        native.combined_plan.enable_demag,
        native.combined_plan.fft.as_ref(),
    )?;
    let provenance = ExecutionProvenance {
        execution_engine: "cuda_native_multilayer_single_grid".to_string(),
        precision: precision_name(native.combined_plan.precision).to_string(),
        fdm_fft_execution,
        demag_operator_kind: crate::fdm::gpu::cuda::native::single_grid_demag_operator_kind(
            &native.combined_plan,
        )?,
        fft_backend: if native.combined_plan.enable_demag {
            Some("cuFFT".to_string())
        } else {
            None
        },
        device_name: device_info.as_ref().map(|info| info.name.clone()),
        compute_capability: device_info
            .as_ref()
            .map(|info| info.compute_capability.clone()),
        cuda_driver_version: device_info.as_ref().map(|info| info.driver_version),
        cuda_runtime_version: device_info.as_ref().map(|info| info.runtime_version),
        timestep_policy: Some(timestep_policy.clone()),
        ..Default::default()
    };
    let mut artifacts = if let Some(writer) = artifact_writer {
        ArtifactRecorder::streaming(provenance.clone(), writer)
    } else {
        ArtifactRecorder::in_memory(provenance.clone())
    };
    let mut scalar_schedules = collect_scalar_schedules(outputs)?;
    let mut field_schedules = collect_field_schedules(outputs)?;
    let default_scalar_trace = scalar_schedules.is_empty();
    let mut dt = timestep_policy.initial_dt();
    let initial_magnetization = flatten_layers(
        &plan
            .layers
            .iter()
            .map(|layer| layer.initial_magnetization.clone())
            .collect::<Vec<_>>(),
    );

    let magnet_names: Vec<&str> = native
        .layers
        .iter()
        .map(|layer| layer.magnet_name.as_str())
        .collect();
    let initial_field_output_due = field_schedules
        .iter()
        .any(|schedule| is_due(0.0, schedule.next_time));
    let (initial_stats, mut latest_observables) = if initial_field_output_due {
        let initial_observables = observe_native_stacked_cuda(&backend, native)?;
        let initial_stats = make_step_stats(0, 0.0, 0.0, 0, &initial_observables);
        record_due_fields(
            &initial_observables,
            0,
            0.0,
            0.0,
            &mut field_schedules,
            &mut artifacts,
        )?;
        (initial_stats, Some((0u64, 0.0f64, initial_observables)))
    } else {
        let layer_scalars = backend.snapshot_multilayer_scalars(native.layers.len())?;
        let initial_stats = make_step_stats_from_gpu_layer_scalars(
            0,
            0.0,
            0.0,
            0,
            None,
            &magnet_names,
            &layer_scalars,
            true,
        );
        (initial_stats, None)
    };
    if default_scalar_trace {
        artifacts.record_scalar(&initial_stats)?;
        steps.push(initial_stats.clone());
    }

    let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();
    let mut current_time = 0.0;
    let mut latest_native_stats: Option<StepStats> = None;
    let mut latest_scalar_stats: Option<StepStats> = Some(initial_stats);
    let mut cancelled = false;
    let mut paused = false;
    while current_time < until_seconds {
        let dt_step = dt.min(until_seconds - current_time);
        let native_stats = backend.step(dt_step)?;
        current_time = native_stats.time;
        if let Some(next) = native_stats.dt_suggested {
            dt = next;
        }
        let field_output_due = field_schedules
            .iter()
            .any(|schedule| is_due(native_stats.time, schedule.next_time));
        // Admit once per accepted step; the live block below reuses it.
        let live_snapshot_due = live.as_mut().is_some_and(|(_, field_cadence, _, _)| {
            field_cadence.multilayer_field_due_at(native_stats.step, Some(native_stats.time))
        });
        let full_field_snapshot_due = field_output_due || live_snapshot_due;
        let scalar_due = default_scalar_trace
            || scalar_schedules
                .iter()
                .any(|schedule| is_due(native_stats.time, schedule.next_time))
            || plan.relaxation.is_some()
            || live.is_some();
        let mut live_observation_error = None;
        let observables = if full_field_snapshot_due {
            match observe_native_stacked_cuda(&backend, native) {
                Ok(observables) => Some(observables),
                Err(error) if !field_output_due => {
                    eprintln!(
                        "[fullmag-runner] CUDA native-stacked optional live observation: {}",
                        error.message
                    );
                    live_observation_error = Some(error.message);
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        let stats = if let Some(observables) = observables.as_ref() {
            make_native_stacked_step_stats(&native_stats, observables)
        } else if scalar_due {
            let layer_scalars = backend.snapshot_multilayer_scalars(native.layers.len())?;
            make_step_stats_from_gpu_layer_scalars(
                native_stats.step,
                native_stats.time,
                native_stats.dt,
                native_stats.wall_time_ns,
                native_stats.dt_suggested,
                &magnet_names,
                &layer_scalars,
                true,
            )
        } else {
            native_stats.clone()
        };

        if default_scalar_trace
            || scalar_schedules
                .iter()
                .any(|schedule| is_due(stats.time, schedule.next_time))
        {
            artifacts.record_scalar(&stats)?;
            steps.push(stats.clone());
            advance_due_schedules(&mut scalar_schedules, stats.time);
        }

        if let Some(observables) = observables.as_ref() {
            record_due_fields(
                observables,
                stats.step,
                stats.time,
                stats.dt,
                &mut field_schedules,
                &mut artifacts,
            )?;
        }
        if let Some((_, field_cadence, layout, on_step)) = live.as_mut() {
            let fields_due = live_snapshot_due;
            let magnetization_override = if observables.is_none() && fields_due {
                match copy_native_stacked_m(&backend, native) {
                    Ok(magnetization) => Some(magnetization),
                    Err(error) => {
                        live_observation_error = Some(match live_observation_error.take() {
                            Some(previous) => {
                                format!("{previous}; exact M copy failed: {}", error.message)
                            }
                            None => format!("exact M copy failed: {}", error.message),
                        });
                        None
                    }
                }
            } else {
                None
            };
            let update = make_multilayer_live_step_update(
                plan,
                &preview_contexts,
                observables.as_ref(),
                &stats,
                native.global_grid,
                *layout,
                field_cadence.every_n(),
                &crate::quantities::field_materialization_quantity_ids(),
                fields_due,
                false,
                magnetization_override.as_deref(),
                live_observation_error.as_deref(),
            );
            match on_step(update) {
                StepAction::Continue => {}
                StepAction::Stop => {
                    cancelled = true;
                }
                StepAction::Pause => {
                    paused = true;
                }
            }
        }

        let has_scalars = observables.is_some() || scalar_due;
        if let Some(observables) = observables {
            latest_observables = Some((stats.step, stats.time, observables));
        }
        latest_native_stats = Some(native_stats);
        if cancelled || paused {
            if has_scalars {
                latest_scalar_stats = Some(stats);
            }
            break;
        }

        let energy_plateau_range = energy_plateau.record(stats.e_total);
        let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
            stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                || torque_confirmation.observe_stats(
                    control,
                    &stats,
                    energy_plateau_range,
                    plan.gyromagnetic_ratio,
                    native.combined_plan.material.damping,
                    pure_damping_relax,
                )
        });
        if has_scalars {
            latest_scalar_stats = Some(stats);
        }
        if stop_for_relaxation {
            break;
        }
    }

    let final_native_stats = latest_native_stats.unwrap_or_default();
    let terminal_step = final_native_stats.step;
    let terminal_time = final_native_stats.time;
    let final_field_output_due = field_schedules.iter().any(|schedule| {
        !schedule
            .last_sampled_time
            .is_some_and(|time| same_time(time, terminal_time))
    });
    let need_terminal_observables = final_field_output_due || live.is_some();
    let mut terminal_observation_error = None;
    let final_observables = if need_terminal_observables {
        match latest_observables {
            Some((step, time, observables))
                if step == terminal_step && same_time(time, terminal_time) =>
            {
                Some(observables)
            }
            _ => match observe_native_stacked_cuda(&backend, native) {
                Ok(observables) => Some(observables),
                Err(error) if !final_field_output_due => {
                    eprintln!(
                        "[fullmag-runner] CUDA native-stacked terminal observation unavailable: {}",
                        error.message
                    );
                    terminal_observation_error = Some(error.message);
                    None
                }
                Err(error) => return Err(error),
            },
        }
    } else {
        None
    };
    let final_stats = if let Some(observables) = final_observables.as_ref() {
        make_native_stacked_step_stats(&final_native_stats, observables)
    } else if let Some(cached) = latest_scalar_stats.as_ref().filter(|cached| {
        cached.step == terminal_step && same_time(cached.time, terminal_time)
    }) {
        cached.clone()
    } else {
        let layer_scalars = backend.snapshot_multilayer_scalars(native.layers.len())?;
        make_step_stats_from_gpu_layer_scalars(
            final_native_stats.step,
            final_native_stats.time,
            final_native_stats.dt,
            final_native_stats.wall_time_ns,
            final_native_stats.dt_suggested,
            &magnet_names,
            &layer_scalars,
            true,
        )
    };
    let final_magnetization = match final_observables.as_ref() {
        Some(observables) => observables.magnetization.clone(),
        None => copy_native_stacked_m(&backend, native)?,
    };
    if let Some((_, field_cadence, layout, on_step)) = live.as_mut() {
        let magnetization_override = final_observables
            .is_none()
            .then_some(final_magnetization.as_slice());
        emit_multilayer_terminal_step_updates(
            plan,
            &preview_contexts,
            final_observables.as_ref(),
            &final_stats,
            native.global_grid,
            *layout,
            field_cadence.every_n(),
            magnetization_override,
            terminal_observation_error.as_deref(),
            &mut **on_step,
        );
    }
    if !steps
        .iter()
        .any(|step| step.step == final_stats.step && (step.time - final_stats.time).abs() <= 1e-18)
    {
        artifacts.record_scalar(&final_stats)?;
        steps.push(final_stats.clone());
    }
    for schedule in &mut field_schedules {
        if schedule
            .last_sampled_time
            .map(|time| same_time(time, final_stats.time))
            .unwrap_or(false)
        {
            continue;
        }
        artifacts.record_field_snapshot(FieldSnapshot {
            name: schedule.name.clone(),
            step: final_stats.step,
            time: final_stats.time,
            solver_dt: final_stats.dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: (final_stats.step as u64).saturating_add(1),
            values: FieldSnapshot::flatten_vec3(select_state_observable_field(
                final_observables.as_ref().ok_or_else(|| RunError {
                    message: terminal_observation_error.clone().unwrap_or_else(|| {
                        "CUDA native-stacked terminal field snapshot is unavailable".into()
                    }),
                })?,
                &schedule.name,
                false,
            )?),
        })?;
    }

    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    let status = if paused {
        RunStatus::Paused
    } else if cancelled {
        RunStatus::Cancelled
    } else {
        RunStatus::Completed
    };
    let completion = crate::relaxation::resolve_stage_completion(
        status,
        plan.relaxation.as_ref(),
        crate::relaxation::RelaxationCompletionMetrics {
            max_torque_apm: Some(final_stats.max_torque_Apm),
            torque_confirmed: torque_confirmation.confirmed(),
            accepted_energy_plateau_range_j: energy_plateau.range(),
            steps: final_stats.step,
            relaxation_time_s: Some(final_stats.time),
            numerical_stagnation: false,
        },
    );

    Ok(ExecutedRun {
        result: RunResult {
            status,
            steps,
            final_magnetization,
            completion: Some(completion),
        },
        initial_magnetization,
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts: Vec::new(),
        provenance,
    })
}

fn make_native_stacked_step_stats(
    native_step: &StepStats,
    observables: &StateObservables,
) -> StepStats {
    let mut stats = make_step_stats(
        native_step.step,
        native_step.time,
        native_step.dt,
        native_step.wall_time_ns,
        observables,
    );
    stats.dt_suggested = native_step.dt_suggested;
    stats
}

fn make_step_stats_from_gpu_layer_scalars(
    step: u64,
    time: f64,
    solver_dt: f64,
    wall_time_ns: u64,
    dt_suggested: Option<f64>,
    magnet_names: &[&str],
    layer_scalars: &NativeLayerScalarSnapshot,
    include_m_weight: bool,
) -> StepStats {
    let mut e_ex = 0.0;
    let mut e_demag = 0.0;
    let mut e_ext = 0.0;
    let mut e_ani = 0.0;
    let mut e_dmi = 0.0;
    let mut e_mel = 0.0;
    let mut e_rotated_dmi = 0.0;
    let mut max_dm_dt = 0.0_f64;
    let mut max_h_eff = 0.0_f64;
    let mut max_h_demag = 0.0_f64;
    let mut max_torque_apm = 0.0_f64;
    let mut weighted_mx = 0.0;
    let mut weighted_my = 0.0;
    let mut weighted_mz = 0.0;
    let mut total_weight = 0.0;
    let mut count_weighted_mx = 0.0;
    let mut count_weighted_my = 0.0;
    let mut count_weighted_mz = 0.0;
    let mut total_active_cells = 0u64;

    let mut per_object_scalars = std::collections::HashMap::with_capacity(layer_scalars.rows.len());
    for ((magnet_name, layer), &layer_mel) in magnet_names.iter().zip(&layer_scalars.rows).zip(&layer_scalars.e_mel) {
        e_mel += layer_mel;
        e_ex += layer.e_ex;
        e_demag += layer.e_demag;
        e_ext += layer.e_ext;
        e_ani += layer.e_ani;
        e_dmi += layer.e_dmi;
        e_rotated_dmi += layer.e_rotated_dmi;
        max_dm_dt = max_dm_dt.max(layer.max_rhs_per_s);
        max_h_eff = max_h_eff.max(layer.max_h_eff);
        max_h_demag = max_h_demag.max(layer.max_h_demag);
        max_torque_apm = max_torque_apm.max(layer.max_torque_apm);

        if layer.m_weight > 0.0 && layer.m_weight.is_finite() {
            weighted_mx += layer.mx * layer.m_weight;
            weighted_my += layer.my * layer.m_weight;
            weighted_mz += layer.mz * layer.m_weight;
            total_weight += layer.m_weight;
        }
        if layer.active_cell_count > 0 {
            let c = layer.active_cell_count as f64;
            count_weighted_mx += layer.mx * c;
            count_weighted_my += layer.my * c;
            count_weighted_mz += layer.mz * c;
            total_active_cells = total_active_cells.saturating_add(layer.active_cell_count);
        }

        let mut map = std::collections::HashMap::from([
            ("e_ex".to_string(), layer.e_ex),
            ("e_demag".to_string(), layer.e_demag),
            ("e_ext".to_string(), layer.e_ext),
            ("e_ani".to_string(), layer.e_ani),
            ("e_dmi".to_string(), layer.e_dmi),
            ("e_rotated_dmi".to_string(), layer.e_rotated_dmi),
            ("e_total".to_string(), layer.e_total),
            ("e_mel".to_string(), layer_mel),
            ("mx".to_string(), layer.mx),
            ("my".to_string(), layer.my),
            ("mz".to_string(), layer.mz),
        ]);
        if include_m_weight {
            map.insert("m_weight".to_string(), layer.m_weight);
        }
        per_object_scalars.insert((*magnet_name).to_string(), map);
    }

    for values in per_object_scalars.values_mut() {
        values.insert("max_dm_dt".to_string(), max_dm_dt);
        values.insert("max_h_eff".to_string(), max_h_eff);
        values.insert("max_h_demag".to_string(), max_h_demag);
    }

    let [mx, my, mz] = if total_weight > 0.0 {
        [
            weighted_mx / total_weight,
            weighted_my / total_weight,
            weighted_mz / total_weight,
        ]
    } else if total_active_cells > 0 {
        let inv = 1.0 / total_active_cells as f64;
        [
            count_weighted_mx * inv,
            count_weighted_my * inv,
            count_weighted_mz * inv,
        ]
    } else {
        [0.0, 0.0, 0.0]
    };

    let e_total = e_ex + e_demag + e_ext + e_ani + e_dmi + e_mel;
    let mut stats = StepStats {
        step,
        time,
        dt: solver_dt,
        e_ex,
        e_demag,
        e_ext,
        e_ani,
        e_total,
        e_mel,
        mx,
        my,
        mz,
        max_dm_dt,
        max_rhs_norm_per_s: max_dm_dt,
        max_h_eff,
        max_h_demag,
        max_torque_Apm: max_torque_apm,
        max_torque_T: max_torque_apm * crate::MU0,
        wall_time_ns,
        dt_suggested,
        per_object_scalars,
        ..StepStats::default()
    };
    stats.set_dmi_energy_components(e_dmi - e_rotated_dmi, 0.0, e_rotated_dmi);
    stats
}

fn single_layer_cuda_plan(plan: &FdmMultilayerPlanIR, layer: &FdmLayerPlanIR) -> FdmPlanIR {
    FdmPlanIR {
        origin_m: layer.native_origin,
        grid: GridDimensions {
            cells: layer.native_grid,
        },
        cell_size: layer.native_cell_size,
        grid_certificate: None,
        region_mask: vec![0; layer.initial_magnetization.len()],
        active_mask: layer.native_active_mask.clone(),
        spin_transport_plans: Vec::new(),
        fdm_gpu_charge_transports: Vec::new(),
        initial_magnetization: layer.initial_magnetization.clone(),
        frozen_spins: None,
        material: FdmMaterialIR {
            name: layer.material.name.clone(),
            saturation_magnetisation: layer.material.saturation_magnetisation,
            exchange_stiffness: layer.material.exchange_stiffness,
            damping: layer.material.damping,
            uniaxial_anisotropy_ku1: layer.material.uniaxial_anisotropy_ku1,
            uniaxial_anisotropy_ku2: layer.material.uniaxial_anisotropy_ku2,
            anisotropy_axis: layer.material.anisotropy_axis,
            cubic_anisotropy_kc1: layer.material.cubic_anisotropy_kc1,
            cubic_anisotropy_kc2: layer.material.cubic_anisotropy_kc2,
            cubic_anisotropy_kc3: layer.material.cubic_anisotropy_kc3,
            cubic_anisotropy_axis1: layer.material.cubic_anisotropy_axis1,
            cubic_anisotropy_axis2: layer.material.cubic_anisotropy_axis2,
            ..Default::default()
        },
        enable_exchange: plan.enable_exchange,
        enable_demag: false,
        fft: None,
        external_field: plan.external_field,
        antenna_zeeman_masks: Vec::new(),
        solved_antenna_drive_bases: Vec::new(),
        field_drives: Vec::new(),
        regional_field_drive_bases: Vec::new(),
        mask_field_term_bases: Vec::new(),
        time_stage: Default::default(),
        gyromagnetic_ratio: plan.gyromagnetic_ratio,
        precision: plan.precision,
        precision_policy: plan.precision_policy.clone(),
        exchange_bc: ExchangeBoundaryCondition::Neumann,
        periodicity: None,
        resolved_periodic_images: None,
        integrator: Some(plan.integrator),
        projection_policy: None,
        fixed_timestep: plan.fixed_timestep,
        adaptive_timestep: None,
        field_refresh: plan.field_refresh.clone(),
        relaxation: None,
        boundary_correction: None,
        boundary_phi_floor: None,
        boundary_delta_min: None,
        boundary_geometry: None,
        zhang_li_formula_version: None,
        zhang_li_operator_version: None,
        zhang_li_target: None,
        zhang_li_lande_g: None,
        inter_region_exchange: vec![],
        region_owner: Vec::new(),
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        slonczewski_formula_version: None,
        slonczewski_stack_normal: None,
        slonczewski_target: None,
        slonczewski_active_mask: None,
        slonczewski_time_expression: None,
        sot_current_density: None,
        sot_xi_dl: None,
        sot_xi_fl: None,
        sot_sigma: None,
        sot_thickness: None,
        sot_formula_version: None,
        sot_target: None,
        sot_active_mask: None,
        sot_envelope: None,
        sot_drive: None,
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        temperature: None,
        thermal_seed_config: None,
        interfacial_dmi: plan.interfacial_dmi,
        dmi_interface_normal: plan.dmi_interface_normal,
        rotated_interfacial_dmi: layer
            .rotated_interfacial_dmi
            .or(plan.rotated_interfacial_dmi),
        bulk_dmi: plan.bulk_dmi,
        dind_field: None,
        dbulk_field: None,
        mel_b1: None,
        mel_b2: None,
        mel_uniform_strain: None,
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
        elastodynamics: None,
        voronoi_realizations: Vec::new(),
        allow_zero_ms: false,
        llb: None,
        vdw_exchange_monotonicity: None,
    }
}

fn build_multilayer_demag_runtime(
    plan: &FdmMultilayerPlanIR,
) -> Result<MultilayerDemagRuntime, RunError> {
    let conv_grid = [
        plan.common_cells[0] as usize,
        plan.common_cells[1] as usize,
        plan.common_cells[2] as usize,
    ];
    let conv_cell_size = plan
        .layers
        .first()
        .map(|layer| layer.convolution_cell_size)
        .unwrap_or([1.0, 1.0, 1.0]);
    let pair_capacity = plan
        .layers
        .len()
        .checked_mul(plan.layers.len())
        .ok_or_else(|| RunError {
            message: "FDM multilayer kernel-pair count overflow before allocation".to_string(),
        })?;
    let mut kernel_pairs = Vec::with_capacity(pair_capacity);
    for (src_index, src_layer) in plan.layers.iter().enumerate() {
        for (dst_index, dst_layer) in plan.layers.iter().enumerate() {
            let z_shift = dst_layer.native_origin[2] - src_layer.native_origin[2];
            let kernel = if src_index == dst_index {
                compute_exact_self_kernel(
                    conv_grid[0],
                    conv_grid[1],
                    conv_grid[2],
                    conv_cell_size[0],
                    conv_cell_size[1],
                    conv_cell_size[2],
                )
            } else {
                compute_shifted_kernel(conv_grid, conv_cell_size, z_shift)
            };
            kernel_pairs.push(KernelPair {
                src_layer: src_index,
                dst_layer: dst_index,
                kernel,
            });
        }
    }
    Ok(MultilayerDemagRuntime::new(
        kernel_pairs,
        conv_grid,
        conv_cell_size,
    ))
}

fn build_multilayer_demag_runtime_f32(
    plan: &FdmMultilayerPlanIR,
) -> Result<MultilayerDemagRuntimeF32, RunError> {
    let conv_grid = [
        plan.common_cells[0] as usize,
        plan.common_cells[1] as usize,
        plan.common_cells[2] as usize,
    ];
    let conv_cell_size = plan
        .layers
        .first()
        .map(|layer| layer.convolution_cell_size)
        .unwrap_or([1.0, 1.0, 1.0]);
    let pair_capacity = plan
        .layers
        .len()
        .checked_mul(plan.layers.len())
        .ok_or_else(|| RunError {
            message: "FDM multilayer f32 kernel-pair count overflow before allocation".to_string(),
        })?;
    let mut kernel_pairs = Vec::with_capacity(pair_capacity);
    for (src_index, src_layer) in plan.layers.iter().enumerate() {
        for (dst_index, dst_layer) in plan.layers.iter().enumerate() {
            let z_shift = dst_layer.native_origin[2] - src_layer.native_origin[2];
            let kernel = if src_index == dst_index {
                fullmag_fdm_demag::compute_exact_self_kernel_f32(
                    conv_grid[0],
                    conv_grid[1],
                    conv_grid[2],
                    conv_cell_size[0],
                    conv_cell_size[1],
                    conv_cell_size[2],
                )
            } else {
                fullmag_fdm_demag::compute_shifted_kernel_f32(conv_grid, conv_cell_size, z_shift)
            };
            kernel_pairs.push(KernelPairF32 {
                src_layer: src_index,
                dst_layer: dst_index,
                kernel,
            });
        }
    }
    Ok(MultilayerDemagRuntimeF32::new(
        kernel_pairs,
        conv_grid,
        conv_cell_size,
    ))
}

fn observe_multilayer_cuda(
    contexts: &[LayerContext],
    gpu_contexts: &mut [LayerGpuContext],
    states: &[ExchangeLlgState],
    demag_runtime: Option<&MultilayerDemagRuntime>,
    native_demag: Option<&mut NativeMultilayerDemagOperator>,
) -> Result<StateObservables, RunError> {
    let mut layer_demag = if let Some(native_demag) = native_demag {
        native_demag.compute_demag_fields(states)?
    } else {
        compute_demag_fields(contexts, states, demag_runtime)
    };
    let mut magnetization = Vec::new();
    let mut exchange_field = Vec::new();
    let mut demag_field = Vec::new();
    let mut external_field = Vec::new();
    let mut anisotropy_field = Vec::new();
    let mut dmi_field = Vec::new();
    let mut rotated_dmi_field = Vec::new();
    let mut effective_field = Vec::new();
    let mut torque_field = Vec::new();
    let mut exchange_energy = 0.0;
    let mut demag_energy = 0.0;
    let mut external_energy = 0.0;
    let mut anisotropy_energy = 0.0;
    let mut dmi_energy = 0.0;
    let mut rotated_dmi_energy = 0.0;
    let mut max_dm_dt: f64 = 0.0;
    let mut max_h_eff: f64 = 0.0;
    let mut max_h_demag: f64 = 0.0;
    let mut per_object_scalars: std::collections::HashMap<
        String,
        std::collections::HashMap<String, f64>,
    > = std::collections::HashMap::new();

    for ((index, context), gpu) in contexts.iter().enumerate().zip(gpu_contexts.iter_mut()) {
        let state = &states[index];
        gpu.upload_magnetization(state.magnetization())?;
        gpu.backend.refresh_observables()?;

        let mut local_exchange = gpu.copy_h_ex()?;
        zero_outside_active(&mut local_exchange, context.problem.active_mask.as_deref());
        let local_observables = context.problem.observe(state).map_err(|error| RunError {
            message: format!(
                "local observables for magnet '{}': {}",
                context.magnet_name, error
            ),
        })?;

        let mut local_demag = layer_demag.remove(0);
        zero_outside_active(&mut local_demag, context.problem.active_mask.as_deref());
        let mut local_external = local_observables.external_field;
        let mut local_anisotropy = context.problem.anisotropy_field(state.magnetization());
        let mut local_dmi = local_observables.dmi_field;
        let mut local_rotated_dmi = context
            .problem
            .rotated_interfacial_dmi_field(state.magnetization());
        zero_outside_active(&mut local_external, context.problem.active_mask.as_deref());
        zero_outside_active(
            &mut local_anisotropy,
            context.problem.active_mask.as_deref(),
        );
        zero_outside_active(&mut local_dmi, context.problem.active_mask.as_deref());
        zero_outside_active(
            &mut local_rotated_dmi,
            context.problem.active_mask.as_deref(),
        );
        let mut local_effective = local_observables.effective_field;
        for cell in 0..local_effective.len() {
            local_effective[cell] = add(
                add(local_effective[cell], local_demag[cell]),
                sub(local_exchange[cell], local_observables.exchange_field[cell]),
            );
        }
        zero_outside_active(&mut local_effective, context.problem.active_mask.as_deref());
        let rhs = llg_rhs_for_layer(context, state.magnetization(), &local_effective);

        let layer_cell_volume = context.problem.cell_size.volume();
        let layer_ms = context.problem.material.saturation_magnetisation;
        let local_exchange_energy = local_observables.exchange_energy_joules;
        let local_demag_energy = state
            .magnetization()
            .iter()
            .zip(local_demag.iter())
            .map(|(m, h)| -0.5 * MU0 * layer_ms * dot(*m, *h) * layer_cell_volume)
            .sum::<f64>();
        let local_external_energy = state
            .magnetization()
            .iter()
            .zip(local_external.iter())
            .map(|(m, h)| -MU0 * layer_ms * dot(*m, *h) * layer_cell_volume)
            .sum::<f64>();
        let local_anisotropy_energy = local_observables.anisotropy_energy_joules;
        let local_dmi_energy = local_observables.dmi_energy_joules;
        let local_rotated_dmi_energy = context
            .problem
            .rotated_interfacial_dmi_energy_from_vectors(state.magnetization());
        exchange_energy += local_exchange_energy;
        demag_energy += local_demag_energy;
        external_energy += local_external_energy;
        anisotropy_energy += local_anisotropy_energy;
        dmi_energy += local_dmi_energy;
        rotated_dmi_energy += local_rotated_dmi_energy;
        max_dm_dt = max_dm_dt.max(max_norm(&rhs));
        max_h_eff = max_h_eff.max(max_norm(&local_effective));
        max_h_demag = max_h_demag.max(max_norm(&local_demag));
        torque_field.extend(compute_torque_field(
            state.magnetization(),
            &local_effective,
            context.problem.material.damping,
            context.problem.dynamics.precession_enabled,
        ));

        let active_mask = context.problem.active_mask.as_deref();
        let ([mx, my, mz], m_weight) = layer_moment_weighted_m_and_weight(
            &context.problem,
            state.magnetization(),
            active_mask,
            context.problem.cell_size.volume(),
        );
        per_object_scalars.insert(
            context.magnet_name.clone(),
            std::collections::HashMap::from([
                ("e_ex".to_string(), local_exchange_energy),
                ("e_demag".to_string(), local_demag_energy),
                ("e_ext".to_string(), local_external_energy),
                ("e_ani".to_string(), local_anisotropy_energy),
                ("e_dmi".to_string(), local_dmi_energy),
                ("e_rotated_dmi".to_string(), local_rotated_dmi_energy),
                (
                    "e_total".to_string(),
                    local_exchange_energy
                        + local_demag_energy
                        + local_external_energy
                        + local_anisotropy_energy
                        + local_dmi_energy,
                ),
                ("mx".to_string(), mx),
                ("my".to_string(), my),
                ("mz".to_string(), mz),
                ("m_weight".to_string(), m_weight),
            ]),
        );

        magnetization.extend_from_slice(state.magnetization());
        exchange_field.extend(local_exchange);
        demag_field.extend(local_demag);
        external_field.extend(local_external);
        anisotropy_field.extend(local_anisotropy);
        dmi_field.extend(local_dmi);
        rotated_dmi_field.extend(local_rotated_dmi);
        effective_field.extend(local_effective);
    }

    for values in per_object_scalars.values_mut() {
        values.insert("max_dm_dt".to_string(), max_dm_dt);
        values.insert("max_h_eff".to_string(), max_h_eff);
        values.insert("max_h_demag".to_string(), max_h_demag);
    }

    let max_torque_apm = max_torque_residual_apm_from_field(&magnetization, &effective_field);

    Ok(StateObservables {
        magnetization,
        torque_field,
        exchange_field,
        demag_field,
        external_field,
        antenna_field: vec![[0.0, 0.0, 0.0]; effective_field.len()],
        drive_field: vec![[0.0, 0.0, 0.0]; effective_field.len()],
        effective_field,
        anisotropy_field,
        dmi_field,
        rotated_dmi_field,
        magnetoelastic_field: Vec::new(),
        cubic_anisotropy_field: Vec::new(),
        bulk_dmi_field: Vec::new(),
        oersted_field: Vec::new(),
        thermal_field: Vec::new(),
        exchange_energy,
        demag_energy,
        external_energy,
        drive_energy: 0.0,
        anisotropy_energy,
        dmi_energy,
        rotated_dmi_energy,
        total_energy: exchange_energy
            + demag_energy
            + external_energy
            + anisotropy_energy
            + dmi_energy,
        max_dm_dt,
        max_rhs_all_norm_per_s: max_dm_dt,
        max_h_eff,
        max_h_demag,
        max_torque_Apm: max_torque_apm,
        max_torque_all_Apm: max_torque_apm,
        per_object_scalars,
    })
}

/// Count the native vector payloads copied back for one multilayer snapshot.
///
/// The six base payloads are M, H_demag, H_ex, H_ani, H_dmi and H_eff.  The
/// rotated-DMI field is a seventh payload only when the planner materializes
/// that term; keeping the count derived from the same plan presence check as
/// the copy above prevents telemetry from claiming a transfer for a zero
/// placeholder field.
fn observed_snapshot_vector_field_count(has_rotated_dmi: bool) -> u64 {
    6 + u64::from(has_rotated_dmi)
}

fn step_multilayer_cuda(
    contexts: &[LayerContext],
    gpu_contexts: &mut [LayerGpuContext],
    states: &mut [ExchangeLlgState],
    demag_runtime: Option<&MultilayerDemagRuntime>,
    mut native_demag: Option<&mut NativeMultilayerDemagOperator>,
    dt: f64,
    integrator: IntegratorChoice,
    frozen_spins: Option<&fullmag_engine::FrozenSpinsState>,
) -> Result<(), RunError> {
    let m0 = states
        .iter()
        .map(|state| state.magnetization().to_vec())
        .collect::<Vec<_>>();
    let corrected = crate::fdm::multilayer::explicit_rk_step(&m0, dt, integrator, |m| {
        let mut constrained = m.to_vec();
        if let Some(frozen) = frozen_spins {
            restore_frozen_reference_by_layer_offsets(frozen, &mut constrained)
                .map_err(|error| error.message)?;
        }
        let mut rhs = llg_rhs_multilayer_cuda(
            contexts,
            gpu_contexts,
            &constrained,
            demag_runtime,
            native_demag.as_mut().map(|operator| &mut **operator),
        )
        .map_err(|error| error.message)?;
        if let Some(frozen) = frozen_spins {
            zero_frozen_rhs_by_layer_offsets(frozen, &mut rhs).map_err(|error| error.message)?;
        }
        Ok(rhs)
    })
    .map_err(|message| RunError { message })?;

    let mut corrected = corrected;
    if let Some(frozen) = frozen_spins {
        restore_frozen_reference_by_layer_offsets(frozen, &mut corrected)?;
    }

    for (state, new_layer) in states.iter_mut().zip(corrected.into_iter()) {
        state
            .set_magnetization(new_layer)
            .map_err(|error| RunError {
                message: format!("setting multilayer magnetization: {}", error),
            })?;
        state.time_seconds += dt;
    }
    Ok(())
}

fn llg_rhs_multilayer_cuda(
    contexts: &[LayerContext],
    gpu_contexts: &mut [LayerGpuContext],
    magnetizations: &[Vec<[f64; 3]>],
    demag_runtime: Option<&MultilayerDemagRuntime>,
    native_demag: Option<&mut NativeMultilayerDemagOperator>,
) -> Result<Vec<Vec<[f64; 3]>>, RunError> {
    let mut states = Vec::with_capacity(contexts.len());
    for (context, magnetization) in contexts.iter().zip(magnetizations.iter()) {
        states.push(
            context
                .problem
                .new_state(magnetization.clone())
                .map_err(|error| RunError {
                    message: format!(
                        "temporary multilayer state for magnet '{}': {}",
                        context.magnet_name, error
                    ),
                })?,
        );
    }
    let mut layer_demag = if let Some(native_demag) = native_demag {
        native_demag.compute_demag_fields(&states)?
    } else {
        compute_demag_fields(contexts, &states, demag_runtime)
    };
    let mut rhs_layers = Vec::with_capacity(contexts.len());
    for ((context, gpu), state) in contexts
        .iter()
        .zip(gpu_contexts.iter_mut())
        .zip(states.iter())
    {
        gpu.upload_magnetization(state.magnetization())?;
        gpu.backend.refresh_observables()?;

        let mut local_exchange = gpu.copy_h_ex()?;
        zero_outside_active(&mut local_exchange, context.problem.active_mask.as_deref());
        let local_observables = context.problem.observe(state).map_err(|error| RunError {
            message: format!(
                "local observables for magnet '{}': {}",
                context.magnet_name, error
            ),
        })?;
        let mut local_demag = layer_demag.remove(0);
        zero_outside_active(&mut local_demag, context.problem.active_mask.as_deref());
        let mut local_effective = local_observables.effective_field;
        for cell in 0..local_effective.len() {
            local_effective[cell] = add(
                add(local_effective[cell], local_demag[cell]),
                sub(local_exchange[cell], local_observables.exchange_field[cell]),
            );
        }
        zero_outside_active(&mut local_effective, context.problem.active_mask.as_deref());
        rhs_layers.push(llg_rhs_for_layer(
            context,
            state.magnetization(),
            &local_effective,
        ));
    }
    Ok(rhs_layers)
}

fn compute_demag_fields(
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    demag_runtime: Option<&MultilayerDemagRuntime>,
) -> Vec<Vec<[f64; 3]>> {
    let mut zero = contexts
        .iter()
        .map(|context| zero_vectors(context.problem.grid.cell_count()))
        .collect::<Vec<_>>();
    let Some(runtime) = demag_runtime else {
        return zero;
    };

    let mut layers = contexts
        .iter()
        .zip(states.iter())
        .map(|(context, state)| FdmLayerRuntime {
            magnet_name: context.magnet_name.clone(),
            grid: [
                context.problem.grid.nx,
                context.problem.grid.ny,
                context.problem.grid.nz,
            ],
            cell_size: [
                context.problem.cell_size.dx,
                context.problem.cell_size.dy,
                context.problem.cell_size.dz,
            ],
            origin: context.origin,
            ms: context.problem.material.saturation_magnetisation,
            ms_field: None,
            exchange_stiffness: context.problem.material.exchange_stiffness,
            damping: context.problem.material.damping,
            active_mask: context.problem.active_mask.clone(),
            m: state.magnetization().to_vec(),
            h_ex: zero_vectors(context.problem.grid.cell_count()),
            h_demag: zero_vectors(context.problem.grid.cell_count()),
            h_eff: zero_vectors(context.problem.grid.cell_count()),
            conv_grid: context.convolution_grid,
            conv_cell_size: context.convolution_cell_size,
            needs_transfer: context.needs_transfer,
            transfer_boundary_policy: context.transfer_boundary_policy,
        })
        .collect::<Vec<_>>();
    runtime.compute_demag_fields(&mut layers);
    for (index, layer) in layers.into_iter().enumerate() {
        zero[index] = layer.h_demag;
    }
    zero
}

fn observe_multilayer_cuda_single(
    contexts: &[LayerContext],
    gpu_contexts: &mut [LayerGpuContext],
    states: &[LayerStateSingle],
    demag_runtime: Option<&MultilayerDemagRuntimeF32>,
    native_demag: Option<&mut NativeMultilayerDemagOperator>,
) -> Result<StateObservables, RunError> {
    let mut layer_demag = if let Some(native_demag) = native_demag {
        native_demag.compute_demag_fields_f32(states)?
    } else {
        compute_demag_fields_single(contexts, states, demag_runtime)
    };
    let mut magnetization = Vec::new();
    let mut exchange_field = Vec::new();
    let mut demag_field = Vec::new();
    let mut external_field = Vec::new();
    let mut anisotropy_field = Vec::new();
    let mut dmi_field = Vec::new();
    let mut rotated_dmi_field = Vec::new();
    let mut effective_field = Vec::new();
    let mut torque_field = Vec::new();
    let mut exchange_energy = 0.0;
    let mut demag_energy = 0.0;
    let mut external_energy = 0.0;
    let mut anisotropy_energy = 0.0;
    let mut dmi_energy = 0.0;
    let mut rotated_dmi_energy = 0.0;
    let mut max_dm_dt: f64 = 0.0;
    let mut max_h_eff: f64 = 0.0;
    let mut max_h_demag: f64 = 0.0;
    let mut per_object_scalars: std::collections::HashMap<
        String,
        std::collections::HashMap<String, f64>,
    > = std::collections::HashMap::new();

    for ((index, context), gpu) in contexts.iter().enumerate().zip(gpu_contexts.iter_mut()) {
        let state = &states[index];
        let local_magnetization = to_f64_vectors(&state.magnetization);
        gpu.upload_magnetization_f32(&state.magnetization)?;
        gpu.backend.refresh_observables()?;

        let mut local_exchange = gpu.copy_h_ex_f32()?;
        zero_outside_active_f32(&mut local_exchange, context.problem.active_mask.as_deref());
        let local_observables = observe_context_f32(context, &state.magnetization)?;
        let local_observable_exchange = to_f32_vectors(&local_observables.exchange_field);

        let mut local_demag = layer_demag.remove(0);
        zero_outside_active_f32(&mut local_demag, context.problem.active_mask.as_deref());
        let mut local_external = to_f32_vectors(&local_observables.external_field);
        let mut local_anisotropy = context.problem.anisotropy_field(&local_magnetization);
        let mut local_dmi = to_f32_vectors(&local_observables.dmi_field);
        let mut local_rotated_dmi = to_f32_vectors(
            &context
                .problem
                .rotated_interfacial_dmi_field(&local_magnetization),
        );
        zero_outside_active_f32(&mut local_external, context.problem.active_mask.as_deref());
        zero_outside_active(
            &mut local_anisotropy,
            context.problem.active_mask.as_deref(),
        );
        zero_outside_active_f32(&mut local_dmi, context.problem.active_mask.as_deref());
        zero_outside_active_f32(
            &mut local_rotated_dmi,
            context.problem.active_mask.as_deref(),
        );
        let mut local_effective = to_f32_vectors(&local_observables.effective_field);
        for cell in 0..local_effective.len() {
            local_effective[cell] = add_f32(
                add_f32(local_effective[cell], local_demag[cell]),
                sub_f32(local_exchange[cell], local_observable_exchange[cell]),
            );
        }
        zero_outside_active_f32(&mut local_effective, context.problem.active_mask.as_deref());
        let rhs = llg_rhs_for_layer_f32(context, &state.magnetization, &local_effective);

        let layer_cell_volume = context.problem.cell_size.volume();
        let layer_ms = context.problem.material.saturation_magnetisation;
        let local_exchange_energy = local_observables.exchange_energy_joules;
        let local_demag_energy = field_energy_from_vectors_f32(
            &state.magnetization,
            &local_demag,
            -0.5 * MU0 * layer_ms * layer_cell_volume,
        );
        let local_external_energy = field_energy_from_vectors_f32(
            &state.magnetization,
            &local_external,
            -MU0 * layer_ms * layer_cell_volume,
        );
        let local_anisotropy_energy = local_observables.anisotropy_energy_joules;
        let local_dmi_energy = local_observables.dmi_energy_joules;
        let local_rotated_dmi_energy = context
            .problem
            .rotated_interfacial_dmi_energy_from_vectors(&local_magnetization);
        exchange_energy += local_exchange_energy;
        demag_energy += local_demag_energy;
        external_energy += local_external_energy;
        anisotropy_energy += local_anisotropy_energy;
        dmi_energy += local_dmi_energy;
        rotated_dmi_energy += local_rotated_dmi_energy;
        max_dm_dt = max_dm_dt.max(max_norm_f32(&rhs));
        max_h_eff = max_h_eff.max(max_norm_f32(&local_effective));
        max_h_demag = max_h_demag.max(max_norm_f32(&local_demag));
        torque_field.extend(compute_torque_field(
            &local_magnetization,
            &to_f64_vectors(&local_effective),
            context.problem.material.damping,
            context.problem.dynamics.precession_enabled,
        ));

        let active_mask = context.problem.active_mask.as_deref();
        let ([mx, my, mz], m_weight) = layer_moment_weighted_m_and_weight(
            &context.problem,
            &local_magnetization,
            active_mask,
            context.problem.cell_size.volume(),
        );
        per_object_scalars.insert(
            context.magnet_name.clone(),
            std::collections::HashMap::from([
                ("e_ex".to_string(), local_exchange_energy),
                ("e_demag".to_string(), local_demag_energy),
                ("e_ext".to_string(), local_external_energy),
                ("e_ani".to_string(), local_anisotropy_energy),
                ("e_dmi".to_string(), local_dmi_energy),
                ("e_rotated_dmi".to_string(), local_rotated_dmi_energy),
                (
                    "e_total".to_string(),
                    local_exchange_energy
                        + local_demag_energy
                        + local_external_energy
                        + local_anisotropy_energy
                        + local_dmi_energy,
                ),
                ("mx".to_string(), mx),
                ("my".to_string(), my),
                ("mz".to_string(), mz),
                ("m_weight".to_string(), m_weight),
            ]),
        );

        magnetization.extend(local_magnetization);
        exchange_field.extend(to_f64_vectors(&local_exchange));
        demag_field.extend(to_f64_vectors(&local_demag));
        external_field.extend(to_f64_vectors(&local_external));
        anisotropy_field.extend(local_anisotropy);
        dmi_field.extend(to_f64_vectors(&local_dmi));
        rotated_dmi_field.extend(to_f64_vectors(&local_rotated_dmi));
        effective_field.extend(to_f64_vectors(&local_effective));
    }

    for values in per_object_scalars.values_mut() {
        values.insert("max_dm_dt".to_string(), max_dm_dt);
        values.insert("max_h_eff".to_string(), max_h_eff);
        values.insert("max_h_demag".to_string(), max_h_demag);
    }

    let max_torque_apm = max_torque_residual_apm_from_field(&magnetization, &effective_field);

    Ok(StateObservables {
        magnetization,
        torque_field,
        exchange_field,
        demag_field,
        external_field,
        antenna_field: vec![[0.0, 0.0, 0.0]; effective_field.len()],
        drive_field: vec![[0.0, 0.0, 0.0]; effective_field.len()],
        effective_field,
        anisotropy_field,
        dmi_field,
        rotated_dmi_field,
        magnetoelastic_field: Vec::new(),
        cubic_anisotropy_field: Vec::new(),
        bulk_dmi_field: Vec::new(),
        oersted_field: Vec::new(),
        thermal_field: Vec::new(),
        exchange_energy,
        demag_energy,
        external_energy,
        drive_energy: 0.0,
        anisotropy_energy,
        dmi_energy,
        rotated_dmi_energy,
        total_energy: exchange_energy
            + demag_energy
            + external_energy
            + anisotropy_energy
            + dmi_energy,
        max_dm_dt,
        max_rhs_all_norm_per_s: max_dm_dt,
        max_h_eff,
        max_h_demag,
        max_torque_Apm: max_torque_apm,
        max_torque_all_Apm: max_torque_apm,
        per_object_scalars,
    })
}

fn step_multilayer_cuda_single(
    contexts: &[LayerContext],
    gpu_contexts: &mut [LayerGpuContext],
    states: &mut [LayerStateSingle],
    demag_runtime: Option<&MultilayerDemagRuntimeF32>,
    mut native_demag: Option<&mut NativeMultilayerDemagOperator>,
    dt: f64,
    integrator: IntegratorChoice,
    frozen_spins: Option<&FrozenSpinsStateSingle>,
) -> Result<(), RunError> {
    let m0 = states
        .iter()
        .map(|state| state.magnetization.clone())
        .collect::<Vec<_>>();
    let corrected = explicit_rk_step_single(&m0, dt as f32, integrator, |m| {
        let mut constrained = m.to_vec();
        if let Some(frozen) = frozen_spins {
            frozen.restore_reference(&mut constrained)?;
        }
        let mut rhs = llg_rhs_multilayer_cuda_single(
            contexts,
            gpu_contexts,
            &constrained,
            demag_runtime,
            native_demag.as_mut().map(|operator| &mut **operator),
        )?;
        if let Some(frozen) = frozen_spins {
            frozen.zero_rhs(&mut rhs)?;
        }
        Ok(rhs)
    })?;

    let mut corrected = corrected;
    if let Some(frozen) = frozen_spins {
        frozen.restore_reference(&mut corrected)?;
    }

    for (state, new_layer) in states.iter_mut().zip(corrected.into_iter()) {
        state.magnetization = new_layer;
        state.time_seconds += dt;
    }
    Ok(())
}

fn explicit_rk_step_single<F>(
    initial: &[Vec<[f32; 3]>],
    dt: f32,
    integrator: IntegratorChoice,
    mut rhs: F,
) -> Result<Vec<Vec<[f32; 3]>>, RunError>
where
    F: FnMut(&[Vec<[f32; 3]>]) -> Result<Vec<Vec<[f32; 3]>>, RunError>,
{
    let k1 = rhs(initial)?;
    match integrator {
        IntegratorChoice::Heun => {
            let y2 = combine_normalized_single(initial, &[(&k1, dt)])?;
            let k2 = rhs(&y2)?;
            combine_normalized_single(initial, &[(&k1, 0.5 * dt), (&k2, 0.5 * dt)])
        }
        IntegratorChoice::Rk4 => {
            let y2 = combine_normalized_single(initial, &[(&k1, 0.5 * dt)])?;
            let k2 = rhs(&y2)?;
            let y3 = combine_normalized_single(initial, &[(&k2, 0.5 * dt)])?;
            let k3 = rhs(&y3)?;
            let y4 = combine_normalized_single(initial, &[(&k3, dt)])?;
            let k4 = rhs(&y4)?;
            combine_normalized_single(
                initial,
                &[
                    (&k1, dt / 6.0),
                    (&k2, dt / 3.0),
                    (&k3, dt / 3.0),
                    (&k4, dt / 6.0),
                ],
            )
        }
        IntegratorChoice::Rk23 => {
            let y2 = combine_normalized_single(initial, &[(&k1, 0.5 * dt)])?;
            let k2 = rhs(&y2)?;
            let y3 = combine_normalized_single(initial, &[(&k2, 0.75 * dt)])?;
            let k3 = rhs(&y3)?;
            combine_normalized_single(
                initial,
                &[
                    (&k1, 2.0 * dt / 9.0),
                    (&k2, dt / 3.0),
                    (&k3, 4.0 * dt / 9.0),
                ],
            )
        }
        unsupported => Err(RunError {
            message: format!("staged multilayer explicit RK does not implement {unsupported:?}"),
        }),
    }
}

fn combine_normalized_single(
    initial: &[Vec<[f32; 3]>],
    increments: &[(&[Vec<[f32; 3]>], f32)],
) -> Result<Vec<Vec<[f32; 3]>>, RunError> {
    initial
        .iter()
        .enumerate()
        .map(|(layer_index, layer)| {
            layer
                .iter()
                .enumerate()
                .map(|(cell_index, m)| {
                    let mut value = *m;
                    for (stage, coefficient) in increments {
                        for component in 0..3 {
                            value[component] +=
                                coefficient * stage[layer_index][cell_index][component];
                        }
                    }
                    normalized_f32(value).map_err(|message| RunError { message })
                })
                .collect()
        })
        .collect()
}

fn llg_rhs_multilayer_cuda_single(
    contexts: &[LayerContext],
    gpu_contexts: &mut [LayerGpuContext],
    magnetizations: &[Vec<[f32; 3]>],
    demag_runtime: Option<&MultilayerDemagRuntimeF32>,
    native_demag: Option<&mut NativeMultilayerDemagOperator>,
) -> Result<Vec<Vec<[f32; 3]>>, RunError> {
    let mut layer_demag = if let Some(native_demag) = native_demag {
        let states = magnetizations
            .iter()
            .map(|magnetization| LayerStateSingle {
                magnetization: magnetization.clone(),
                time_seconds: 0.0,
            })
            .collect::<Vec<_>>();
        native_demag.compute_demag_fields_f32(&states)?
    } else {
        compute_demag_fields_single_from_m(contexts, magnetizations, demag_runtime)
    };
    let mut rhs_layers = Vec::with_capacity(contexts.len());
    for ((context, gpu), magnetization) in contexts
        .iter()
        .zip(gpu_contexts.iter_mut())
        .zip(magnetizations.iter())
    {
        gpu.upload_magnetization_f32(magnetization)?;
        gpu.backend.refresh_observables()?;

        let mut local_exchange = gpu.copy_h_ex_f32()?;
        zero_outside_active_f32(&mut local_exchange, context.problem.active_mask.as_deref());
        let local_observables = observe_context_f32(context, magnetization)?;
        let local_observable_exchange = to_f32_vectors(&local_observables.exchange_field);
        let mut local_demag = layer_demag.remove(0);
        zero_outside_active_f32(&mut local_demag, context.problem.active_mask.as_deref());
        let mut local_effective = to_f32_vectors(&local_observables.effective_field);
        for cell in 0..local_effective.len() {
            local_effective[cell] = add_f32(
                add_f32(local_effective[cell], local_demag[cell]),
                sub_f32(local_exchange[cell], local_observable_exchange[cell]),
            );
        }
        zero_outside_active_f32(&mut local_effective, context.problem.active_mask.as_deref());
        rhs_layers.push(llg_rhs_for_layer_f32(
            context,
            magnetization,
            &local_effective,
        ));
    }
    Ok(rhs_layers)
}

fn compute_demag_fields_single(
    contexts: &[LayerContext],
    states: &[LayerStateSingle],
    demag_runtime: Option<&MultilayerDemagRuntimeF32>,
) -> Vec<Vec<[f32; 3]>> {
    compute_demag_fields_single_from_m(
        contexts,
        &states
            .iter()
            .map(|state| state.magnetization.clone())
            .collect::<Vec<_>>(),
        demag_runtime,
    )
}

fn compute_demag_fields_single_from_m(
    contexts: &[LayerContext],
    magnetizations: &[Vec<[f32; 3]>],
    demag_runtime: Option<&MultilayerDemagRuntimeF32>,
) -> Vec<Vec<[f32; 3]>> {
    let mut zero = contexts
        .iter()
        .map(|context| zero_vectors_f32(context.problem.grid.cell_count()))
        .collect::<Vec<_>>();
    let Some(runtime) = demag_runtime else {
        return zero;
    };

    let mut layers = contexts
        .iter()
        .zip(magnetizations.iter())
        .map(|(context, magnetization)| FdmLayerRuntimeF32 {
            magnet_name: context.magnet_name.clone(),
            grid: [
                context.problem.grid.nx,
                context.problem.grid.ny,
                context.problem.grid.nz,
            ],
            cell_size: [
                context.problem.cell_size.dx,
                context.problem.cell_size.dy,
                context.problem.cell_size.dz,
            ],
            origin: context.origin,
            ms: context.problem.material.saturation_magnetisation,
            exchange_stiffness: context.problem.material.exchange_stiffness,
            damping: context.problem.material.damping,
            active_mask: context.problem.active_mask.clone(),
            m: magnetization.clone(),
            h_ex: zero_vectors_f32(context.problem.grid.cell_count()),
            h_demag: zero_vectors_f32(context.problem.grid.cell_count()),
            h_eff: zero_vectors_f32(context.problem.grid.cell_count()),
            conv_grid: context.convolution_grid,
            conv_cell_size: context.convolution_cell_size,
            needs_transfer: context.needs_transfer,
            transfer_boundary_policy: context.transfer_boundary_policy,
        })
        .collect::<Vec<_>>();
    runtime.compute_demag_fields(&mut layers);
    for (index, layer) in layers.into_iter().enumerate() {
        zero[index] = layer.h_demag;
    }
    zero
}

fn observe_native_stacked_cuda(
    backend: &NativeFdmBackend,
    native: &NativeStackedCudaPlan,
) -> Result<StateObservables, RunError> {
    let cell_count = native.combined_plan.initial_magnetization.len();
    let magnetization_full = backend.copy_m(cell_count)?;
    let exchange_full = backend.copy_h_ex(cell_count)?;
    let demag_full = backend.copy_h_demag(cell_count)?;
    let external_full = backend.copy_h_ext(cell_count)?;
    let rotated_dmi_full = backend.copy_h_rotated_dmi(cell_count)?;
    let effective_full = backend.copy_h_eff(cell_count)?;
    observe_native_stacked_fields(
        native,
        &magnetization_full,
        &exchange_full,
        &demag_full,
        &external_full,
        &rotated_dmi_full,
        &effective_full,
    )
}

fn copy_native_stacked_m(
    backend: &NativeFdmBackend,
    native: &NativeStackedCudaPlan,
) -> Result<Vec<[f64; 3]>, RunError> {
    let cell_count = native.combined_plan.initial_magnetization.len();
    let magnetization = backend.copy_m(cell_count)?;
    if magnetization.len() != cell_count {
        return Err(RunError {
            message: "CUDA native-stacked backend returned an incomplete exact M carrier".into(),
        });
    }
    let layer_values = extract_native_stacked_field(&magnetization, native);
    let expected = native.layers.iter().try_fold(0usize, |total, layer| {
        total.checked_add(layer.native_grid.iter().try_fold(1usize, |count, axis| {
            count.checked_mul(*axis as usize)
        })?)
    });
    if expected != Some(layer_values.len()) {
        return Err(RunError {
            message: "CUDA native-stacked exact M carrier does not cover all native layers".into(),
        });
    }
    Ok(layer_values)
}

fn observe_native_stacked_fields(
    native: &NativeStackedCudaPlan,
    magnetization_full: &[[f64; 3]],
    exchange_full: &[[f64; 3]],
    demag_full: &[[f64; 3]],
    external_full: &[[f64; 3]],
    rotated_dmi_full: &[[f64; 3]],
    effective_full: &[[f64; 3]],
) -> Result<StateObservables, RunError> {
    let cell_count = magnetization_full.len();
    let active_mask = native.combined_plan.active_mask.as_deref();
    let cell_volume = native.combined_plan.cell_size[0]
        * native.combined_plan.cell_size[1]
        * native.combined_plan.cell_size[2];
    let ms = native.combined_plan.material.saturation_magnetisation;

    let exchange_energy = if native.combined_plan.enable_exchange {
        field_energy_from_full(
            magnetization_full,
            exchange_full,
            active_mask,
            ms,
            cell_volume,
        )
    } else {
        0.0
    };
    let demag_energy = if native.combined_plan.enable_demag {
        field_energy_from_full(magnetization_full, demag_full, active_mask, ms, cell_volume)
    } else {
        0.0
    };
    let external_energy = if native.combined_plan.external_field.is_some() {
        external_field_energy_from_full(
            magnetization_full,
            external_full,
            active_mask,
            ms,
            cell_volume,
        )
    } else {
        0.0
    };
    let global_grid = [
        native.global_grid[0] as usize,
        native.global_grid[1] as usize,
        native.global_grid[2] as usize,
    ];
    let mut per_object_scalars: std::collections::HashMap<
        String,
        std::collections::HashMap<String, f64>,
    > = std::collections::HashMap::new();
    let mut dmi_field = Vec::new();
    let mut rotated_dmi_field = Vec::new();
    let mut anisotropy_field = Vec::new();
    let mut anisotropy_energy = 0.0;
    let mut dmi_energy = 0.0;
    let mut rotated_dmi_energy = 0.0;
    let local_self_field_energy_factor = -0.5 * MU0 * ms * cell_volume;
    let local_external_field_energy_factor = -MU0 * ms * cell_volume;
    for layer in &native.layers {
        let mut local_exchange_energy = 0.0;
        let mut local_demag_energy = 0.0;
        let mut local_external_energy = 0.0;
        let mut mx_sum = 0.0;
        let mut my_sum = 0.0;
        let mut mz_sum = 0.0;
        let mut active_count = 0usize;
        for z in 0..layer.native_grid[2] {
            for y in 0..layer.native_grid[1] {
                for x in 0..layer.native_grid[0] {
                    let gx = layer.offset[0] + x;
                    let gy = layer.offset[1] + y;
                    let gz = layer.offset[2] + z;
                    let global_index =
                        gz * global_grid[1] * global_grid[0] + gy * global_grid[0] + gx;
                    if active_mask.is_some_and(|mask| !mask[global_index]) {
                        continue;
                    }
                    let m = magnetization_full[global_index];
                    mx_sum += m[0];
                    my_sum += m[1];
                    mz_sum += m[2];
                    active_count += 1;
                    if native.combined_plan.enable_exchange {
                        local_exchange_energy +=
                            local_self_field_energy_factor * dot(m, exchange_full[global_index]);
                    }
                    if native.combined_plan.enable_demag {
                        local_demag_energy +=
                            local_self_field_energy_factor * dot(m, demag_full[global_index]);
                    }
                    if native.combined_plan.external_field.is_some() {
                        local_external_energy += local_external_field_energy_factor
                            * dot(m, external_full[global_index]);
                    }
                }
            }
        }
        let local_magnetization =
            extract_native_stacked_layer_field(magnetization_full, native, layer);
        let local_state = ExchangeLlgState::new(layer.context.problem.grid, local_magnetization)
            .map_err(|error| RunError {
                message: format!(
                    "native stacked local state for magnet '{}': {}",
                    layer.magnet_name, error
                ),
            })?;
        let local_observables = layer
            .context
            .problem
            .observe(&local_state)
            .map_err(|error| RunError {
                message: format!(
                    "native stacked local observables for magnet '{}': {}",
                    layer.magnet_name, error
                ),
            })?;
        let mut local_anisotropy = layer
            .context
            .problem
            .anisotropy_field(local_state.magnetization());
        zero_outside_active(
            &mut local_anisotropy,
            layer.context.problem.active_mask.as_deref(),
        );
        let mut local_dmi = local_observables.dmi_field;
        let mut local_rotated_dmi =
            extract_native_stacked_layer_field(rotated_dmi_full, native, layer);
        zero_outside_active(&mut local_dmi, layer.context.problem.active_mask.as_deref());
        zero_outside_active(
            &mut local_rotated_dmi,
            layer.context.problem.active_mask.as_deref(),
        );
        let local_anisotropy_energy = local_observables.anisotropy_energy_joules;
        let local_dmi_energy = local_observables.dmi_energy_joules;
        let local_rotated_dmi_energy = field_energy_from_full(
            local_state.magnetization(),
            &local_rotated_dmi,
            layer.context.problem.active_mask.as_deref(),
            layer.context.problem.material.saturation_magnetisation,
            cell_volume,
        );
        anisotropy_energy += local_anisotropy_energy;
        dmi_energy += local_dmi_energy;
        rotated_dmi_energy += local_rotated_dmi_energy;
        anisotropy_field.extend(local_anisotropy);
        dmi_field.extend(local_dmi);
        rotated_dmi_field.extend(local_rotated_dmi);

        let inv = if active_count > 0 {
            1.0 / active_count as f64
        } else {
            0.0
        };
        let m_weight = active_count as f64
            * cell_volume
            * layer.context.problem.material.saturation_magnetisation;
        per_object_scalars.insert(
            layer.magnet_name.clone(),
            std::collections::HashMap::from([
                ("e_ex".to_string(), local_exchange_energy),
                ("e_demag".to_string(), local_demag_energy),
                ("e_ext".to_string(), local_external_energy),
                ("e_ani".to_string(), local_anisotropy_energy),
                ("e_dmi".to_string(), local_dmi_energy),
                ("e_rotated_dmi".to_string(), local_rotated_dmi_energy),
                (
                    "e_total".to_string(),
                    local_exchange_energy
                        + local_demag_energy
                        + local_external_energy
                        + local_anisotropy_energy
                        + local_dmi_energy,
                ),
                ("mx".to_string(), mx_sum * inv),
                ("my".to_string(), my_sum * inv),
                ("mz".to_string(), mz_sum * inv),
                ("m_weight".to_string(), m_weight),
            ]),
        );
    }
    let max_dm_dt = max_rhs_norm_from_full(
        magnetization_full,
        effective_full,
        active_mask,
        native.combined_plan.material.damping,
        native.combined_plan.gyromagnetic_ratio,
        !llg_overdamped_uses_pure_damping(native.combined_plan.relaxation.as_ref()),
    );
    let max_h_eff = max_norm_from_full(effective_full, active_mask);
    let max_h_demag = max_norm_from_full(demag_full, active_mask);
    for values in per_object_scalars.values_mut() {
        values.insert("max_dm_dt".to_string(), max_dm_dt);
        values.insert("max_h_eff".to_string(), max_h_eff);
        values.insert("max_h_demag".to_string(), max_h_demag);
    }

    let magnetization = extract_native_stacked_field(magnetization_full, native);
    let effective_field = extract_native_stacked_field(effective_full, native);
    let torque_field = compute_torque_field(
        &magnetization,
        &effective_field,
        native.combined_plan.material.damping,
        !llg_overdamped_uses_pure_damping(native.combined_plan.relaxation.as_ref()),
    );
    let max_torque_apm = max_torque_residual_apm_from_field(&magnetization, &effective_field);

    Ok(StateObservables {
        magnetization,
        torque_field,
        exchange_field: extract_native_stacked_field(exchange_full, native),
        demag_field: extract_native_stacked_field(demag_full, native),
        external_field: extract_native_stacked_field(external_full, native),
        antenna_field: vec![[0.0, 0.0, 0.0]; cell_count],
        drive_field: vec![[0.0, 0.0, 0.0]; cell_count],
        effective_field,
        anisotropy_field,
        dmi_field,
        rotated_dmi_field,
        magnetoelastic_field: Vec::new(),
        cubic_anisotropy_field: Vec::new(),
        bulk_dmi_field: Vec::new(),
        oersted_field: Vec::new(),
        thermal_field: Vec::new(),
        exchange_energy,
        demag_energy,
        external_energy,
        drive_energy: 0.0,
        anisotropy_energy,
        dmi_energy,
        rotated_dmi_energy,
        total_energy: exchange_energy
            + demag_energy
            + external_energy
            + anisotropy_energy
            + dmi_energy,
        max_dm_dt,
        max_rhs_all_norm_per_s: max_dm_dt,
        max_h_eff,
        max_h_demag,
        max_torque_Apm: max_torque_apm,
        max_torque_all_Apm: max_torque_apm,
        per_object_scalars,
    })
}

fn extract_native_stacked_field(
    full_field: &[[f64; 3]],
    native: &NativeStackedCudaPlan,
) -> Vec<[f64; 3]> {
    let mut values = Vec::new();
    for layer in &native.layers {
        values.extend(extract_native_stacked_layer_field(
            full_field, native, layer,
        ));
    }
    values
}

fn extract_native_stacked_layer_field(
    full_field: &[[f64; 3]],
    native: &NativeStackedCudaPlan,
    layer: &NativeStackedLayer,
) -> Vec<[f64; 3]> {
    let global_grid = [
        native.global_grid[0] as usize,
        native.global_grid[1] as usize,
        native.global_grid[2] as usize,
    ];
    let mut values = Vec::new();
    for z in 0..layer.native_grid[2] {
        for y in 0..layer.native_grid[1] {
            for x in 0..layer.native_grid[0] {
                let gx = layer.offset[0] + x;
                let gy = layer.offset[1] + y;
                let gz = layer.offset[2] + z;
                let global_index = gz * global_grid[1] * global_grid[0] + gy * global_grid[0] + gx;
                values.push(full_field[global_index]);
            }
        }
    }
    values
}

fn field_energy_from_full(
    magnetization: &[[f64; 3]],
    field: &[[f64; 3]],
    active_mask: Option<&[bool]>,
    ms: f64,
    cell_volume: f64,
) -> f64 {
    let mut sum = 0.0;
    for index in 0..magnetization.len() {
        if active_mask.is_some_and(|mask| !mask[index]) {
            continue;
        }
        sum += -0.5 * MU0 * ms * dot(magnetization[index], field[index]) * cell_volume;
    }
    sum
}

fn external_field_energy_from_full(
    magnetization: &[[f64; 3]],
    field: &[[f64; 3]],
    active_mask: Option<&[bool]>,
    ms: f64,
    cell_volume: f64,
) -> f64 {
    let mut sum = 0.0;
    for index in 0..magnetization.len() {
        if active_mask.is_some_and(|mask| !mask[index]) {
            continue;
        }
        sum += -MU0 * ms * dot(magnetization[index], field[index]) * cell_volume;
    }
    sum
}

fn max_norm_from_full(values: &[[f64; 3]], active_mask: Option<&[bool]>) -> f64 {
    values
        .iter()
        .enumerate()
        .filter(|(index, _)| active_mask.is_none_or(|mask| mask[*index]))
        .map(|(_, value)| norm(*value))
        .fold(0.0, f64::max)
}

fn max_rhs_norm_from_full(
    magnetization: &[[f64; 3]],
    effective_field: &[[f64; 3]],
    active_mask: Option<&[bool]>,
    damping: f64,
    gyromagnetic_ratio: f64,
    precession_enabled: bool,
) -> f64 {
    magnetization
        .iter()
        .zip(effective_field.iter())
        .enumerate()
        .filter(|(index, _)| active_mask.is_none_or(|mask| mask[*index]))
        .map(|(_, (m, h))| {
            norm(llg_rhs_from_field(
                *m,
                *h,
                damping,
                gyromagnetic_ratio,
                precession_enabled,
            ))
        })
        .fold(0.0, f64::max)
}

fn current_time(states: &[ExchangeLlgState]) -> f64 {
    states
        .first()
        .map(|state| state.time_seconds)
        .unwrap_or(0.0)
}

fn current_time_single(states: &[LayerStateSingle]) -> f64 {
    states
        .first()
        .map(|state| state.time_seconds)
        .unwrap_or(0.0)
}

fn average_damping(contexts: &[LayerContext]) -> f64 {
    if contexts.is_empty() {
        return 0.0;
    }
    contexts
        .iter()
        .map(|context| context.problem.material.damping)
        .sum::<f64>()
        / contexts.len() as f64
}

fn flatten_layers(layers: &[Vec<[f64; 3]>]) -> Vec<[f64; 3]> {
    layers
        .iter()
        .flat_map(|layer| layer.iter().copied())
        .collect()
}

fn flatten_layers_single(states: &[LayerStateSingle]) -> Vec<[f64; 3]> {
    states
        .iter()
        .flat_map(|state| to_f64_vectors(&state.magnetization))
        .collect()
}

fn flatten_layers_single_f32(states: &[LayerStateSingle]) -> Vec<[f32; 3]> {
    states
        .iter()
        .flat_map(|state| state.magnetization.iter().copied())
        .collect()
}

fn multilayer_active_mask(plan: &FdmMultilayerPlanIR) -> Option<Vec<bool>> {
    if !plan
        .layers
        .iter()
        .any(|layer| layer.native_active_mask.is_some())
    {
        return None;
    }
    Some(
        plan.layers
            .iter()
            .flat_map(|layer| {
                layer.native_active_mask.as_deref().map_or_else(
                    || vec![true; layer.initial_magnetization.len()],
                    ToOwned::to_owned,
                )
            })
            .collect(),
    )
}

fn capture_frozen_spins_single(
    plan: &FdmMultilayerPlanIR,
    active_mask: Option<&[bool]>,
    states: &[LayerStateSingle],
) -> Result<Option<FrozenSpinsStateSingle>, RunError> {
    let Some(frozen) = plan.frozen_spins.as_ref() else {
        return Ok(None);
    };
    frozen.validate_intrinsic().map_err(|message| RunError {
        message: format!(
            "CUDA-assisted FP32 multilayer Frozen Spins plan is intrinsically invalid: {message}"
        ),
    })?;
    let reference = flatten_layers_single_f32(states);
    if frozen.frozen_mask.len() != reference.len() {
        return Err(RunError {
            message: format!(
                "CUDA-assisted FP32 multilayer Frozen Spins mask has {} entries, expected {}",
                frozen.frozen_mask.len(),
                reference.len()
            ),
        });
    }
    if let Some(active_mask) = active_mask {
        frozen
            .validate_against_active_mask(active_mask)
            .map_err(|message| RunError {
                message: format!(
                    "CUDA-assisted FP32 multilayer Frozen Spins active-domain validation failed: {message}"
                ),
            })?;
    }
    Ok(Some(FrozenSpinsStateSingle {
        mask: frozen.frozen_mask.clone(),
        reference,
    }))
}

fn restore_frozen_reference_by_layer_offsets(
    frozen: &fullmag_engine::FrozenSpinsState,
    layers: &mut [Vec<[f64; 3]>],
) -> Result<(), RunError> {
    let total_len = layers.iter().map(Vec::len).sum::<usize>();
    if total_len != frozen.len() {
        return Err(RunError {
            message: format!(
                "frozen_spins_multilayer_state_size_mismatch: flattened layer length {total_len} differs from frozen state length {}",
                frozen.len()
            ),
        });
    }
    let mut flat = flatten_layers(layers);
    frozen.restore_reference(&mut flat);
    let mut offset = 0usize;
    for layer in layers {
        let end = offset + layer.len();
        layer.copy_from_slice(&flat[offset..end]);
        offset = end;
    }
    Ok(())
}

fn zero_frozen_rhs_by_layer_offsets(
    frozen: &fullmag_engine::FrozenSpinsState,
    layers: &mut [Vec<[f64; 3]>],
) -> Result<(), RunError> {
    let total_len = layers.iter().map(Vec::len).sum::<usize>();
    if total_len != frozen.len() {
        return Err(RunError {
            message: format!(
                "frozen_spins_multilayer_rhs_size_mismatch: flattened layer length {total_len} differs from frozen state length {}",
                frozen.len()
            ),
        });
    }
    let mut offset = 0usize;
    for layer in layers {
        for value in layer {
            if frozen.mask()[offset] {
                *value = [0.0; 3];
            }
            offset += 1;
        }
    }
    Ok(())
}

fn precision_name(value: ExecutionPrecision) -> &'static str {
    match value {
        ExecutionPrecision::Single => "single",
        ExecutionPrecision::Double => "double",
    }
}

fn frozen_mask_sha256(mask: &[bool]) -> String {
    let mut hash = Sha256::new();
    hash.update((mask.len() as u64).to_le_bytes());
    hash.update(mask.iter().copied().map(u8::from).collect::<Vec<_>>());
    format!("{:x}", hash.finalize())
}

fn frozen_reference_sha256(mask: &[bool], reference: &[[f64; 3]]) -> String {
    let mut hash = Sha256::new();
    hash.update((mask.len() as u64).to_le_bytes());
    for (is_frozen, value) in mask.iter().zip(reference) {
        hash.update([u8::from(*is_frozen)]);
        if *is_frozen {
            for component in value {
                hash.update(component.to_bits().to_le_bytes());
            }
        }
    }
    format!("{:x}", hash.finalize())
}

fn zero_outside_active(values: &mut [[f64; 3]], active_mask: Option<&[bool]>) {
    let Some(mask) = active_mask else {
        return;
    };
    for (value, active) in values.iter_mut().zip(mask.iter()) {
        if !active {
            *value = [0.0, 0.0, 0.0];
        }
    }
}

fn zero_vectors(count: usize) -> Vec<[f64; 3]> {
    vec![[0.0, 0.0, 0.0]; count]
}

fn zero_outside_active_f32(values: &mut [[f32; 3]], active_mask: Option<&[bool]>) {
    let Some(mask) = active_mask else {
        return;
    };
    for (value, active) in values.iter_mut().zip(mask.iter()) {
        if !active {
            *value = [0.0, 0.0, 0.0];
        }
    }
}

fn zero_vectors_f32(count: usize) -> Vec<[f32; 3]> {
    vec![[0.0, 0.0, 0.0]; count]
}

fn llg_rhs_for_layer(
    context: &LayerContext,
    magnetization: &[[f64; 3]],
    field: &[[f64; 3]],
) -> Vec<[f64; 3]> {
    magnetization
        .iter()
        .zip(field.iter())
        .map(|(m, h)| {
            llg_rhs_from_field(
                *m,
                *h,
                context.problem.material.damping,
                context.problem.dynamics.gyromagnetic_ratio,
                context.problem.dynamics.precession_enabled,
            )
        })
        .collect()
}

fn llg_rhs_for_layer_f32(
    context: &LayerContext,
    magnetization: &[[f32; 3]],
    field: &[[f32; 3]],
) -> Vec<[f32; 3]> {
    let damping = context.problem.material.damping as f32;
    let gyromagnetic_ratio = context.problem.dynamics.gyromagnetic_ratio as f32;
    magnetization
        .iter()
        .zip(field.iter())
        .map(|(m, h)| {
            llg_rhs_from_field_f32(
                *m,
                *h,
                damping,
                gyromagnetic_ratio,
                context.problem.dynamics.precession_enabled,
            )
        })
        .collect()
}

fn llg_rhs_from_field(
    magnetization: [f64; 3],
    field: [f64; 3],
    damping: f64,
    gyromagnetic_ratio: f64,
    precession_enabled: bool,
) -> [f64; 3] {
    let gamma_bar = gyromagnetic_ratio / (1.0 + damping * damping);
    let precession = cross(magnetization, field);
    let damping_term = cross(magnetization, precession);
    let precession_term = if precession_enabled {
        precession
    } else {
        [0.0, 0.0, 0.0]
    };
    scale(
        add(precession_term, scale(damping_term, damping)),
        -gamma_bar,
    )
}

fn llg_rhs_from_field_f32(
    magnetization: [f32; 3],
    field: [f32; 3],
    damping: f32,
    gyromagnetic_ratio: f32,
    precession_enabled: bool,
) -> [f32; 3] {
    let gamma_bar = gyromagnetic_ratio / (1.0 + damping * damping);
    let precession = cross_f32(magnetization, field);
    let damping_term = cross_f32(magnetization, precession);
    let precession_term = if precession_enabled {
        precession
    } else {
        [0.0, 0.0, 0.0]
    };
    scale_f32(
        add_f32(precession_term, scale_f32(damping_term, damping)),
        -gamma_bar,
    )
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn add_f32(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn sub_f32(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(v: [f64; 3], factor: f64) -> [f64; 3] {
    [v[0] * factor, v[1] * factor, v[2] * factor]
}

fn scale_f32(v: [f32; 3], factor: f32) -> [f32; 3] {
    [v[0] * factor, v[1] * factor, v[2] * factor]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn cross_f32(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn dot_f32(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(v: [f64; 3]) -> f64 {
    dot(v, v).sqrt()
}

fn norm_f32(v: [f32; 3]) -> f32 {
    dot_f32(v, v).sqrt()
}

fn max_norm(values: &[[f64; 3]]) -> f64 {
    values.iter().map(|value| norm(*value)).fold(0.0, f64::max)
}

fn max_norm_f32(values: &[[f32; 3]]) -> f64 {
    values
        .iter()
        .map(|value| norm_f32(*value) as f64)
        .fold(0.0, f64::max)
}

fn normalized_f32(v: [f32; 3]) -> Result<[f32; 3], String> {
    let length = norm_f32(v);
    if length <= 1e-20 {
        if v == [0.0, 0.0, 0.0] {
            return Ok(v);
        }
        return Err("magnetization vector collapsed to zero during multilayer step".to_string());
    }
    Ok([v[0] / length, v[1] / length, v[2] / length])
}

fn to_f32_vectors(values: &[[f64; 3]]) -> Vec<[f32; 3]> {
    values
        .iter()
        .map(|value| [value[0] as f32, value[1] as f32, value[2] as f32])
        .collect()
}

fn to_f64_vectors(values: &[[f32; 3]]) -> Vec<[f64; 3]> {
    values
        .iter()
        .map(|value| [value[0] as f64, value[1] as f64, value[2] as f64])
        .collect()
}

fn observe_context_f32(
    context: &LayerContext,
    magnetization: &[[f32; 3]],
) -> Result<EffectiveFieldObservables, RunError> {
    let state = context
        .problem
        .new_state(to_f64_vectors(magnetization))
        .map_err(|error| RunError {
            message: format!(
                "temporary single-precision observables state for magnet '{}': {}",
                context.magnet_name, error
            ),
        })?;
    context.problem.observe(&state).map_err(|error| RunError {
        message: format!(
            "single-precision local observables for magnet '{}': {}",
            context.magnet_name, error
        ),
    })
}

fn field_energy_from_vectors_f32(
    magnetization: &[[f32; 3]],
    field: &[[f32; 3]],
    prefactor: f64,
) -> f64 {
    magnetization
        .iter()
        .zip(field.iter())
        .map(|(m, h)| prefactor * dot_f32(*m, *h) as f64)
        .sum()
}

#[cfg(all(test, feature = "cuda"))]
mod tests {
    use super::*;
    use crate::fdm::cpu::multilayer_reference;
    use fullmag_ir::{
        FdmGridCertificateIR, RelaxationAlgorithmIR, RelaxationControlIR,
        ResolvedFrozenSpinsPlanIR, SelectionAuthoredFingerprintIR, SelectionCertificateIR,
        RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION, SELECTION_CERTIFICATE_SCHEMA_VERSION,
    };

    #[test]
    fn accepted_step_autosave_fields_dedupe_output_capture_by_name_and_time() {
        let time = 2.0e-12;
        let schedules = vec![crate::schedules::OutputSchedule {
            name: "m".to_string(),
            every_seconds: 1.0e-12,
            next_time: 3.0e-12,
            last_sampled_time: Some(time),
        }];

        assert!(output_field_was_sampled_at("m", time, &schedules));
        assert!(!output_field_was_sampled_at("m", time + 5.0e-19, &schedules));
        assert!(!output_field_was_sampled_at("m", 3.0e-12, &schedules));
        assert!(!output_field_was_sampled_at(
            "H_rotated_dmi",
            time,
            &schedules
        ));
    }

    fn frozen_plan_for_mask(mask: Vec<bool>, grid_fingerprint: &str) -> ResolvedFrozenSpinsPlanIR {
        let frozen_dof_count = mask.iter().filter(|is_frozen| **is_frozen).count() as u64;
        let active_dof_count = mask.len() as u64;
        let free_dof_count = active_dof_count - frozen_dof_count;
        let mask_sha256 = frozen_mask_sha256(&mask);
        let certificate = SelectionCertificateIR {
            schema_version: SELECTION_CERTIFICATE_SCHEMA_VERSION.to_string(),
            evaluator_id: "test.multilayer.frozen_spins".to_string(),
            constraint_ids: vec!["multilayer-test".to_string()],
            authored_fingerprints: vec![SelectionAuthoredFingerprintIR {
                constraint_id: "multilayer-test".to_string(),
                selector_sha256: "a".repeat(64),
            }],
            raw_candidate_dof_count: frozen_dof_count,
            inactive_candidate_dof_count: 0,
            active_dof_count,
            frozen_dof_count,
            free_dof_count,
            bounds_m: None,
            grid_or_mesh_fingerprint: grid_fingerprint.to_string(),
            source_state_revision: Some(7),
            mask_sha256: mask_sha256.clone(),
            resolved_reference_sha256: "c".repeat(64),
            warnings: Vec::new(),
        };
        ResolvedFrozenSpinsPlanIR {
            schema_version: RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION.to_string(),
            constraint_ids: vec!["multilayer-test".to_string()],
            frozen_mask: mask,
            active_dof_count,
            frozen_dof_count,
            free_dof_count,
            mask_sha256,
            grid_or_mesh_fingerprint: grid_fingerprint.to_string(),
            source_state_revision: Some(7),
            all_active_dofs_frozen: active_dof_count > 0 && free_dof_count == 0,
            certificate,
        }
    }

    #[test]
    fn assisted_multilayer_telemetry_counts_vector_roundtrips() {
        let mut counters = CudaTransferCounters::default();
        counters.record_h2d_vector(16, std::mem::size_of::<f64>());
        counters.record_h2d_vector(16, std::mem::size_of::<f32>());
        counters.record_d2h_vector(16, std::mem::size_of::<f64>());
        counters.record_d2h_vector(16, std::mem::size_of::<f32>());

        let telemetry = counters.assisted_telemetry();
        assert_eq!(telemetry.execution_shape, "cuda_assisted_multilayer");
        assert_eq!(
            telemetry.data_residency,
            "host_authoritative_with_cuda_field_roundtrips"
        );
        assert_eq!(telemetry.h2d_transfer_count, 2);
        assert_eq!(telemetry.d2h_transfer_count, 2);
        assert_eq!(telemetry.h2d_bytes, 576);
        assert_eq!(telemetry.d2h_bytes, 576);
    }

    #[test]
    fn assisted_multilayer_provenance_exposes_measured_transfer_telemetry() {
        let mut counters = CudaTransferCounters::default();
        counters.record_h2d_vector(16, std::mem::size_of::<f64>());
        counters.record_d2h_vector(16, std::mem::size_of::<f64>());

        let provenance = assisted_multilayer_provenance(
            &make_plan(false, ExecutionPrecision::Double),
            None,
            false,
            counters,
            None,
        )
        .expect("assisted plan should resolve a provenance contract");
        let telemetry = provenance
            .fdm_multilayer_transfer_telemetry
            .expect("assisted execution must expose transfer telemetry");

        assert_eq!(telemetry.execution_shape, "cuda_assisted_multilayer");
        assert_eq!(
            telemetry.data_residency,
            "host_authoritative_with_cuda_field_roundtrips"
        );
        assert_eq!(telemetry.h2d_transfer_count, 1);
        assert_eq!(telemetry.d2h_transfer_count, 1);
        assert_eq!(telemetry.h2d_bytes, 384);
        assert_eq!(telemetry.d2h_bytes, 384);
    }

    #[test]
    fn fdm_fft_device_resident_multilayer_provenance_records_cufft_execution() {
        let provenance = device_resident_multilayer_provenance(
            &make_plan(true, ExecutionPrecision::Double),
            None,
            None,
            DeviceResidentMultilayerTransferCounters::default(),
            None,
        )
        .expect("device-resident plan should resolve cuFFT provenance");
        let receipt = provenance
            .fdm_fft_execution
            .expect("demag execution must publish an FFT receipt");

        assert_eq!(receipt.requested_backend, "auto");
        assert_eq!(receipt.resolved_backend, "cufft");
        assert_eq!(receipt.executed_backend, "cufft");
    }

    #[test]
    fn fdm_fft_assisted_multilayer_provenance_records_rustfft_execution() {
        let provenance = assisted_multilayer_provenance(
            &make_plan(true, ExecutionPrecision::Double),
            None,
            false,
            CudaTransferCounters::default(),
            None,
        )
        .expect("assisted plan should resolve RustFFT provenance");
        let receipt = provenance
            .fdm_fft_execution
            .expect("demag execution must publish an FFT receipt");

        assert_eq!(receipt.requested_backend, "auto");
        assert_eq!(receipt.resolved_backend, "rustfft");
        assert_eq!(receipt.executed_backend, "rustfft");
    }

    fn manufactured_rhs_single(state: &[Vec<[f32; 3]>]) -> Result<Vec<Vec<[f32; 3]>>, RunError> {
        Ok(state
            .iter()
            .map(|layer| {
                layer
                    .iter()
                    .map(|m| [m[1] + 0.25 * m[0], -0.5 * m[0] + m[2], m[0] - 0.2 * m[2]])
                    .collect()
            })
            .collect())
    }

    #[test]
    fn staged_single_precision_executes_requested_tableau() {
        let initial = vec![vec![[1.0_f32, 0.0, 0.0]]];
        let heun = explicit_rk_step_single(
            &initial,
            0.2,
            IntegratorChoice::Heun,
            manufactured_rhs_single,
        )
        .expect("Heun step");
        let rk4 = explicit_rk_step_single(
            &initial,
            0.2,
            IntegratorChoice::Rk4,
            manufactured_rhs_single,
        )
        .expect("RK4 step");
        let rk23 = explicit_rk_step_single(
            &initial,
            0.2,
            IntegratorChoice::Rk23,
            manufactured_rhs_single,
        )
        .expect("RK23 step");

        for (actual, expected) in [
            (&heun, [0.98021667, -0.07564913, 0.18290020]),
            (&rk4, [0.98012969, -0.07565319, 0.18336407]),
            (&rk23, [0.98013383, -0.07563269, 0.18335039]),
        ] {
            for component in 0..3 {
                assert!((actual[0][0][component] - expected[component]).abs() < 2.0e-6);
            }
        }
        assert_ne!(heun, rk4);
        assert_ne!(heun, rk23);
        assert_ne!(rk4, rk23);
    }

    fn populate_kernel_summary(
        plan: &mut FdmMultilayerPlanIR,
        admission_model: fullmag_fdm_demag::KernelAdmissionModel,
    ) {
        if let Ok(estimate) = fullmag_plan::resolve_multilayer_kernel_memory(
            &plan.mode,
            plan.common_cells,
            &plan.layers,
            plan.precision,
            plan.enable_demag,
            admission_model,
        ) {
            plan.planner_summary.estimated_pair_kernels =
                estimate.catalog.pair_bindings.len() as u32;
            plan.planner_summary.estimated_unique_kernels = estimate.catalog.keys.len() as u32;
            plan.planner_summary.estimated_kernel_bytes = estimate.accounting.admission_bytes;
        }
    }

    fn with_cpu_kernel_summary(plan: &FdmMultilayerPlanIR) -> FdmMultilayerPlanIR {
        let mut cpu_plan = plan.clone();
        populate_kernel_summary(
            &mut cpu_plan,
            fullmag_fdm_demag::KernelAdmissionModel::CpuFp64Catalog,
        );
        cpu_plan
    }

    fn make_plan(enable_demag: bool, precision: ExecutionPrecision) -> FdmMultilayerPlanIR {
        let mut plan = FdmMultilayerPlanIR {
            mode: "three_d".to_string(),
            common_cells: [4, 4, 1],
            requested_common_cell_size: None,
            grid_certificate: None,
            resolved_periodic_images: None,
            layers: vec![
                FdmLayerPlanIR {
                    rotated_interfacial_dmi: None,
                    magnet_name: "free".to_string(),
                    layer_id: "layer:free".to_string(),
                    object_id: "free".to_string(),
                    native_grid: [4, 4, 1],
                    native_cell_size: [2e-9, 2e-9, 1e-9],
                    native_origin: [-4e-9, -4e-9, 0.0],
                    native_active_mask: None,
                    native_region_mask: None,
                    native_region_legend: None,
                    initial_magnetization: vec![[1.0, 0.0, 0.0]; 16],
                    material: FdmMaterialIR {
                        name: "Py".to_string(),
                        saturation_magnetisation: 800e3,
                        exchange_stiffness: 13e-12,
                        damping: 0.1,
                        ..Default::default()
                    },
                    convolution_grid: [4, 4, 1],
                    convolution_cell_size: [2e-9, 2e-9, 1e-9],
                    convolution_origin: [-4e-9, -4e-9, 0.0],
                    transfer_kind: "identity".to_string(),
                },
                FdmLayerPlanIR {
                    rotated_interfacial_dmi: None,
                    magnet_name: "ref".to_string(),
                    layer_id: "layer:ref".to_string(),
                    object_id: "ref".to_string(),
                    native_grid: [4, 4, 1],
                    native_cell_size: [2e-9, 2e-9, 1e-9],
                    native_origin: [-4e-9, -4e-9, 3e-9],
                    native_active_mask: None,
                    native_region_mask: None,
                    native_region_legend: None,
                    initial_magnetization: vec![[0.0, 1.0, 0.0]; 16],
                    material: FdmMaterialIR {
                        name: "Py".to_string(),
                        saturation_magnetisation: 800e3,
                        exchange_stiffness: 13e-12,
                        damping: 0.1,
                        ..Default::default()
                    },
                    convolution_grid: [4, 4, 1],
                    convolution_cell_size: [2e-9, 2e-9, 1e-9],
                    convolution_origin: [-4e-9, -4e-9, 3e-9],
                    transfer_kind: "identity".to_string(),
                },
            ],
            frozen_spins: None,
            enable_exchange: true,
            enable_demag,
            fft: None,
            external_field: None,
            interfacial_dmi: None,
            dmi_interface_normal: None,
            rotated_interfacial_dmi: None,
            bulk_dmi: None,
            gyromagnetic_ratio: 2.211e5,
            precision,
            precision_policy: fullmag_ir::FdmPrecisionPolicyIR::resolve(precision),
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            periodicity: None,
            integrator: IntegratorChoice::Heun,
            fixed_timestep: Some(1e-13),
            field_refresh: None,
            relaxation: Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::LlgOverdamped,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-4),
                    energy_tolerance_j: None,
                    max_steps: Some(10),
                    max_relaxation_time_s: None,
                },
            }),
            elastodynamics: None,
            interlayer_couplings: Vec::new(),
            exchange_bias_interfaces: Vec::new(),
            interfacial_anisotropies: Vec::new(),
            mtj_transport: None,
            mtj_circuit: None,
            tier2_spin_transport: None,
            planner_summary: fullmag_ir::FdmMultilayerSummaryIR {
                requested_strategy: "multilayer_convolution".to_string(),
                selected_strategy: "multilayer_convolution".to_string(),
                requested_mode: "three_d".to_string(),
                resolved_mode: "three_d".to_string(),
                eligibility: "eligible".to_string(),
                estimated_pair_kernels: 4,
                estimated_unique_kernels: 3,
                estimated_kernel_bytes: 0,
                warnings: Vec::new(),
            },
            voronoi_realizations: Vec::new(),
            temperature: None,
            thermal_seed_config: None,
        };
        let admission_model = cuda_multilayer_kernel_admission_model(&plan);
        populate_kernel_summary(&mut plan, admission_model);
        plan
    }

    fn make_assisted_plan(
        enable_demag: bool,
        precision: ExecutionPrecision,
    ) -> FdmMultilayerPlanIR {
        let mut plan = make_plan(enable_demag, precision);
        plan.layers[1].material.name = "Py_variant".to_string();
        let admission_model = cuda_multilayer_kernel_admission_model(&plan);
        populate_kernel_summary(&mut plan, admission_model);
        plan
    }

    fn make_auto_plan(enable_demag: bool, precision: ExecutionPrecision) -> FdmMultilayerPlanIR {
        let mut plan = make_plan(enable_demag, precision);
        plan.planner_summary.requested_strategy = "auto".to_string();
        let admission_model = cuda_multilayer_kernel_admission_model(&plan);
        populate_kernel_summary(&mut plan, admission_model);
        plan
    }

    fn certify_plan(plan: &mut FdmMultilayerPlanIR) {
        let topology_tokens = fullmag_ir::fdm_multilayer_topology_tokens(&plan.mode, &plan.layers);
        let origin = plan
            .layers
            .iter()
            .fold([f64::INFINITY; 3], |mut origin, layer| {
                for axis in 0..3 {
                    origin[axis] = origin[axis].min(layer.native_origin[axis]);
                }
                origin
            });
        let cell = plan.layers[0].convolution_cell_size;
        let cost = fullmag_plan::checked_fdm_grid_cost(
            plan.common_cells,
            fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
        )
        .expect("test grid cost");
        plan.grid_certificate = Some(
            FdmGridCertificateIR::new_with_topology_tokens(
                origin,
                plan.common_cells,
                cell,
                cost.cells,
                cost.estimated_bytes,
                None,
                &topology_tokens,
            )
            .expect("test grid certificate"),
        );
    }

    fn make_bounded_device_resident_plan() -> FdmMultilayerPlanIR {
        let mut plan = make_plan(true, ExecutionPrecision::Double);
        plan.mode = "three_d".to_string();
        plan.planner_summary.requested_mode = "three_d".to_string();
        plan.planner_summary.resolved_mode = "three_d".to_string();
        certify_plan(&mut plan);
        plan
    }

    #[test]
    fn device_resident_cuda_multilayer_lane_accepts_bounded_fp64_fp32_two_d_and_push_pull() {
        validate_device_resident_cuda_multilayer_lane(&make_bounded_device_resident_plan())
            .expect("bounded FP64 Heun identity/common-grid plan must be eligible");

        let mut no_demag = make_bounded_device_resident_plan();
        no_demag.enable_demag = false;
        assert!(validate_device_resident_cuda_multilayer_lane(&no_demag)
            .unwrap_err()
            .message
            .contains("requires_demag"));

        let mut fp32 = make_bounded_device_resident_plan();
        fp32.precision = ExecutionPrecision::Single;
        fp32.precision_policy = fullmag_ir::FdmPrecisionPolicyIR::resolve(ExecutionPrecision::Single);
        validate_device_resident_cuda_multilayer_lane(&fp32)
            .expect("bounded uniform non-thermal non-MTJ FP32 Heun plan must be eligible");

        let mut fp32_thermal = fp32.clone();
        fp32_thermal.temperature = Some(300.0);
        assert!(validate_device_resident_cuda_multilayer_lane(&fp32_thermal)
            .unwrap_err()
            .message
            .contains("fp32_not_qualified"));

        for integrator in [IntegratorChoice::Rk4, IntegratorChoice::Rk23] {
            let mut unsupported = make_bounded_device_resident_plan();
            unsupported.integrator = integrator;
            assert!(validate_device_resident_cuda_multilayer_lane(&unsupported)
                .unwrap_err()
                .message
                .contains("integrator_not_qualified"));
        }

        let mut adaptive = make_bounded_device_resident_plan();
        adaptive.fixed_timestep = None;
        assert!(validate_device_resident_cuda_multilayer_lane(&adaptive)
            .unwrap_err()
            .message
            .contains("integrator_not_qualified"));

        let mut push_pull = make_bounded_device_resident_plan();
        push_pull.layers[0].transfer_kind = "push_pull".to_string();
        push_pull.layers[0].native_origin[0] += 0.5e-9;
        certify_plan(&mut push_pull);
        validate_device_resident_cuda_multilayer_lane(&push_pull)
            .expect("open-boundary shifted volume-weighted push_pull plan must be eligible");

        let mut non_common = make_bounded_device_resident_plan();
        non_common.layers[0].convolution_grid[0] -= 1;
        assert!(validate_device_resident_cuda_multilayer_lane(&non_common)
            .unwrap_err()
            .message
            .contains("identity_common_grid_required"));

        let mut two_d = make_bounded_device_resident_plan();
        two_d.mode = "two_d_stack".to_string();
        two_d.planner_summary.requested_mode = "two_d_stack".to_string();
        two_d.planner_summary.resolved_mode = "two_d_stack".to_string();
        two_d.layers[1].native_cell_size[2] = 2e-9;
        certify_plan(&mut two_d);
        validate_device_resident_cuda_multilayer_lane(&two_d)
            .expect("two_d_stack with nz=1 and unequal native h_z must be eligible");

        let mut bad_mode = make_bounded_device_resident_plan();
        bad_mode.mode = "unsupported_mode".to_string();
        bad_mode.planner_summary.resolved_mode = "unsupported_mode".to_string();
        assert!(validate_device_resident_cuda_multilayer_lane(&bad_mode)
            .unwrap_err()
            .message
            .contains("mode_not_qualified"));
    }

    #[test]
    fn device_resident_cuda_multilayer_lane_routes_spatial_material_fields_to_v2_fp64() {
        let mut plan = make_bounded_device_resident_plan();
        plan.planner_summary.requested_strategy = "auto".to_string();
        plan.integrator = IntegratorChoice::Rk4;
        plan.layers[0].material.ms_field = Some(vec![800e3; 16]);
        let admission_model = cuda_multilayer_kernel_admission_model(&plan);
        assert_eq!(
            admission_model,
            fullmag_fdm_demag::KernelAdmissionModel::CudaAbiV2PairPayload
        );
        populate_kernel_summary(&mut plan, admission_model);
        validate_device_resident_cuda_multilayer_lane(&plan)
            .expect("FP64 Rk4 spatial-material multilayer plan must use v2 device-resident lane");

        let mut fp32 = plan.clone();
        fp32.precision = ExecutionPrecision::Single;
        fp32.precision_policy = fullmag_ir::FdmPrecisionPolicyIR::resolve(ExecutionPrecision::Single);
        assert!(validate_device_resident_cuda_multilayer_lane(&fp32)
            .unwrap_err()
            .message
            .contains("fdm_cuda_device_resident_multilayer_fp32_not_qualified"));
    }

    #[test]
    fn projected_bb_uses_pair_payload_and_bypasses_only_the_llg_fixed_heun_gate() {
        let mut plan = make_bounded_device_resident_plan();
        plan.planner_summary.requested_strategy = "auto".to_string();
        plan.integrator = IntegratorChoice::Rk23;
        plan.fixed_timestep = None;
        plan.relaxation = Some(fullmag_ir::RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1e-3),
                energy_tolerance_j: None,
                max_steps: Some(4),
                max_relaxation_time_s: None,
            },
        });

        let admission_model = cuda_multilayer_kernel_admission_model(&plan);
        assert_eq!(
            admission_model,
            fullmag_fdm_demag::KernelAdmissionModel::CudaAbiV2PairPayload,
            "BB must retain the pair-payload operator even for identity grids"
        );
        let estimate = fullmag_plan::resolve_multilayer_kernel_memory(
            &plan.mode,
            plan.common_cells,
            &plan.layers,
            plan.precision,
            plan.enable_demag,
            admission_model,
        )
        .expect("pair-payload kernel catalog");
        plan.planner_summary.estimated_pair_kernels = estimate.catalog.pair_bindings.len() as u32;
        plan.planner_summary.estimated_unique_kernels = estimate.catalog.keys.len() as u32;
        plan.planner_summary.estimated_kernel_bytes = estimate.accounting.admission_bytes;

        assert!(fullmag_plan::fdm_multilayer_cuda_projected_bb_error(&plan).is_none());
        validate_cuda_multilayer_execution_contract(&plan)
            .expect("BB keeps geometry, material, and certificate validation");
        validate_accepted_fdm_multilayer_cuda_lane(&plan)
            .expect("BB acceptance must not be routed through fixed-Heun D-07 checks");
        assert!(validate_device_resident_cuda_multilayer_lane(&plan)
            .unwrap_err()
            .message
            .contains("integrator_not_qualified"));
        validate_accepted_multilayer_observation_cuda_lane(&plan, "cuda_native_multilayer_convolution")
            .expect("accepted BB Airbox observation is independent of the LLG integrator");
        for engine in ["cuda_native_multilayer_single_grid", "cuda_assisted_multilayer", "unknown"] {
            assert!(validate_accepted_multilayer_observation_cuda_lane(&plan, engine).is_err(),
                "BB must retain its accepted pair-payload engine: {engine}");
        }
        let mut invalid = plan.clone();
        invalid.grid_certificate = None;
        assert!(validate_accepted_multilayer_observation_cuda_lane(&invalid,
            "cuda_native_multilayer_convolution").is_err());
        let mut invalid = plan.clone();
        invalid.precision = ExecutionPrecision::Single;
        assert!(validate_accepted_multilayer_observation_cuda_lane(&invalid,
            "cuda_native_multilayer_convolution").is_err());
    }

    #[test]
    fn periodic_airbox_requires_full_aligned_period_and_embeds_only_active_sources() {
        use crate::fdm::cpu::airbox_observation::AirboxObservationTarget;
        use fullmag_ir::{AxisBoundary, FdmDemagPeriodicityIR, FdmPeriodicityIR};

        let mut plan = make_bounded_device_resident_plan();
        plan.relaxation.as_mut().unwrap().algorithm = RelaxationAlgorithmIR::ProjectedGradientBb;
        let periodicity = FdmPeriodicityIR {
            axes: [AxisBoundary::Periodic, AxisBoundary::Periodic, AxisBoundary::Open],
            demag: FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some([2, 3, 0]),
        };
        plan.resolved_periodic_images = periodicity
            .resolve_periodic_images(plan.common_cells, plan.precision)
            .unwrap();
        plan.periodicity = Some(periodicity);
        let target = AirboxObservationTarget {
            shape: [4, 4, 7],
            spacing_m: [2e-9, 2e-9, 1e-9],
            origin_m: [-4e-9, -4e-9, -1e-9],
            padding_cells_above_below: [2, 1],
            source_shape: [4, 4, 4],
            source_spacing_m: [2e-9, 2e-9, 1e-9],
        };
        let observation = periodic_airbox_observation(&plan, &target, [4, 4, 7])
            .unwrap().unwrap();
        assert_eq!(observation.workspace.padded_counts, [4, 4, 14]);
        assert_eq!(observation.workspace.resolved_image_counts, [2, 3, 0]);
        assert_eq!(observation.source_offsets, [[0, 0, 1], [0, 0, 4]]);

        let mut projected = vec![[0.0; 3]; 4 * 4 * 7];
        embed_periodic_airbox_source(
            &mut projected, target.shape, [2, 1, 1], [1, 1, 4],
            &[[1.0, 2.0, 3.0], [500.0; 3]], Some(&[true, false]),
        );
        assert_eq!(projected[69], [1.0, 2.0, 3.0]);
        assert_eq!(projected.iter().filter(|value| **value != [0.0; 3]).count(), 1);

        for (invalid, grid) in [
            (AirboxObservationTarget { shape: [5, 4, 7], ..target.clone() }, [5, 4, 7]),
            (AirboxObservationTarget { origin_m: [-3e-9, -4e-9, -1e-9], ..target.clone() }, [4, 4, 7]),
            (AirboxObservationTarget { origin_m: [-4e-9, -4e-9, -0.5e-9], ..target.clone() }, [4, 4, 7]),
            (AirboxObservationTarget { shape: [4, 4, 4], ..target.clone() }, [4, 4, 4]),
        ] {
            assert!(periodic_airbox_observation(&plan, &invalid, grid).is_err());
        }
        let mut invalid = plan.clone();
        invalid.resolved_periodic_images.as_mut().unwrap().resolved_image_counts[2] = 1;
        assert!(periodic_airbox_observation(&invalid, &target, [4, 4, 7]).is_err());
        invalid.periodicity.as_mut().unwrap().axes[2] = AxisBoundary::Periodic;
        assert!(periodic_airbox_observation(&invalid, &target, [4, 4, 7]).is_err());
    }

    #[test]
    fn periodic_airbox_does_not_round_fractional_offsets_at_large_origins() {
        let origin = 1e14;
        assert_eq!(aligned_airbox_cell_offset(origin, origin, 1.0, 4, 4), Some(0));
        assert_eq!(aligned_airbox_cell_offset(origin + 2.0, origin, 1.0, 4, 6), Some(2));
        assert_eq!(aligned_airbox_cell_offset(origin + 0.25, origin, 1.0, 4, 4), None);
        assert_eq!(aligned_airbox_cell_offset(origin + 2.25, origin, 1.0, 4, 6), None);
    }

    #[test]
    fn airbox_observation_preserves_llg_engine_and_integrator_guards() {
        let plan = make_bounded_device_resident_plan();
        validate_accepted_multilayer_observation_cuda_lane(&plan, "cuda_native_multilayer_convolution")
            .expect("fixed-step Heun retains its qualified observation lane");
        for engine in ["cuda_native_multilayer_single_grid", "cuda_assisted_multilayer", "unknown"] {
            assert!(validate_accepted_multilayer_observation_cuda_lane(&plan, engine).is_err());
        }
        let mut adaptive = plan.clone();
        adaptive.fixed_timestep = None;
        assert!(validate_accepted_multilayer_observation_cuda_lane(&adaptive,
            "cuda_native_multilayer_convolution").is_err());
    }

    #[test]
    fn device_resident_provenance_reports_canonical_engine_and_snapshot_transfers() {
        let plan = make_bounded_device_resident_plan();
        let mut counters = DeviceResidentMultilayerTransferCounters::new(
            plan.layers.len(),
            std::mem::size_of::<f64>(),
        );
        for layer in &plan.layers {
            counters.record_setup_h2d_vector(layer.initial_magnetization.len());
            for _ in 0..6 {
                counters.record_observed_snapshot_d2h_vector(layer.initial_magnetization.len());
            }
        }
        counters.finish_host_snapshot();

        let provenance = device_resident_multilayer_provenance(&plan, None, None, counters, None)
            .expect("bounded device-resident provenance must resolve");
        assert_eq!(
            provenance.execution_engine,
            "cuda_native_multilayer_convolution"
        );
        let telemetry = provenance
            .fdm_multilayer_transfer_telemetry
            .expect("device-resident lane must expose observed snapshot transfers");
        assert_eq!(
            telemetry.execution_shape,
            "cuda_native_multilayer_convolution"
        );
        assert_eq!(
            telemetry.data_residency,
            "device_resident_with_observed_host_snapshots"
        );
        assert_eq!(telemetry.layer_count, plan.layers.len() as u64);
        assert_eq!(telemetry.host_snapshot_count, 1);
        assert_eq!(telemetry.payload_precision, "double");
        assert_eq!(telemetry.scalar_bytes, std::mem::size_of::<f64>() as u64);
        assert_eq!(telemetry.setup_h2d_transfer_count, plan.layers.len() as u64);
        assert_eq!(
            telemetry.observed_snapshot_d2h_transfer_count,
            plan.layers.len() as u64 * 6
        );
        assert_eq!(telemetry.warm_step_h2d_transfer_count, 0);
        assert_eq!(telemetry.warm_step_h2d_bytes, 0);
        assert_eq!(telemetry.warm_step_d2h_transfer_count, 0);
        assert_eq!(telemetry.warm_step_d2h_bytes, 0);
        assert_eq!(telemetry.h2d_transfer_count, plan.layers.len() as u64);
        assert_eq!(telemetry.h2d_bytes, telemetry.setup_h2d_bytes);
        assert_eq!(telemetry.d2h_transfer_count, plan.layers.len() as u64 * 6);
        assert_eq!(telemetry.d2h_bytes, telemetry.observed_snapshot_d2h_bytes);
    }

    #[test]
    fn device_resident_snapshot_transfer_count_matches_rotated_dmi_presence() {
        assert_eq!(observed_snapshot_vector_field_count(false), 6);
        assert_eq!(observed_snapshot_vector_field_count(true), 7);
    }

    #[test]
    fn device_resident_snapshot_effective_field_is_canonical_term_sum() {
        let h_ex = vec![[1.0, 2.0, 3.0], [0.5, -1.0, 0.0]];
        let h_demag = vec![[4.0, 5.0, 6.0], [1.5, 2.0, -3.0]];
        let h_ext = vec![[7.0, 8.0, 9.0], [0.0, 4.0, 1.0]];
        let h_ani = vec![[10.0, 11.0, 12.0], [-2.0, 0.0, 3.0]];
        let h_dmi = vec![[13.0, 14.0, 15.0], [5.0, -4.0, 2.0]];
        let h_rotated_dmi = vec![[16.0, 17.0, 18.0], [0.5, -1.0, -2.0]];
        let native = vec![[51.0, 57.0, 63.0], [5.5, 0.0, 1.0]];

        let canonical = canonical_snapshot_effective_field(
            &native,
            &[&h_ex, &h_demag, &h_ext, &h_ani, &h_dmi, &h_rotated_dmi],
            ExecutionPrecision::Double,
            "layer-a",
        )
        .expect("native H_eff matching all active field terms must be accepted");
        assert_eq!(canonical, native);

        let mut inconsistent = native;
        inconsistent[1][2] += 1.0;
        assert!(canonical_snapshot_effective_field(
            &inconsistent,
            &[&h_ex, &h_demag, &h_ext, &h_ani, &h_dmi, &h_rotated_dmi],
            ExecutionPrecision::Double,
            "layer-a",
        )
        .unwrap_err()
        .message
        .contains("H_eff mismatch"));
    }

    #[test]
    fn cuda_assisted_entry_rejects_adaptive_before_cuda_probe() {
        let mut plan = make_assisted_plan(false, ExecutionPrecision::Double);
        plan.integrator = IntegratorChoice::Rk45;
        plan.fixed_timestep = None;
        let error = match execute_cuda_fdm_multilayer(&plan, 1e-13, &[]) {
            Ok(_) => panic!("adaptive CUDA must reject"),
            Err(error) => error,
        };
        assert!(error.message.contains("adaptive time stepping"));
    }

    #[test]
    fn cuda_multilayer_containment_rejects_before_cuda_probe() {
        let cases = [
            {
                let mut plan = make_plan(true, ExecutionPrecision::Double);
                plan.mode = "two_d_stack".to_string();
                plan.planner_summary.requested_mode = "two_d_stack".to_string();
                plan.planner_summary.resolved_mode = "two_d_stack".to_string();
                plan.layers[0].native_grid[2] = 2;
                (plan, "fdm_cuda_multilayer_two_d_stack_unqualified")
            },
            {
                let mut plan = make_plan(true, ExecutionPrecision::Double);
                plan.layers[0].transfer_kind = "unsupported_transfer".to_string();
                (plan, "fdm_cuda_multilayer_push_pull_unqualified")
            },
        ];

        for (mut plan, reason_code) in cases {
            let admission_model = cuda_multilayer_kernel_admission_model(&plan);
            populate_kernel_summary(&mut plan, admission_model);
            let error = execute_cuda_fdm_multilayer(&plan, 1e-13, &[])
                .expect_err("unqualified CUDA multilayer plan must fail before probing CUDA");
            assert!(
                error.message.contains(reason_code),
                "missing reason code {reason_code}: {}",
                error.message
            );
            assert!(
                !error.message.contains("CUDA backend is not available"),
                "containment must run before CUDA availability probing"
            );
        }
    }

    #[test]
    fn forced_cuda_multilayer_entry_rejects_cellwise_material_fields_in_fp32_before_cuda_probe() {
        for field_name in [
            "ms_field",
            "a_field",
            "alpha_field",
            "ku1_field",
            "ku2_field",
            "anisotropy_axis_field",
            "exchange_face_x_plus",
        ] {
            let mut plan = make_plan(false, ExecutionPrecision::Single);
            let cell_count = plan.layers[0].initial_magnetization.len();
            let values = vec![1.0, 2.0]
                .into_iter()
                .cycle()
                .take(cell_count)
                .collect::<Vec<_>>();
            let material = &mut plan.layers[0].material;
            match field_name {
                "ms_field" => material.ms_field = Some(values),
                "a_field" => material.a_field = Some(values),
                "alpha_field" => material.alpha_field = Some(values),
                "ku1_field" => material.ku1_field = Some(values),
                "ku2_field" => material.ku2_field = Some(values),
                "anisotropy_axis_field" => {
                    material.anisotropy_axis_field = Some(vec![[0.0, 0.0, 1.0]; cell_count])
                }
                "exchange_face_x_plus" => material.exchange_face_x_plus = Some(values),
                _ => unreachable!(),
            }
            certify_plan(&mut plan);

            let error = execute_cuda_fdm_multilayer(&plan, 1e-13, &[])
                .expect_err("forced CUDA FP32 must reject cellwise material fields before probing CUDA");
            assert!(
                error
                    .message
                    .contains("fdm_cuda_multilayer_material_field_unqualified"),
                "missing stable reason code for {field_name}: {}",
                error.message
            );
            for expected in [field_name, "layer:free", "free"] {
                assert!(
                    error.message.contains(expected),
                    "missing {expected:?} in CUDA rejection: {}",
                    error.message
                );
            }
            assert!(
                !error.message.contains("CUDA backend is not available"),
                "material-field containment must run before CUDA probing"
            );

            // FP64 is admitted past the static material-field containment gate.
            let mut fp64_plan = plan.clone();
            fp64_plan.precision = ExecutionPrecision::Double;
            if fp64_plan.layers[0].material.exchange_face_x_plus.is_some() {
                fp64_plan.layers[0].material.exchange_face_y_plus = Some(vec![1.0; cell_count]);
                fp64_plan.layers[0].material.exchange_face_z_plus = Some(vec![1.0; cell_count]);
            }
            certify_plan(&mut fp64_plan);
            assert!(
                validate_cuda_multilayer_execution_contract(&fp64_plan).is_ok(),
                "FP64 multilayer spatial material fields must pass containment gate for {field_name}"
            );
        }
    }

    #[test]
    fn cuda_multilayer_containment_is_inactive_without_demag() {
        let mut plan = make_plan(false, ExecutionPrecision::Double);
        plan.mode = "two_d_stack".to_string();
        plan.planner_summary.requested_mode = "two_d_stack".to_string();
        plan.planner_summary.resolved_mode = "two_d_stack".to_string();
        plan.layers[0].transfer_kind = "push_pull".to_string();
        plan.layers[1].native_cell_size[2] = 2e-9;
        plan.layers[1].convolution_cell_size[2] = 2e-9;
        plan.layers[1].native_origin[0] += 2e-9;
        plan.layers[1].convolution_origin[0] += 2e-9;

        let error = validate_cuda_multilayer_execution_contract(&plan)
            .expect_err("test plan still lacks the required grid certificate");
        assert!(error.message.contains("fingerprint"), "{}", error.message);
        for reason_code in [
            "fdm_cuda_multilayer_two_d_stack_unqualified",
            "fdm_cuda_multilayer_push_pull_unqualified",
            "fdm_cuda_multilayer_heterogeneous_native_hz_unqualified",
            "fdm_cuda_multilayer_xy_offset_unqualified",
        ] {
            assert!(
                !error.message.contains(reason_code),
                "inactive demag must not emit {reason_code}: {}",
                error.message
            );
        }
    }

    #[test]
    fn explicit_multilayer_does_not_use_native_single_grid_fast_path() {
        let explicit = make_plan(false, ExecutionPrecision::Double);
        assert!(
            build_native_stacked_cuda_plan(&explicit)
                .expect("explicit multilayer shape classification")
                .is_none(),
            "explicit multilayer_convolution must not be reinterpreted as native single-grid"
        );

        let mut auto = explicit;
        auto.planner_summary.requested_strategy = "auto".to_string();
        assert!(
            build_native_stacked_cuda_plan(&auto)
                .expect("auto strategy shape classification")
                .is_some(),
            "auto strategy must preserve the existing legal native fast path"
        );
    }

    #[test]
    fn native_stacked_build_boundary_rejects_adaptive_before_materialization() {
        let mut plan = make_plan(false, ExecutionPrecision::Double);
        plan.integrator = IntegratorChoice::Rk23;
        plan.fixed_timestep = None;
        let error = match build_native_stacked_cuda_plan(&plan) {
            Ok(_) => panic!("adaptive native stack must reject"),
            Err(error) => error,
        };
        assert!(error.message.contains("adaptive time stepping"));
    }

    #[test]
    fn cuda_multilayer_two_d_mode_admits_single_z_and_rejects_multi_z_before_probe() {
        let mut valid_two_d = make_bounded_device_resident_plan();
        valid_two_d.mode = "two_d_stack".to_string();
        valid_two_d.planner_summary.requested_mode = "two_d_stack".to_string();
        valid_two_d.planner_summary.resolved_mode = "two_d_stack".to_string();
        certify_plan(&mut valid_two_d);
        validate_cuda_multilayer_execution_contract(&valid_two_d)
            .expect("2-D stack with nz=1 must pass execution contract");

        let mut invalid_two_d = make_plan(true, ExecutionPrecision::Double);
        invalid_two_d.mode = "two_d_stack".to_string();
        invalid_two_d.planner_summary.requested_mode = "two_d_stack".to_string();
        invalid_two_d.planner_summary.resolved_mode = "two_d_stack".to_string();
        invalid_two_d.layers[0].native_grid[2] = 2;

        let error = validate_cuda_multilayer_execution_contract(&invalid_two_d)
            .expect_err("2-D stack with nz>1 must fail before D-07 or CUDA probing");
        assert!(error
            .message
            .contains("fdm_cuda_multilayer_two_d_stack_unqualified"));
    }

    #[test]
    fn cuda_multilayer_requires_a_validated_fingerprint_before_allocation() {
        let plan = make_plan(false, ExecutionPrecision::Double);
        let error = validate_cuda_multilayer_execution_contract(&plan)
            .expect_err("native CUDA must require the planner grid certificate");
        assert!(error.message.contains("fingerprint"));
        assert!(error.message.contains("before allocation"));
    }

    #[test]
    fn cuda_multilayer_rejects_forged_fingerprint_before_allocation() {
        let mut plan = make_plan(false, ExecutionPrecision::Double);
        let topology_tokens = fullmag_ir::fdm_multilayer_topology_tokens(&plan.mode, &plan.layers);
        let mut certificate = FdmGridCertificateIR::new_with_topology_tokens(
            [0.0, 0.0, 0.0],
            plan.common_cells,
            [2e-9, 2e-9, 1e-9],
            16,
            1024,
            None,
            &topology_tokens,
        )
        .expect("test certificate should be valid before tampering");
        certificate.grid_fingerprint = "0".repeat(64);
        plan.grid_certificate = Some(certificate);

        let error = validate_cuda_multilayer_execution_contract(&plan)
            .expect_err("a forged multilayer fingerprint must fail before allocation");
        assert!(error.message.contains("fingerprint mismatch"));
        assert!(error.message.contains("before allocation"));
    }

    #[test]
    fn native_cuda_identity_descriptor_rejects_forged_native_scratch_mismatch() {
        let mut plan = make_plan(false, ExecutionPrecision::Double);
        plan.layers[0].convolution_grid[0] += 1;
        let error = native_cuda_identity_descriptor_eligible(&plan)
            .expect_err("identity transfer must not hide a native/scratch mismatch");
        assert!(error.message.contains("identity descriptor mismatch"));
    }

    #[test]
    fn native_cuda_push_pull_bypasses_identity_fast_path_and_admits_volume_transfer() {
        let mut plan = make_plan(true, ExecutionPrecision::Double);
        plan.layers[0].transfer_kind = "push_pull".to_string();
        plan.layers[0].native_origin[0] += 0.5e-9;
        assert_eq!(
            native_cuda_identity_descriptor_eligible(&plan)
                .expect("push_pull is a known non-identity descriptor"),
            false
        );
        reject_cuda_multilayer_containment(plan.enable_demag, &plan.mode, &plan.layers)
            .expect("open-boundary volume-weighted push_pull is admitted by containment");

        plan.layers[0].transfer_kind = "unsupported_transfer".to_string();
        let error = reject_cuda_multilayer_containment(plan.enable_demag, &plan.mode, &plan.layers)
            .expect_err("unknown transfer_kind must still fail closed");
        assert!(error
            .message
            .contains("fdm_cuda_multilayer_push_pull_unqualified"));
    }

    fn make_touching_plan(precision: ExecutionPrecision) -> FdmMultilayerPlanIR {
        let mut plan = FdmMultilayerPlanIR {
            mode: "three_d".to_string(),
            common_cells: [2, 1, 1],
            requested_common_cell_size: None,
            grid_certificate: None,
            resolved_periodic_images: None,
            field_refresh: None,
            layers: vec![
                FdmLayerPlanIR {
                    rotated_interfacial_dmi: None,
                    magnet_name: "bottom".to_string(),
                    layer_id: "layer:bottom".to_string(),
                    object_id: "bottom".to_string(),
                    native_grid: [2, 1, 1],
                    native_cell_size: [2e-9, 2e-9, 2e-9],
                    native_origin: [0.0, 0.0, 0.0],
                    native_active_mask: None,
                    native_region_mask: None,
                    native_region_legend: None,
                    initial_magnetization: vec![[1.0, 0.0, 0.0]; 2],
                    material: FdmMaterialIR {
                        name: "Py".to_string(),
                        saturation_magnetisation: 800e3,
                        exchange_stiffness: 13e-12,
                        damping: 0.1,
                        ..Default::default()
                    },
                    convolution_grid: [2, 1, 1],
                    convolution_cell_size: [2e-9, 2e-9, 2e-9],
                    convolution_origin: [0.0, 0.0, 0.0],
                    transfer_kind: "identity".to_string(),
                },
                FdmLayerPlanIR {
                    rotated_interfacial_dmi: None,
                    magnet_name: "top".to_string(),
                    layer_id: "layer:top".to_string(),
                    object_id: "top".to_string(),
                    native_grid: [2, 1, 1],
                    native_cell_size: [2e-9, 2e-9, 2e-9],
                    native_origin: [0.0, 0.0, 2e-9],
                    native_active_mask: None,
                    native_region_mask: None,
                    native_region_legend: None,
                    initial_magnetization: vec![[0.0, 1.0, 0.0]; 2],
                    material: FdmMaterialIR {
                        name: "Py".to_string(),
                        saturation_magnetisation: 800e3,
                        exchange_stiffness: 13e-12,
                        damping: 0.1,
                        ..Default::default()
                    },
                    convolution_grid: [2, 1, 1],
                    convolution_cell_size: [2e-9, 2e-9, 2e-9],
                    convolution_origin: [0.0, 0.0, 2e-9],
                    transfer_kind: "identity".to_string(),
                },
            ],
            frozen_spins: None,
            enable_exchange: true,
            enable_demag: true,
            fft: None,
            external_field: None,
            interfacial_dmi: None,
            dmi_interface_normal: None,
            rotated_interfacial_dmi: None,
            bulk_dmi: None,
            gyromagnetic_ratio: 2.211e5,
            precision,
            precision_policy: fullmag_ir::FdmPrecisionPolicyIR::resolve(precision),
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            periodicity: None,
            integrator: IntegratorChoice::Heun,
            fixed_timestep: Some(1e-13),
            relaxation: None,
            elastodynamics: None,
            interlayer_couplings: Vec::new(),
            exchange_bias_interfaces: Vec::new(),
            interfacial_anisotropies: Vec::new(),
            mtj_transport: None,
            mtj_circuit: None,
            tier2_spin_transport: None,
            planner_summary: fullmag_ir::FdmMultilayerSummaryIR {
                requested_strategy: "multilayer_convolution".to_string(),
                selected_strategy: "multilayer_convolution".to_string(),
                requested_mode: "three_d".to_string(),
                resolved_mode: "three_d".to_string(),
                eligibility: "eligible".to_string(),
                estimated_pair_kernels: 4,
                estimated_unique_kernels: 1,
                estimated_kernel_bytes: 0,
                warnings: Vec::new(),
            },
            voronoi_realizations: Vec::new(),
            temperature: None,
            thermal_seed_config: None,
        };
        let admission_model = cuda_multilayer_kernel_admission_model(&plan);
        populate_kernel_summary(&mut plan, admission_model);
        plan
    }

    fn max_vector_component_diff(actual: &[[f64; 3]], expected: &[[f64; 3]]) -> f64 {
        actual
            .iter()
            .zip(expected.iter())
            .flat_map(|(a, e)| (0..3).map(move |component| (a[component] - e[component]).abs()))
            .fold(0.0, f64::max)
    }

    fn add_global_dmi_texture(plan: &mut FdmMultilayerPlanIR) {
        plan.enable_exchange = false;
        plan.interfacial_dmi = Some(1.5e-3);
        plan.bulk_dmi = Some(2.5e-3);
        let layer_nx = plan.layers[0].native_grid[0] as usize;
        for (index, value) in plan.layers[0].initial_magnetization.iter_mut().enumerate() {
            let x = (index % layer_nx) as f64;
            let angle = 0.35 * x;
            *value = [angle.cos(), 0.0, angle.sin()];
        }
    }

    #[test]
    fn cuda_interfacial_dmi_xy_body_contact_tracks_cpu_reference_when_available() {
        if !is_cuda_available() {
            eprintln!("skipping body-local DMI device regression: CUDA is unavailable");
            return;
        }
        let bind_memory_model = |plan: &mut FdmMultilayerPlanIR, model| {
            let estimate = fullmag_plan::resolve_multilayer_kernel_memory(
                &plan.mode, plan.common_cells, &plan.layers, plan.precision,
                plan.enable_demag, model,
            ).expect("device regression kernel catalog");
            plan.planner_summary.estimated_pair_kernels = estimate.catalog.pair_bindings.len() as u32;
            plan.planner_summary.estimated_unique_kernels = estimate.catalog.keys.len() as u32;
            plan.planner_summary.estimated_kernel_bytes = estimate.accounting.admission_bytes;
        };
        for axis in 0..2 {
            let mut plan = make_touching_plan(ExecutionPrecision::Double);
            plan.planner_summary.requested_strategy = "auto".to_string();
            plan.integrator = IntegratorChoice::Rk4;
            plan.enable_exchange = false;
            // XY-offset demag remains unqualified; exercise supported local
            // CUDA fields without weakening that separate containment guard.
            plan.enable_demag = false;
            plan.interfacial_dmi = Some(1.5e-3);
            plan.layers[1].initial_magnetization.fill([0.0, 0.0, 1.0]);
            let mut origin = [0.0; 3];
            origin[axis] = f64::from(plan.layers[0].native_grid[axis])
                * plan.layers[0].native_cell_size[axis];
            plan.layers[1].native_origin = origin;
            plan.layers[1].convolution_origin = origin;
            certify_plan(&mut plan);
            bind_memory_model(&mut plan, fullmag_fdm_demag::KernelAdmissionModel::CpuFp64Catalog);
            let cpu = multilayer_reference::execute_reference_fdm_multilayer(
                &plan, 1e-13, &[], None, None,
            ).expect("CPU body-local DMI reference");
            bind_memory_model(&mut plan, fullmag_fdm_demag::KernelAdmissionModel::CudaAbiV2PairPayload);
            let cuda = execute_cuda_fdm_multilayer(&plan, 1e-13, &[])
                .expect("CUDA body-local DMI execution");
            assert_eq!(cuda.provenance.execution_engine, "cuda_assisted_multilayer");
            assert_eq!(cuda.result.final_magnetization.len(), cpu.result.final_magnetization.len());
            for (actual, expected) in cuda.result.final_magnetization.iter()
                .zip(&cpu.result.final_magnetization) {
                for component in 0..3 {
                    assert!((actual[component] - expected[component]).abs() < 1e-6,
                        "axis {axis}: CUDA and CPU body-local DMI diverged: {actual:?} vs {expected:?}");
                }
            }
            eprintln!("body-local DMI device regression executed on CUDA for contact axis {axis}");
        }
    }



    #[test]
    fn cuda_interfacial_dmi_xy_body_contact_keeps_separate_local_stencils() {
        let mut plan = make_touching_plan(ExecutionPrecision::Double);
        plan.planner_summary.requested_strategy = "auto".to_string();
        plan.integrator = IntegratorChoice::Rk4;
        plan.enable_exchange = false;
        plan.enable_demag = false;
        plan.interfacial_dmi = Some(1.5e-3);
        plan.layers[0].initial_magnetization.fill([1.0, 0.0, 0.0]);
        plan.layers[1].initial_magnetization.fill([0.0, 0.0, 1.0]);
        plan.layers[1].native_origin = [4e-9, 0.0, 0.0];
        plan.layers[1].convolution_origin = plan.layers[1].native_origin;

        assert!(
            !fullmag_plan::fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi(
                &plan.layers,
                true,
            ),
            "a body-local DMI stencil cannot span touching bodies in X"
        );
        assert_eq!(
            cuda_multilayer_kernel_admission_model(&plan),
            fullmag_fdm_demag::KernelAdmissionModel::CudaAbiV2PairPayload,
            "the seam should retain the existing CUDA-assisted lane rather than fall back to CPU"
        );
        assert!(
            build_native_stacked_cuda_plan(&plan)
                .expect("body-local DMI seam should select the existing assisted path")
                .is_none(),
            "native-stacked DMI must not combine the touching bodies"
        );

        let mut y_contact = plan.clone();
        y_contact.layers[1].native_origin = [0.0, 2e-9, 0.0];
        y_contact.layers[1].convolution_origin = y_contact.layers[1].native_origin;
        assert!(
            !fullmag_plan::fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi(
                &y_contact.layers,
                true,
            ),
            "a body-local DMI stencil cannot span touching bodies in Y"
        );
        assert_eq!(
            cuda_multilayer_kernel_admission_model(&y_contact),
            fullmag_fdm_demag::KernelAdmissionModel::CudaAbiV2PairPayload
        );
        assert!(build_native_stacked_cuda_plan(&y_contact)
            .expect("Y body-local DMI seam should select the existing assisted path")
            .is_none());

        let (contexts, states) = build_contexts_and_states(&plan, false)
            .expect("per-layer CUDA-assisted contexts should retain DMI support");
        assert_eq!(contexts.len(), 2);
        assert_eq!(states.len(), 2);
        for layer in &plan.layers {
            let layer_plan = single_layer_cuda_plan(&plan, layer);
            assert_eq!(layer_plan.grid.cells, layer.native_grid);
            assert_eq!(layer_plan.interfacial_dmi, Some(1.5e-3));
        }
        let first_layer_field = contexts[0]
            .problem
            .interfacial_dmi_field(states[0].magnetization());
        let second_layer_field = contexts[1]
            .problem
            .interfacial_dmi_field(states[1].magnetization());
        let qx = 1.5e-3 / (MU0 * 800e3 * 2e-9);
        assert!((first_layer_field[0][2] + qx).abs() < qx * 1e-12);
        assert!((first_layer_field[1][2] - qx).abs() < qx * 1e-12);
        assert!((second_layer_field[0][0] - qx).abs() < qx * 1e-12);
        assert!((second_layer_field[1][0] + qx).abs() < qx * 1e-12);
    }

    fn add_uniaxial_anisotropy_texture(plan: &mut FdmMultilayerPlanIR) {
        let tilted = [
            std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
        ];
        for layer in &mut plan.layers {
            layer.initial_magnetization.fill(tilted);
            layer.material.uniaxial_anisotropy_ku1 = Some(4.0e5);
            layer.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
        }
    }

    #[test]
    fn cuda_assisted_layer_contexts_preserve_global_dmi_terms() {
        let mut plan = make_assisted_plan(false, ExecutionPrecision::Double);
        add_global_dmi_texture(&mut plan);

        let (contexts, states) =
            build_contexts_and_states(&plan, false).expect("CUDA-assisted contexts should build");
        let dmi = contexts[0]
            .problem
            .dmi_field(&states[0])
            .expect("DMI field should compute");

        assert!(
            max_norm(&dmi) > 0.0,
            "CUDA-assisted multilayer layer contexts must preserve global DMI"
        );
    }

    #[test]
    fn cuda_assisted_contexts_preserve_layer_scoped_rdmi_and_ku2_only() {
        let mut plan = make_assisted_plan(false, ExecutionPrecision::Double);
        plan.enable_exchange = true;
        plan.interfacial_dmi = None;
        plan.bulk_dmi = None;
        plan.rotated_interfacial_dmi = None;
        plan.layers[0].rotated_interfacial_dmi = Some(4.0e-3);
        plan.layers[1].rotated_interfacial_dmi = Some(0.0);
        plan.layers[1].material.uniaxial_anisotropy_ku1 = None;
        plan.layers[1].material.uniaxial_anisotropy_ku2 = Some(2.5e4);

        let (contexts, _) = build_contexts_and_states(&plan, false)
            .expect("CUDA-assisted layer contexts should materialize");
        assert_eq!(
            contexts[0].problem.terms.rotated_interfacial_dmi,
            Some(4.0e-3)
        );
        assert_eq!(
            contexts[1].problem.terms.rotated_interfacial_dmi,
            Some(0.0)
        );
        let anisotropy = contexts[1]
            .problem
            .terms
            .uniaxial_anisotropy
            .as_ref()
            .expect("Ku2 alone must activate the native assisted anisotropy context");
        assert_eq!(anisotropy.ku1, 0.0);
        assert_eq!(anisotropy.ku2, 2.5e4);
        assert!(has_rotated_interfacial_dmi(&plan));
    }

    #[test]
    fn native_stacked_cuda_plan_preserves_global_dmi_constants() {
        let mut plan = make_auto_plan(false, ExecutionPrecision::Double);
        add_global_dmi_texture(&mut plan);

        let native = build_native_stacked_cuda_plan(&plan)
            .expect("native stacked plan should build")
            .expect("plan should be eligible for native stacked fast path");

        assert_eq!(native.combined_plan.interfacial_dmi, plan.interfacial_dmi);
        assert_eq!(native.combined_plan.bulk_dmi, plan.bulk_dmi);
    }

    #[test]
    fn native_stacked_cuda_plan_uses_only_uniform_effective_rdmi() {
        let mut plan = make_auto_plan(false, ExecutionPrecision::Double);
        plan.rotated_interfacial_dmi = None;
        plan.layers[0].rotated_interfacial_dmi = Some(4.0e-3);
        plan.layers[1].rotated_interfacial_dmi = Some(0.0);
        assert!(build_native_stacked_cuda_plan(&plan)
            .expect("different layer DMI coefficients should be a lane fallback")
            .is_none());

        plan.layers[1].rotated_interfacial_dmi = Some(4.0e-3);
        let native = build_native_stacked_cuda_plan(&plan)
            .expect("uniform layer DMI should remain eligible")
            .expect("uniform layer DMI should use the collapsed path");
        assert_eq!(native.combined_plan.rotated_interfacial_dmi, Some(4.0e-3));
    }

    #[test]
    fn native_stacked_cuda_plan_decouples_bodies_by_owner() {
        let mut plan = make_touching_plan(ExecutionPrecision::Double);
        plan.planner_summary.requested_strategy = "auto".to_string();

        let native = build_native_stacked_cuda_plan(&plan)
            .expect("native stacked plan should build")
            .expect("touching plan should be eligible for native stacked fast path");

        assert!(native.combined_plan.inter_region_exchange.is_empty());
        assert_eq!(
            native.combined_plan.region_owner,
            vec![0, 0, 1],
            "combined single-grid plan must preserve object-object free surfaces explicitly because the native FDM region default is harmonic mean"
        );
    }

    #[test]
    fn native_stacked_cuda_plan_maps_frozen_mask_and_rebinds_global_certificate() {
        let mut plan = make_auto_plan(false, ExecutionPrecision::Double);
        let local_mask = (0..32).map(|index| index % 5 == 0).collect::<Vec<_>>();
        plan.frozen_spins = Some(frozen_plan_for_mask(local_mask.clone(), "source-grid"));

        let native = build_native_stacked_cuda_plan(&plan)
            .expect("native stacked Frozen Spins plan should build")
            .expect("auto identity plan should use native stacked lane");
        let mapped = native
            .combined_plan
            .frozen_spins
            .as_ref()
            .expect("native stacked plan must retain Frozen Spins");

        let mut expected = vec![false; 64];
        for (local_index, is_frozen) in local_mask.iter().copied().enumerate() {
            let layer_offset = if local_index < 16 { 0 } else { 48 };
            let layer_local_index = local_index % 16;
            expected[layer_offset + layer_local_index] = is_frozen;
        }
        assert_eq!(mapped.frozen_mask, expected);
        assert_eq!(mapped.active_dof_count, 32);
        assert_eq!(
            mapped.frozen_dof_count,
            local_mask.iter().filter(|v| **v).count() as u64
        );
        assert_eq!(mapped.free_dof_count, 32 - mapped.frozen_dof_count);
        mapped
            .validate_intrinsic()
            .expect("mapped Frozen Spins certificate must remain intrinsically valid");

        let grid_certificate = native
            .combined_plan
            .grid_certificate
            .as_ref()
            .expect("native stacked plan must expose its global grid certificate");
        grid_certificate
            .validate_against_masks(
                native.combined_plan.active_mask.as_deref(),
                &native.combined_plan.region_mask,
            )
            .expect("global grid certificate must validate against native masks");
        assert_eq!(
            mapped.grid_or_mesh_fingerprint,
            grid_certificate.grid_fingerprint
        );
        assert_eq!(
            mapped.certificate.grid_or_mesh_fingerprint,
            grid_certificate.grid_fingerprint
        );
    }

    #[test]
    fn device_resident_multilayer_lane_rejects_frozen_spins_without_v2_payload() {
        let mut plan = make_bounded_device_resident_plan();
        plan.frozen_spins = Some(frozen_plan_for_mask(vec![true; 32], "device-resident"));
        let error = validate_device_resident_cuda_multilayer_lane(&plan)
            .expect_err("v2 device-resident lane must fail closed for Frozen Spins");
        assert!(error
            .message
            .contains("fdm_cuda_device_resident_multilayer_frozen_spins_unqualified"));
    }

    #[test]
    fn assisted_fp32_frozen_reference_and_rhs_are_hard_restored() {
        let frozen = FrozenSpinsStateSingle {
            mask: vec![true, false, true],
            reference: vec![[0.25, 0.5, 0.75], [1.0, 0.0, 0.0], [0.0, -0.5, 0.5]],
        };
        let mut stage = vec![
            vec![[9.0, 9.0, 9.0], [8.0, 8.0, 8.0]],
            vec![[7.0, 7.0, 7.0]],
        ];
        frozen
            .restore_reference(&mut stage)
            .expect("FP32 Frozen Spins restore should accept matching layer sizes");
        assert_eq!(stage[0][0], frozen.reference[0]);
        assert_eq!(stage[0][1], [8.0, 8.0, 8.0]);
        assert_eq!(stage[1][0], frozen.reference[2]);

        let mut rhs = vec![vec![[1.0, 2.0, 3.0]; 2], vec![[4.0, 5.0, 6.0]]];
        frozen
            .zero_rhs(&mut rhs)
            .expect("FP32 Frozen Spins RHS mask should accept matching layer sizes");
        assert_eq!(rhs[0][0], [0.0, 0.0, 0.0]);
        assert_eq!(rhs[0][1], [1.0, 2.0, 3.0]);
        assert_eq!(rhs[1][0], [0.0, 0.0, 0.0]);
    }

    #[test]
    fn staged_v2_cuda_allows_fixed_step_rk23_but_rejects_rk45() {
        let mut plan = make_auto_plan(false, ExecutionPrecision::Double);
        plan.integrator = IntegratorChoice::Rk45;

        let native = resolve_cuda_multilayer_execution_shape(&plan)
            .expect("native stacked RK45 should be a valid CUDA multilayer execution shape")
            .expect("plan should use native single-grid fast path");
        assert_eq!(
            native.combined_plan.integrator,
            Some(IntegratorChoice::Rk45)
        );

        let mut assisted = make_assisted_plan(false, ExecutionPrecision::Double);
        assisted.integrator = IntegratorChoice::Rk23;
        assert!(
            resolve_cuda_multilayer_execution_shape(&assisted)
                .expect("heterogeneous staged v2 fixed-step RK23 should be accepted")
                .is_none(),
            "heterogeneous staged v2 should not resolve through the native stacked fast path"
        );

        assisted.integrator = IntegratorChoice::Rk45;
        let err = match resolve_cuda_multilayer_execution_shape(&assisted) {
            Err(err) => err,
            Ok(_) => panic!("heterogeneous staged v2 RK45 should remain unsupported"),
        };
        assert!(
            err.message.contains("staged v2")
                && err.message.contains("'heun', 'rk4', and fixed-step 'rk23'"),
            "unexpected error: {}",
            err.message
        );
    }

    #[test]
    fn native_stacked_observables_include_layer_dmi_outputs() {
        let mut plan = make_auto_plan(false, ExecutionPrecision::Double);
        add_global_dmi_texture(&mut plan);
        let native = build_native_stacked_cuda_plan(&plan)
            .expect("native stacked plan should build")
            .expect("plan should be eligible for native stacked fast path");
        let cell_count = native.combined_plan.initial_magnetization.len();
        let zero_field = vec![[0.0, 0.0, 0.0]; cell_count];

        let observables = observe_native_stacked_fields(
            &native,
            &native.combined_plan.initial_magnetization,
            &zero_field,
            &zero_field,
            &zero_field,
            &zero_field,
            &zero_field,
        )
        .expect("native stacked field assembly should compute");

        assert_eq!(observables.dmi_field.len(), 32);
        assert!(
            max_norm(&observables.dmi_field) > 0.0,
            "native stacked observables must preserve H_dmi for field snapshots"
        );
        assert!(
            observables.dmi_energy.abs() > 0.0,
            "native stacked observables must preserve DMI scalar energy"
        );
        assert!(
            observables
                .per_object_scalars
                .get("free")
                .and_then(|values| values.get("e_dmi"))
                .is_some_and(|value| value.abs() > 0.0),
            "native stacked per-object scalars must include layer-local DMI energy"
        );
    }

    #[test]
    fn native_stacked_zeeman_energy_has_no_self_field_half_factor() {
        let mut plan = make_auto_plan(false, ExecutionPrecision::Double);
        let applied_field = [2.0e3, 2.0e3, 0.0];
        plan.external_field = Some(applied_field);
        let native = build_native_stacked_cuda_plan(&plan)
            .expect("native stacked plan should build")
            .expect("plan should be eligible for native stacked fast path");
        let cell_count = native.combined_plan.initial_magnetization.len();
        let zero_field = vec![[0.0, 0.0, 0.0]; cell_count];
        let external_field = vec![applied_field; cell_count];

        let observables = observe_native_stacked_fields(
            &native,
            &native.combined_plan.initial_magnetization,
            &zero_field,
            &zero_field,
            &external_field,
            &zero_field,
            &zero_field,
        )
        .expect("native stacked field assembly should compute");

        let cell_volume = 2e-9 * 2e-9 * 1e-9;
        let expected_per_layer = -MU0 * 800e3 * cell_volume * 16.0 * 2.0e3;
        let expected_total = 2.0 * expected_per_layer;
        assert!((observables.external_energy - expected_total).abs() < 1e-30);
        for magnet_name in ["free", "ref"] {
            let local = observables
                .per_object_scalars
                .get(magnet_name)
                .and_then(|values| values.get("e_ext"))
                .copied()
                .expect("each layer must publish Zeeman energy");
            assert!((local - expected_per_layer).abs() < 1e-30);
        }
    }

    #[test]
    fn native_stacked_observables_include_layer_anisotropy_outputs() {
        let mut plan = make_auto_plan(false, ExecutionPrecision::Double);
        add_uniaxial_anisotropy_texture(&mut plan);
        let native = build_native_stacked_cuda_plan(&plan)
            .expect("native stacked plan should build")
            .expect("plan should be eligible for native stacked fast path");
        let cell_count = native.combined_plan.initial_magnetization.len();
        let zero_field = vec![[0.0, 0.0, 0.0]; cell_count];

        let observables = observe_native_stacked_fields(
            &native,
            &native.combined_plan.initial_magnetization,
            &zero_field,
            &zero_field,
            &zero_field,
            &zero_field,
            &zero_field,
        )
        .expect("native stacked field assembly should compute");

        assert_eq!(observables.anisotropy_field.len(), 32);
        assert!(
            max_norm(&observables.anisotropy_field) > 0.0,
            "native stacked observables must preserve H_ani for field snapshots"
        );
        assert!(
            observables.anisotropy_energy.abs() > 0.0,
            "native stacked observables must preserve anisotropy scalar energy"
        );
        let selected = select_state_observable_field(&observables, "H_ani", false)
            .expect("H_ani should be selectable from native stacked observables");
        assert_eq!(
            max_vector_component_diff(&selected, &observables.anisotropy_field),
            0.0
        );
    }

    #[test]
    fn native_stacked_stats_use_layer_observables_instead_of_combined_grid_scalars() {
        let mut per_object_scalars = std::collections::HashMap::new();
        per_object_scalars.insert(
            "bottom".to_string(),
            std::collections::HashMap::from([
                ("e_total".to_string(), 4.0),
                ("mx".to_string(), 1.0),
            ]),
        );
        per_object_scalars.insert(
            "top".to_string(),
            std::collections::HashMap::from([
                ("e_total".to_string(), 6.0),
                ("my".to_string(), 1.0),
            ]),
        );
        let observables = StateObservables {
            magnetization: vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            torque_field: Vec::new(),
            exchange_field: Vec::new(),
            demag_field: Vec::new(),
            external_field: Vec::new(),
            antenna_field: Vec::new(),
            drive_field: Vec::new(),
            effective_field: Vec::new(),
            anisotropy_field: Vec::new(),
            dmi_field: Vec::new(),
            rotated_dmi_field: Vec::new(),
            magnetoelastic_field: Vec::new(),
            cubic_anisotropy_field: Vec::new(),
            bulk_dmi_field: Vec::new(),
            oersted_field: Vec::new(),
            thermal_field: Vec::new(),
            exchange_energy: 1.0,
            demag_energy: 2.0,
            external_energy: 3.0,
            drive_energy: 0.0,
            anisotropy_energy: 0.5,
            dmi_energy: 0.25,
            rotated_dmi_energy: 0.0,
            total_energy: 6.75,
            max_dm_dt: 7.0,
            max_rhs_all_norm_per_s: 7.0,
            max_h_eff: 8.0,
            max_h_demag: 9.0,
            max_torque_Apm: 10.0,
            max_torque_all_Apm: 10.0,
            per_object_scalars,
        };
        let native_step = StepStats {
            step: 12,
            time: 3.0e-13,
            dt: 1.0e-13,
            e_total: 999.0,
            wall_time_ns: 42,
            dt_suggested: Some(2.0e-13),
            per_object_scalars: std::collections::HashMap::from([(
                "free".to_string(),
                std::collections::HashMap::from([("e_total".to_string(), 999.0)]),
            )]),
            ..StepStats::default()
        };

        let stats = make_native_stacked_step_stats(&native_step, &observables);

        assert_eq!(stats.step, native_step.step);
        assert_eq!(stats.time, native_step.time);
        assert_eq!(stats.dt, native_step.dt);
        assert_eq!(stats.wall_time_ns, native_step.wall_time_ns);
        assert_eq!(stats.dt_suggested, native_step.dt_suggested);
        assert_eq!(stats.e_total, observables.total_energy);
        assert_eq!(stats.e_ex, observables.exchange_energy);
        assert_eq!(stats.e_demag, observables.demag_energy);
        assert_eq!(stats.e_ani, observables.anisotropy_energy);
        assert_eq!(stats.e_dmi, observables.dmi_energy);
        assert_eq!(stats.max_rhs_norm_per_s, observables.max_dm_dt);
        assert_eq!(stats.max_torque_Apm, observables.max_torque_Apm);
        assert_eq!(stats.max_torque_T, observables.max_torque_Apm * crate::MU0);
        assert_eq!(stats.per_object_scalars.len(), 2);
        assert!(stats.per_object_scalars.contains_key("bottom"));
        assert!(stats.per_object_scalars.contains_key("top"));
        assert!(!stats.per_object_scalars.contains_key("free"));
    }

    #[test]
    fn cuda_assisted_multilayer_tracks_cpu_reference_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!("skipping cuda-assisted multilayer test: CUDA backend is not available");
            return;
        }

        let mut plan = make_auto_plan(true, ExecutionPrecision::Double);
        plan.integrator = IntegratorChoice::Rk4;
        let admission_model = cuda_multilayer_kernel_admission_model(&plan);
        populate_kernel_summary(&mut plan, admission_model);
        certify_plan(&mut plan);
        let cpu_plan = with_cpu_kernel_summary(&plan);
        let cpu = multilayer_reference::execute_reference_fdm_multilayer(
            &cpu_plan,
            2e-13,
            &[],
            None,
            None,
        )
        .expect("cpu multilayer");
        let cuda =
            execute_cuda_fdm_multilayer(&plan, 2e-13, &[]).expect("cuda-assisted multilayer");

        let cpu_final = cpu.result.steps.last().expect("cpu final");
        let cuda_final = cuda.result.steps.last().expect("cuda final");
        let rel_gap =
            (cuda_final.e_total - cpu_final.e_total).abs() / cpu_final.e_total.abs().max(1e-30);
        assert!(
            rel_gap < 5e-3,
            "cuda-assisted multilayer should stay close to cpu reference; rel_gap={rel_gap} cpu={} cuda={}",
            cpu_final.e_total,
            cuda_final.e_total
        );
        assert_eq!(
            cuda.provenance.execution_engine,
            "cuda_native_multilayer_single_grid"
        );
    }

    #[test]
    fn native_single_grid_multilayer_preserves_inter_body_exchange_barrier() {
        if !is_cuda_available() {
            eprintln!("skipping touching multilayer test: CUDA backend is not available");
            return;
        }

        let mut plan = make_touching_plan(ExecutionPrecision::Double);
        plan.planner_summary.requested_strategy = "auto".to_string();
        plan.integrator = IntegratorChoice::Rk4;
        let admission_model = cuda_multilayer_kernel_admission_model(&plan);
        populate_kernel_summary(&mut plan, admission_model);
        certify_plan(&mut plan);
        let cpu_plan = with_cpu_kernel_summary(&plan);
        let cpu = multilayer_reference::execute_reference_fdm_multilayer(
            &cpu_plan,
            1e-13,
            &[],
            None,
            None,
        )
        .expect("cpu multilayer");
        let cuda = execute_cuda_fdm_multilayer(&plan, 1e-13, &[]).expect("cuda multilayer");

        let cpu_initial = cpu.result.steps.first().expect("cpu initial");
        let cuda_initial = cuda.result.steps.first().expect("cuda initial");
        assert!(
            cpu_initial.e_ex.abs() <= 1e-24,
            "touching CPU baseline should have zero inter-body exchange, got {}",
            cpu_initial.e_ex
        );
        assert!(
            cuda_initial.e_ex.abs() <= 1e-24,
            "native CUDA combined-grid path should keep exchange barrier across touching bodies, got {}",
            cuda_initial.e_ex
        );

        let cpu_final = cpu.result.steps.last().expect("cpu final");
        let cuda_final = cuda.result.steps.last().expect("cuda final");
        let rel_gap =
            (cuda_final.e_total - cpu_final.e_total).abs() / cpu_final.e_total.abs().max(1e-30);
        assert!(
            rel_gap < 5e-3,
            "touching-body native CUDA path should stay close to CPU multilayer reference; rel_gap={rel_gap} cpu={} cuda={}",
            cpu_final.e_total,
            cuda_final.e_total
        );
    }

    #[test]
    fn native_single_grid_multilayer_single_precision_stays_close_to_double_when_cuda_is_available()
    {
        if !is_cuda_available() {
            eprintln!(
                "skipping native multilayer single-precision test: CUDA backend is not available"
            );
            return;
        }

        let mut double_plan = make_auto_plan(true, ExecutionPrecision::Double);
        let mut single_plan = make_auto_plan(true, ExecutionPrecision::Single);
        for plan in [&mut double_plan, &mut single_plan] {
            plan.integrator = IntegratorChoice::Rk4;
            let admission_model = cuda_multilayer_kernel_admission_model(plan);
            populate_kernel_summary(plan, admission_model);
            certify_plan(plan);
        }
        let double_run =
            execute_cuda_fdm_multilayer(&double_plan, 2e-13, &[]).expect("double multilayer");
        let single_run =
            execute_cuda_fdm_multilayer(&single_plan, 2e-13, &[]).expect("single multilayer");

        assert_eq!(
            double_run.provenance.execution_engine,
            "cuda_native_multilayer_single_grid"
        );
        assert_eq!(
            single_run.provenance.execution_engine,
            "cuda_native_multilayer_single_grid"
        );
        assert_eq!(single_run.provenance.precision, "single");

        let max_m_diff = max_vector_component_diff(
            &single_run.result.final_magnetization,
            &double_run.result.final_magnetization,
        );
        assert!(
            max_m_diff <= 1e-5,
            "native multilayer single precision magnetization drift too large: {max_m_diff:.6e}"
        );

        let double_final = double_run.result.steps.last().expect("double final");
        let single_final = single_run.result.steps.last().expect("single final");
        let rel_gap = (single_final.e_total - double_final.e_total).abs()
            / double_final.e_total.abs().max(1e-30);
        assert!(
            rel_gap <= 1e-4,
            "native multilayer single precision total-energy drift too large: rel_gap={rel_gap}"
        );
    }

    #[test]
    fn cuda_assisted_multilayer_single_precision_stays_close_to_double_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping assisted multilayer single-precision test: CUDA backend is not available"
            );
            return;
        }

        let mut double_plan = make_assisted_plan(true, ExecutionPrecision::Double);
        let mut single_plan = make_assisted_plan(true, ExecutionPrecision::Single);
        for plan in [&mut double_plan, &mut single_plan] {
            plan.integrator = IntegratorChoice::Rk4;
            let admission_model = cuda_multilayer_kernel_admission_model(plan);
            populate_kernel_summary(plan, admission_model);
            certify_plan(plan);
        }
        let double_run = execute_cuda_fdm_multilayer(&double_plan, 2e-13, &[])
            .expect("double assisted multilayer");
        let single_run = execute_cuda_fdm_multilayer(&single_plan, 2e-13, &[])
            .expect("single assisted multilayer");

        assert_eq!(
            double_run.provenance.execution_engine,
            "cuda_assisted_multilayer"
        );
        assert_eq!(
            single_run.provenance.execution_engine,
            "cuda_assisted_multilayer"
        );
        assert_eq!(
            double_run.provenance.demag_operator_kind.as_deref(),
            Some("native_multilayer_tensor_fft_newell")
        );
        assert_eq!(double_run.provenance.fft_backend.as_deref(), Some("cuFFT"));
        assert_eq!(single_run.provenance.precision, "single");

        let max_m_diff = max_vector_component_diff(
            &single_run.result.final_magnetization,
            &double_run.result.final_magnetization,
        );
        assert!(
            max_m_diff <= 1e-5,
            "assisted multilayer single precision magnetization drift too large: {max_m_diff:.6e}"
        );

        let double_final = double_run.result.steps.last().expect("double final");
        let single_final = single_run.result.steps.last().expect("single final");
        let rel_gap = (single_final.e_total - double_final.e_total).abs()
            / double_final.e_total.abs().max(1e-30);
        assert!(
            rel_gap <= 1e-4,
            "assisted multilayer single precision total-energy drift too large: rel_gap={rel_gap}"
        );
    }

    #[test]
    fn gpu_layer_scalars_step_stats_matches_host_observables_step_stats() {
        let layer_scalars = [
            fullmag_fdm_sys::fullmag_fdm_multilayer_layer_scalars_v1 {
                e_ex: -1.5e-18,
                e_demag: 2.0e-18,
                e_ext: -0.5e-18,
                e_ani: -0.25e-18,
                e_dmi: 0.75e-18,
                e_rotated_dmi: 0.25e-18,
                e_total: 0.5e-18,
                mx: 0.5,
                my: 0.0,
                mz: 0.5,
                m_weight: 2.0,
                max_torque_apm: 120.0,
                max_rhs_per_s: 3.0e9,
                max_h_eff: 400.0,
                max_h_demag: 250.0,
                active_cell_count: 8,
            },
            fullmag_fdm_sys::fullmag_fdm_multilayer_layer_scalars_v1 {
                e_ex: -0.5e-18,
                e_demag: 1.0e-18,
                e_ext: -0.25e-18,
                e_ani: -0.75e-18,
                e_dmi: 0.25e-18,
                e_rotated_dmi: 0.0,
                e_total: -0.25e-18,
                mx: -0.25,
                my: 0.75,
                mz: 0.25,
                m_weight: 6.0,
                max_torque_apm: 180.0,
                max_rhs_per_s: 5.0e9,
                max_h_eff: 300.0,
                max_h_demag: 350.0,
                active_cell_count: 8,
            },
        ];
        let layer_scalars = NativeLayerScalarSnapshot { e_mel: vec![0.0; layer_scalars.len()], rows: layer_scalars.to_vec() };

        let stats = make_step_stats_from_gpu_layer_scalars(
            7,
            7.0e-13,
            1.0e-13,
            1234,
            Some(1.5e-13),
            &["bottom", "top"],
            &layer_scalars,
            true,
        );

        assert_eq!(stats.step, 7);
        assert_eq!(stats.time, 7.0e-13);
        assert_eq!(stats.dt, 1.0e-13);
        assert_eq!(stats.wall_time_ns, 1234);
        assert_eq!(stats.dt_suggested, Some(1.5e-13));
        assert!((stats.e_ex - (-2.0e-18)).abs() < 1e-32);
        assert!((stats.e_demag - 3.0e-18).abs() < 1e-32);
        assert!((stats.e_ext - (-0.75e-18)).abs() < 1e-32);
        assert!((stats.e_ani - (-1.0e-18)).abs() < 1e-32);
        assert!((stats.e_dmi - 1.0e-18).abs() < 1e-32);
        assert!((stats.e_rotated_dmi - 0.25e-18).abs() < 1e-32);
        assert!((stats.e_total - 0.25e-18).abs() < 1e-32);
        assert!((stats.mx - ((0.5 * 2.0 - 0.25 * 6.0) / 8.0)).abs() < 1e-15);
        assert!((stats.my - ((0.75 * 6.0) / 8.0)).abs() < 1e-15);
        assert!((stats.mz - ((0.5 * 2.0 + 0.25 * 6.0) / 8.0)).abs() < 1e-15);
        assert_eq!(stats.max_torque_Apm, 180.0);
        assert_eq!(stats.max_torque_T, 180.0 * crate::MU0);
        assert_eq!(stats.max_dm_dt, 5.0e9);
        assert_eq!(stats.max_rhs_norm_per_s, 5.0e9);
        assert_eq!(stats.max_h_eff, 400.0);
        assert_eq!(stats.max_h_demag, 350.0);
        assert_eq!(stats.per_object_scalars.len(), 2);
        assert_eq!(
            stats.per_object_scalars["bottom"].get("m_weight"),
            Some(&2.0)
        );
        assert_eq!(
            stats.per_object_scalars["top"].get("max_h_demag"),
            Some(&350.0)
        );
    }

    #[test]
    fn device_resident_scalar_only_run_avoids_full_field_d2h_snapshots() {
        if !is_cuda_available() {
            eprintln!("skipping device-resident scalar-only D2H test: CUDA backend is not available");
            return;
        }

        let plan = make_bounded_device_resident_plan();
        let cpu_plan = with_cpu_kernel_summary(&plan);
        let cpu = multilayer_reference::execute_reference_fdm_multilayer(
            &cpu_plan,
            3e-13,
            &[],
            None,
            None,
        )
        .expect("cpu multilayer reference");
        let cuda = execute_cuda_fdm_multilayer(&plan, 3e-13, &[])
            .expect("device-resident scalar-only multilayer run");

        let telemetry = cuda
            .provenance
            .fdm_multilayer_transfer_telemetry
            .expect("device-resident provenance must expose transfer telemetry");
        assert_eq!(
            telemetry.host_snapshot_count, 0,
            "scalar-only device-resident run must not perform full-grid host snapshots"
        );
        assert_eq!(
            telemetry.observed_snapshot_d2h_transfer_count, 0,
            "scalar-only device-resident run must download zero full-grid observable vector fields"
        );
        assert_eq!(cuda.result.steps.len(), cpu.result.steps.len());
        let cpu_final = cpu.result.steps.last().expect("cpu final");
        let cuda_final = cuda.result.steps.last().expect("cuda final");
        let rel_gap =
            (cuda_final.e_total - cpu_final.e_total).abs() / cpu_final.e_total.abs().max(1e-30);
        assert!(
            rel_gap < 1e-6,
            "GPU scalar reduction must match CPU reference energies; rel_gap={rel_gap} cpu={} cuda={}",
            cpu_final.e_total,
            cuda_final.e_total
        );
    }

    #[test]
    fn masked_native_stacked_observables_match_gpu_scalar_global_average_m() {
        let mut plan = make_auto_plan(false, ExecutionPrecision::Double);
        // Mask off half of layer 1 (8 active cells vs 16 in layer 0) with distinct directions.
        let mut mask = vec![true; 16];
        for (i, active) in mask.iter_mut().enumerate() {
            if i >= 8 {
                *active = false;
                plan.layers[1].initial_magnetization[i] = [0.0, 0.0, 0.0];
            } else {
                plan.layers[1].initial_magnetization[i] = [0.0, 0.0, 1.0];
            }
        }
        plan.layers[1].native_active_mask = Some(mask);
        let native = build_native_stacked_cuda_plan(&plan)
            .expect("native stacked plan should build")
            .expect("masked stacked plan should use native stacked fast path");
        let cell_count = native.combined_plan.initial_magnetization.len();
        let zero_field = vec![[0.0, 0.0, 0.0]; cell_count];

        let observables = observe_native_stacked_fields(
            &native,
            &native.combined_plan.initial_magnetization,
            &zero_field,
            &zero_field,
            &zero_field,
            &zero_field,
            &zero_field,
        )
        .expect("masked native stacked observables");
        let host_stats = make_step_stats(0, 0.0, 0.0, 0, &observables);

        let cell_volume = native.combined_plan.cell_size[0]
            * native.combined_plan.cell_size[1]
            * native.combined_plan.cell_size[2];
        let ms = native.combined_plan.material.saturation_magnetisation;
        let gpu_scalars = [
            fullmag_fdm_sys::fullmag_fdm_multilayer_layer_scalars_v1 {
                e_ex: 0.0,
                e_demag: 0.0,
                e_ext: 0.0,
                e_ani: 0.0,
                e_dmi: 0.0,
                e_rotated_dmi: 0.0,
                e_total: 0.0,
                mx: 1.0,
                my: 0.0,
                mz: 0.0,
                m_weight: 16.0 * cell_volume * ms,
                max_torque_apm: 0.0,
                max_rhs_per_s: 0.0,
                max_h_eff: 0.0,
                max_h_demag: 0.0,
                active_cell_count: 16,
            },
            fullmag_fdm_sys::fullmag_fdm_multilayer_layer_scalars_v1 {
                e_ex: 0.0,
                e_demag: 0.0,
                e_ext: 0.0,
                e_ani: 0.0,
                e_dmi: 0.0,
                e_rotated_dmi: 0.0,
                e_total: 0.0,
                mx: 0.0,
                my: 0.0,
                mz: 1.0,
                m_weight: 8.0 * cell_volume * ms,
                max_torque_apm: 0.0,
                max_rhs_per_s: 0.0,
                max_h_eff: 0.0,
                max_h_demag: 0.0,
                active_cell_count: 8,
            },
        ];
        let gpu_scalars = NativeLayerScalarSnapshot { e_mel: vec![0.0; gpu_scalars.len()], rows: gpu_scalars.to_vec() };
        let gpu_stats = make_step_stats_from_gpu_layer_scalars(
            0,
            0.0,
            0.0,
            0,
            None,
            &["free", "ref"],
            &gpu_scalars,
            true,
        );

        assert!(
            observables.per_object_scalars["free"].contains_key("m_weight")
                && observables.per_object_scalars["ref"].contains_key("m_weight"),
            "observe_native_stacked_fields must publish per-layer m_weight"
        );
        assert!(
            (host_stats.mx - gpu_stats.mx).abs() < 1e-15
                && (host_stats.my - gpu_stats.my).abs() < 1e-15
                && (host_stats.mz - gpu_stats.mz).abs() < 1e-15,
            "masked native stacked global <m> must match GPU scalar active-cell average: host=({}, {}, {}) gpu=({}, {}, {})",
            host_stats.mx,
            host_stats.my,
            host_stats.mz,
            gpu_stats.mx,
            gpu_stats.my,
            gpu_stats.mz
        );
        assert!((host_stats.mx - (16.0 / 24.0)).abs() < 1e-15);
        assert!((host_stats.mz - (8.0 / 24.0)).abs() < 1e-15);
    }

    #[test]
    fn device_resident_custom_scalar_schedule_preserves_nonzero_terminal_stats() {
        if !is_cuda_available() {
            eprintln!("skipping custom scalar schedule terminal stats test: CUDA backend is not available");
            return;
        }

        let mut plan = make_bounded_device_resident_plan();
        // Disable relaxation so step 3 genuinely has scalar_due == false and
        // exercises the terminal GPU scalar snapshot fallback path.
        plan.relaxation = None;
        // Custom scalar schedule at 2e-13 does not land on until_seconds=3e-13 (step 3).
        let outputs = [OutputIR::Scalar {
            name: "E_total".to_string(),
            every_seconds: 2.0e-13,
        }];
        let cpu_plan = with_cpu_kernel_summary(&plan);
        let cpu = multilayer_reference::execute_reference_fdm_multilayer(
            &cpu_plan,
            3.0e-13,
            &outputs,
            None,
            None,
        )
        .expect("cpu multilayer reference with custom scalar schedule");
        let cuda = execute_cuda_fdm_multilayer(&plan, 3.0e-13, &outputs)
            .expect("device-resident multilayer run with custom scalar schedule");

        let cpu_final = cpu.result.steps.last().expect("cpu final");
        let cuda_final = cuda.result.steps.last().expect("cuda final");
        assert_eq!(cuda_final.step, 3);
        assert_eq!(cuda_final.per_object_scalars.len(), 2);
        assert!(
            cuda_final.max_torque_Apm > 0.0 && cuda_final.e_total.abs() > 0.0,
            "terminal stats must not be zeroed when final step skips scalar_schedules"
        );
        let rel_gap =
            (cuda_final.e_total - cpu_final.e_total).abs() / cpu_final.e_total.abs().max(1e-30);
        assert!(
            rel_gap < 1e-6,
            "terminal stats with custom scalar schedule must match CPU reference; rel_gap={rel_gap} cpu={} cuda={}",
            cpu_final.e_total,
            cuda_final.e_total
        );
    }
}
