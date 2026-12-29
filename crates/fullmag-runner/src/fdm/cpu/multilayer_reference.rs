//! CPU reference runner for public multilayer / multi-body FDM problems.
//!
//! Current public scope:
//! - multiple ferromagnets with body-local exchange,
//! - global demag via multilayer convolution,
//! - fixed-step Heun/RK4/RK23 stepping and stateful ABM3,
//! - scalar traces and concatenated field snapshots.

use fullmag_engine::{
    multilayer::{collapse_kernel_z_plane, FdmLayerRuntime, KernelPair, MultilayerDemagRuntime},
    step_dp45_hermite_coupled, step_rk23_hermite_coupled, AxisBoundary, CellSize,
    CoupledMechanicsTarget, CoupledMultirateStepConfig, CubicAnisotropyConfig,
    EffectiveFieldTerms, EngineError, ExchangeLlgProblem, ExchangeLlgState, FdmBoundaryPolicy,
    FdmCpuElastodynamicsEngine, GridShape, LlgConfig, MaterialParameters, MechanicalEnergySummary,
    MultilayerMagneticMapping, StaggeredMechanicalState, UniaxialAnisotropyConfig, MU0,
};
#[cfg(test)]
use fullmag_fdm_demag::compute_shifted_kernel;
use fullmag_fdm_demag::{
    compute_shifted_kernel_pair,
    descriptors::{
        ActiveMaskIdentity, CommonTransformLayout, ConvolutionMode, FdmLayerDescriptor,
        GridGeometry,
    },
    TransferBoundaryPolicy, TransferKind,
};
use fullmag_ir::{
    ExecutionPrecision, FdmMultilayerPlanIR, IntegratorChoice, OutputIR,
    RelaxationAlgorithmIR, RelaxationControlIR, StageCompletionIR,
};

use crate::artifact_pipeline::{ArtifactPipelineSender, ArtifactRecorder};
use crate::constraints::{FrozenSpinsCheckpointV1, FROZEN_SPINS_CHECKPOINT_SCHEMA};
use crate::derived_fields::max_torque_residual_apm_from_field;
use crate::fdm::artifacts::select_state_observable_field;
use crate::fdm::multilayer::make_multilayer_step_stats as make_step_stats;
use crate::fdm::schedules::{record_due_fields, record_due_fields_on_clock};
use crate::preview::{flatten_vectors, select_observables};
use crate::quantities::{
    active_fdm_multilayer_preview_quantities, normalized_quantity_name, quantity_spatial_domain,
    quantity_spec, quantity_unit,
};
use crate::relaxation::{
    llg_overdamped_uses_pure_damping, RelaxationEnergyPlateauWindow, RelaxationTorqueConfirmation,
};
use crate::schedules::{
    advance_due_schedules, collect_field_schedules, collect_scalar_schedules, is_due, same_time,
    FieldScheduleClock,
};
use crate::types::{
    ExecutedRun, ExecutionProvenance, FieldSnapshot, LivePreviewField, RunError, RunResult,
    RunStatus, StateObservables, StepAction, StepStats, StepUpdate,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const MULTILAYER_ABM3_CHECKPOINT_SCHEMA: &str = "fullmag.fdm.cpu.multilayer.abm3-checkpoint.v1";
const ABM3_DT_RELATIVE_TOLERANCE: f64 = 1.0e-12;

#[derive(Debug, Clone, Default)]
struct MultilayerMtjContextTerms {
    interlayer_couplings: Vec<fullmag_ir::ResolvedFdmInterlayerCouplingIR>,
    exchange_bias_interfaces: Vec<fullmag_ir::ResolvedFdmExchangeBiasIR>,
    interfacial_anisotropies: Vec<fullmag_ir::ResolvedFdmInterfacialAnisotropyIR>,
}

impl MultilayerMtjContextTerms {
    fn is_empty(&self) -> bool {
        self.interlayer_couplings.is_empty()
            && self.exchange_bias_interfaces.is_empty()
            && self.interfacial_anisotropies.is_empty()
    }
}

#[derive(Debug, Clone)]
struct LayerContext {
    magnet_name: String,
    origin: [f64; 3],
    convolution_grid: [usize; 3],
    convolution_cell_size: [f64; 3],
    needs_transfer: bool,
    transfer_boundary_policy: TransferBoundaryPolicy,
    problem: ExchangeLlgProblem,
    mtj_terms: std::sync::Arc<MultilayerMtjContextTerms>,
}

/// Persistent CPU multilayer ABM3 state.  The history is stored newest first
/// and is deliberately kept in native-layer order, matching the public
/// `FdmMultilayerPlanIR` carrier and the Frozen Spins mask.
#[derive(Debug, Clone, Default, PartialEq)]
struct MultilayerAbm3History {
    rhs_history: Vec<Vec<Vec<[f64; 3]>>>,
    rhs_times_seconds: Vec<f64>,
    startup_steps: u32,
    last_dt: f64,
    history_resets: u64,
}

impl MultilayerAbm3History {
    fn is_ready(&self) -> bool {
        self.startup_steps >= 3 && self.rhs_history.len() == 3
    }

    fn restart_if_dt_changed(&mut self, dt: f64) {
        if self.last_dt > 0.0 {
            let scale = self.last_dt.abs().max(dt.abs()).max(f64::MIN_POSITIVE);
            if (dt - self.last_dt).abs() > ABM3_DT_RELATIVE_TOLERANCE * scale {
                self.restart();
            }
        }
    }

    fn restart(&mut self) {
        let had_history = self.startup_steps != 0
            || self.last_dt != 0.0
            || !self.rhs_history.is_empty()
            || !self.rhs_times_seconds.is_empty();
        let history_resets = self.history_resets.saturating_add(u64::from(had_history));
        *self = Self {
            history_resets,
            ..Self::default()
        };
    }

    fn push(&mut self, rhs: Vec<Vec<[f64; 3]>>, time_seconds: f64, dt: f64) {
        self.restart_if_dt_changed(dt);
        self.rhs_history.insert(0, rhs);
        self.rhs_times_seconds.insert(0, time_seconds);
        self.rhs_history.truncate(3);
        self.rhs_times_seconds.truncate(3);
        self.startup_steps = (self.startup_steps + 1).min(3);
        self.last_dt = dt;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MultilayerAbm3CheckpointV1 {
    schema: String,
    plan_sha256: String,
    layer_grid: Vec<[usize; 3]>,
    layer_lengths: Vec<usize>,
    step: u64,
    time_seconds: f64,
    last_dt: f64,
    startup_steps: u32,
    history_resets: u64,
    magnetization: Vec<Vec<[f64; 3]>>,
    /// Newest accepted RHS first; each slot preserves native layer/cell order.
    rhs_history: Vec<Vec<Vec<[f64; 3]>>>,
    rhs_times_seconds: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frozen_spins: Option<FrozenSpinsCheckpointV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frozen_mask_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frozen_activation_epoch: Option<u64>,
}

pub(crate) fn execute_reference_fdm_multilayer(
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<(&[u32; 3], crate::LiveFieldCadence, Option<&serde_json::Value>, &mut dyn FnMut(StepUpdate) -> StepAction)>,
    artifact_writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    execute_reference_fdm_multilayer_with_checkpoint(
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        None,
    )
}

pub(crate) fn execute_reference_fdm_multilayer_with_checkpoint(
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    mut live: Option<(&[u32; 3], crate::LiveFieldCadence, Option<&serde_json::Value>, &mut dyn FnMut(StepUpdate) -> StepAction)>,
    artifact_writer: Option<ArtifactPipelineSender>,
    checkpoint: Option<serde_json::Value>,
) -> Result<ExecutedRun, RunError> {
    let direct_multilayer_bb = is_multilayer_projected_gradient_bb(plan);
    let has_bidirectional_mech = plan.elastodynamics.as_ref().is_some_and(|mechanics| {
        mechanics.mode != fullmag_ir::FdmMechanicalModeIR::PrescribedStrain
    });
    if has_bidirectional_mech {
        crate::schedules::mechanical_stage_end(0.0, until_seconds, plan.relaxation.is_some())?;
        if live.is_some() || checkpoint.is_some() {
            return Err(RunError {
                message: "bidirectional multilayer FDM CPU elastodynamics does not support live preview/callbacks or checkpoints yet".to_string(),
            });
        }
        if direct_multilayer_bb {
            return Err(RunError {
                message: "bidirectional multilayer FDM CPU elastodynamics does not support direct PG-BB minimization yet; use LLG overdamped relaxation or single-grid PG-BB".to_string(),
            });
        }
        if plan.tier2_spin_transport.is_some() {
            return Err(RunError {
                message: "combined multilayer elastodynamics + Tier-2 spin transport is unsupported in v1".to_string(),
            });
        }
        if plan.integrator == IntegratorChoice::Abm3 {
            return Err(RunError {
                message: "IntegratorChoice::Abm3 is not supported for bidirectional multilayer FDM CPU elastodynamics; select Heun, Rk4, Rk23, or Rk45".to_string(),
            });
        }
    }
    if direct_multilayer_bb {
        if plan.tier2_spin_transport.is_some() {
            return Err(RunError {
                message: "mtj_relaxation_nonconservative_stt_forbidden: multilayer FDM ProjectedGradientBb relaxation forbids non-conservative Tier-2 spin-transport torque".to_string(),
            });
        }
        validate_multilayer_bb_scope(plan)?;
        if checkpoint.is_some() {
            return Err(RunError {
                message: "FDM multilayer PG-BB does not accept an LLG or ABM3 checkpoint".into(),
            });
        }
    } else {
        crate::fdm::reject_adaptive_multilayer_plan(plan)?;
    }
    let mut tier2_driver = super::multilayer_tier2_driver::MultilayerTier2Driver::from_plan(plan)?;
    if let Some(layer) = plan
        .layers
        .iter()
        .find(|layer| layer.transfer_kind == "unsupported")
    {
        return Err(RunError {
            message: format!(
                "FDM multilayer runtime refuses unsupported transfer_kind='unsupported' for layer_id='{}' magnet_name='{}' before context or kernel allocation",
                layer.layer_id, layer.magnet_name
            ),
        });
    }
    crate::fdm::validate_multilayer_grid_budget(
        plan,
        fullmag_fdm_demag::KernelAdmissionModel::CpuFp64Catalog,
    )?;
    if !direct_multilayer_bb && until_seconds <= 0.0 {
        return Err(RunError {
            message: "until_seconds must be positive".to_string(),
        });
    }
    if plan.precision != ExecutionPrecision::Double {
        return Err(RunError {
            message: "public multilayer FDM CPU runner supports only double precision".to_string(),
        });
    }
    let thermal_active = match plan.temperature {
        Some(temp) => {
            if !temp.is_finite() || temp < 0.0 {
                return Err(RunError {
                    message: format!("invalid multilayer FDM thermal temperature {temp}"),
                });
            }
            temp > 0.0
        }
        None => false,
    };
    if thermal_active {
        if direct_multilayer_bb || plan.relaxation.is_some() {
            return Err(RunError {
                message: "thermal relaxation is unsupported on public multilayer FDM CPU runner"
                    .to_string(),
            });
        }
        if plan.integrator != IntegratorChoice::Heun {
            return Err(RunError {
                message: format!(
                    "multilayer FDM CPU thermal sLLG requires fixed-step Heun integrator, got {:?}",
                    plan.integrator
                ),
            });
        }
        if checkpoint.is_some() {
            return Err(RunError {
                message: "thermal multilayer FDM CPU execution does not support ABM3 checkpoints"
                    .to_string(),
            });
        }
    }
    let resolved_thermal_seed =
        resolve_multilayer_thermal_seed(plan.temperature, plan.thermal_seed_config.as_ref())?;
    let integrator = match plan.integrator {
        IntegratorChoice::Heun => fullmag_engine::TimeIntegrator::Heun,
        IntegratorChoice::Rk4 => fullmag_engine::TimeIntegrator::RK4,
        IntegratorChoice::Rk23 => fullmag_engine::TimeIntegrator::RK23,
        IntegratorChoice::Rk45 => fullmag_engine::TimeIntegrator::RK45,
        IntegratorChoice::Abm3 => fullmag_engine::TimeIntegrator::ABM3,
    };
    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());

    let (contexts, mut states) = build_contexts_and_states(
        plan,
        integrator,
        pure_damping_relax,
        resolved_thermal_seed,
    )?;
    let mut mtj_driver = super::multilayer_mtj_driver::MultilayerMtjDriver::from_plan(plan)?;
    let demag_runtime = if plan.enable_demag {
        Some(build_multilayer_demag_runtime(plan)?)
    } else {
        None
    };
    if let Some(runtime) = demag_runtime.as_ref() {
        let telemetry = runtime.telemetry();
        let logical_bytes = telemetry
            .kernel_catalog_spectrum_bytes
            .checked_add(telemetry.kernel_pair_binding_bytes)
            .ok_or_else(|| RunError {
                message: "FDM multilayer CPU runtime kernel memory overflow".to_string(),
            })?;
        if telemetry.unique_kernel_count as u32 != plan.planner_summary.estimated_unique_kernels
            || telemetry.pair_count as u32 != plan.planner_summary.estimated_pair_kernels
            || logical_bytes != plan.planner_summary.estimated_kernel_bytes as usize
        {
            return Err(RunError {
                message: format!(
                    "FDM multilayer CPU runtime catalog disagrees with planner: runtime_unique={} planner_unique={} runtime_pairs={} planner_pairs={} runtime_bytes={logical_bytes} planner_bytes={}",
                    telemetry.unique_kernel_count,
                    plan.planner_summary.estimated_unique_kernels,
                    telemetry.pair_count,
                    plan.planner_summary.estimated_pair_kernels,
                    plan.planner_summary.estimated_kernel_bytes
                ),
            });
        }
    }

    let active_mask = multilayer_active_mask(plan);
    let mut frozen_spins = plan
        .frozen_spins
        .as_ref()
        .map(|frozen_plan| {
            fullmag_engine::FrozenSpinsState::capture_at_activation(
                frozen_plan,
                active_mask.as_deref(),
                &flatten_layers(
                    &states
                        .iter()
                        .map(|state| state.magnetization().to_vec())
                        .collect::<Vec<_>>(),
                ),
            )
            .map_err(|error| RunError {
                message: format!("multilayer Frozen Spins activation: {error}"),
            })
        })
        .transpose()?;
    let mut abm3_history = (!direct_multilayer_bb && plan.integrator == IntegratorChoice::Abm3)
        .then(MultilayerAbm3History::default);
    let mut step_count = 0u64;
    let mut mechanical_grid = crate::schedules::MechanicalGrid::default();
    if let Some(checkpoint) = checkpoint {
        let (restored_frozen, restored_history, restored_step) =
            restore_multilayer_abm3_checkpoint(plan, checkpoint, &mut states)?;
        frozen_spins = restored_frozen;
        abm3_history = Some(restored_history);
        step_count = restored_step;
    }
    let initial_magnetization = flatten_layers(
        &states
            .iter()
            .map(|state| state.magnetization().to_vec())
            .collect::<Vec<_>>(),
    );
    let timestep_policy = if direct_multilayer_bb {
        None
    } else {
        Some(crate::resolve_timestep_policy(
            Some(plan.integrator),
            plan.fixed_timestep,
            None,
            crate::types::TimestepExecutionLane::fdm_cpu(),
        )?)
    };
    let dt = timestep_policy.as_ref().map(|policy| {
        abm3_history
            .as_ref()
            .and_then(|history| (history.last_dt > 0.0).then_some(history.last_dt))
            .unwrap_or_else(|| policy.initial_dt())
    });
    let mut steps: Vec<StepStats> = Vec::new();
    let fdm_fft_execution = super::reference::resolve_cpu_fft_execution_for_demag(
        plan.enable_demag,
        plan.fft.as_ref(),
    )?;
    let fft_backend = fdm_fft_execution
        .as_ref()
        .map(|execution| execution.executed_backend.clone());
    let mut provenance = ExecutionProvenance {
        charge_transport: None,
        transport_modules: Vec::new(),
        fdm_gpu_transport_telemetry: None,
        fdm_cpu_state_layout: None,
        fdm_gpu_execution_receipt: None,
        fdm_gpu_step_transaction_telemetry: None,
        fdm_gpu_observation_policy: None,
        fdm_gpu_endpoint_cache_telemetry: None,
        cpu_fixed_coupling: None,
        fdm_cpu_step_transaction_telemetry: None,
        fdm_cpu_evaluation_telemetry: None,
        fdm_fft_execution,
        fem_gpu_execution_receipt: None,
        fem_gpu_minimizer_execution_receipt: None,
        fem_mech_submesh_node_indices: None,
        fem_mechanics_v21_telemetry: None,
        fem_mechanics_v22_telemetry: None,
        piezoelectric_telemetry: None,
        executed_physics_kinds: Vec::new(),
        executed_physics_module_ids: Vec::new(),
        execution_engine: "cpu_reference_multilayer".to_string(),
        precision: "double".to_string(),
        demag_operator_kind: if plan.enable_demag {
            Some("multilayer_tensor_fft_newell".to_string())
        } else {
            None
        },
        fft_backend,
        device_name: None,
        compute_capability: None,
        cuda_driver_version: None,
        cuda_runtime_version: None,
        lossy_fallback_used: false,
        resolved_fallback: None,
        fem_eigen_execution_resolution: None,
        fem_eigen_native_execution_attestation: None,
        fem_crossover_decision: None,
        ignored_terms: Vec::new(),
        random_seed: None,
        requested_integrator: None,
        resolved_integrator: None,
        requested_energy_minimizer: None,
        resolved_energy_minimizer: None,
        energy_minimizer_realization: None,
        fem_direct_minimizer_policy: None,
        requested_demag_realization: None,
        resolved_demag_realization: None,
        timestep_policy,
        fdm_multilayer_transfer_telemetry: None,
        fdm_multilayer_stage_telemetry: None,
        dt_policy: None,
        llg_mode: None,
        mfem_device: None,
        mfem_version: None,
        hypre_version: None,
        demag_refresh_interval_s: None,
        fem_assembly_mode: None,
        fem_execution_mode: None,
        fem_gpu_qualification_status: None,
        fem_exchange_operator_mode: None,
        fem_data_residency: None,
        uses_cuda_kernels: None,
        uses_gpu_poisson: None,
        fem_demag_operator_mode: None,
        hypre_execution_policy: None,
        demag_residency: None,
        hot_loop_host_sync_count: None,
        hot_loop_exchange_h2d_bytes: None,
        hot_loop_exchange_d2h_bytes: None,
        hot_loop_exchange_host_sync_count: None,
        hot_loop_compute_h2d_bytes: None,
        hot_loop_compute_d2h_bytes: None,
        hot_loop_compute_host_sync_count: None,
        hot_loop_control_scalar_d2h_bytes: None,
        hot_loop_control_scalar_host_sync_count: None,
        fem_gpu_state_allocated: None,
        fem_gpu_state_node_count: None,
        fem_gpu_state_dof_len: None,
        fem_gpu_state_stage_count: None,
        fem_gpu_state_device_bytes: None,
        fem_gpu_state_reduction_workspace_bytes: None,
        fem_gpu_rk_exchange_only_enabled: None,
        fem_gpu_rk_stage_count: None,
        fem_gpu_rk_uses_cuda_kernels: None,
        fem_gpu_rk_allows_exchange_host_sync: None,
        fem_gpu_rk_stage_exchange_device_resident: None,
        fem_gpu_rk_block_reason: None,
        requested_cpu_threads: None,
        resolved_cpu_threads: None,
        requested_fem_omp_threads: None,
        effective_fem_omp_threads: None,
        fem_poisson_demag: None,
        fem_bem_demag: None,
        resolved_realization: None,
        resolved_linear_solver: None,
        fdm_cpu_native_hpc: None,
        gpu_selection: None,
        hysteresis_supervisor: None,
    };
    provenance.random_seed = resolved_thermal_seed;
    if direct_multilayer_bb {
        crate::relaxation::apply_energy_minimizer_provenance(
            &mut provenance,
            plan.relaxation.as_ref(),
        );
        provenance.energy_minimizer_realization =
            Some("cpu_reference_multilayer_projected_gradient_bb".to_string());
        provenance.requested_integrator = None;
        provenance.resolved_integrator = None;
        provenance.timestep_policy = None;
    }
    let mut artifacts = if let Some(writer) = artifact_writer {
        ArtifactRecorder::streaming(provenance.clone(), writer)
    } else {
        ArtifactRecorder::in_memory(provenance.clone())
    };

    if direct_multilayer_bb {
        return execute_reference_fdm_multilayer_bb(
            plan.relaxation
                .as_ref()
                .expect("PG-BB dispatch requires relaxation control"),
            contexts,
            states,
            demag_runtime,
            active_mask,
            initial_magnetization,
            outputs,
            live,
            artifacts,
        );
    }

    let dt = dt.ok_or_else(|| RunError {
        message: "LLG multilayer execution requires a resolved timestep policy".into(),
    })?;

    let mut scalar_schedules = collect_scalar_schedules(outputs)?;
    let all_field_schedules = collect_field_schedules(outputs)?;
    let (mut mech_field_schedules, mut field_schedules): (Vec<_>, Vec<_>) = all_field_schedules
        .into_iter()
        .partition(|s| super::elastodynamics_driver::is_mechanical_field_name(&s.name) ||
            (s.name == "eden_total" && plan.elastodynamics.is_some()));
    let default_scalar_trace = scalar_schedules.is_empty();
    let track_vortex =
        crate::fdm::multilayer::outputs_request_vortex_core(outputs) || artifacts.requests_vortex_core();
    let vortex_tracker = artifacts
        .vortex_tracker_params()
        .cloned()
        .unwrap_or_else(|| crate::fdm::multilayer::resolve_vortex_tracker_params(plan, None));

    let mut mech_coupled: Option<(
        FdmCpuElastodynamicsEngine,
        StaggeredMechanicalState,
        MultilayerMagneticMapping,
    )> = if let Some(elasto_plan) = plan
        .elastodynamics
        .as_ref()
        .filter(|e| e.mode != fullmag_ir::FdmMechanicalModeIR::PrescribedStrain)
    {
        let periodic_axes = plan.periodicity.as_ref().map_or([false; 3], |p| {
            [
                p.axes[0] == fullmag_ir::AxisBoundary::Periodic,
                p.axes[1] == fullmag_ir::AxisBoundary::Periodic,
                p.axes[2] == fullmag_ir::AxisBoundary::Periodic,
            ]
        });
        let mut engine = FdmCpuElastodynamicsEngine::new(elasto_plan, periodic_axes)
            .map_err(|e| RunError {
                message: format!("initializing multilayer FDM CPU elastodynamics engine: {e}"),
            })?;
        let mut mat_gamma0 = Vec::with_capacity(elasto_plan.materials_voigt_lab.len());
        let mut mat_alpha = Vec::with_capacity(elasto_plan.materials_voigt_lab.len());
        for row in &elasto_plan.materials_voigt_lab {
            let matched = plan.layers.iter().find(|layer| {
                layer.object_id == row.object_id || layer.magnet_name == row.geometry_name
            });
            mat_gamma0.push(if row.is_ferromagnet {
                plan.gyromagnetic_ratio
            } else {
                0.0
            });
            mat_alpha.push(matched.map_or(0.0, |layer| layer.material.damping));
        }
        engine.set_barnett_material_params(&mat_gamma0, &mat_alpha);
        let mut mech_state = engine.initial_state();
        let mapping =
            MultilayerMagneticMapping::from_multilayer_plan(plan, &engine.grid).map_err(|e| {
                RunError {
                    message: format!("building multilayer overlap mapping: {e}"),
                }
            })?;
        if elasto_plan.mode == fullmag_ir::FdmMechanicalModeIR::Quasistatic {
            let layer_ms: Vec<&[[f64; 3]]> = states.iter().map(|s| s.magnetization()).collect();
            engine
                .solve_quasistatic_multilayer(
                    &mut mech_state,
                    &mapping,
                    &layer_ms,
                    current_time(&states),
                )
                .map_err(|e| RunError {
                    message: format!("multilayer initial quasistatic solve failed: {e}"),
                })?;
        }
        Some((engine, mech_state, mapping))
    } else {
        None
    };

    let start = current_time(&states);
    let output_clock = FieldScheduleClock::for_mechanics(plan.elastodynamics.is_some()).at_origin(start);
    if output_clock.is_mechanical() {
        artifacts.start_field_schedule(start, output_clock)?;
        for schedule in scalar_schedules.iter_mut()
            .chain(&mut field_schedules)
            .chain(&mut mech_field_schedules)
        {
            schedule.next_time = start;
        }
    }

    let eval_ml_mech_summary_and_h_mel = |mech: &mut Option<(
        FdmCpuElastodynamicsEngine,
        StaggeredMechanicalState,
        MultilayerMagneticMapping,
    )>,
                                          cur_states: &[ExchangeLlgState]|
     -> Result<Option<(MechanicalEnergySummary, Vec<Vec<[f64; 3]>>)>, RunError> {
        let Some((eng, mst, map)) = mech.as_mut() else {
            return Ok(None);
        };
        let layer_ms: Vec<&[[f64; 3]]> = cur_states.iter().map(|s| s.magnetization()).collect();
        let mut layer_h_mel: Vec<Vec<[f64; 3]>> = cur_states
            .iter()
            .map(|s| vec![[0.0; 3]; s.magnetization().len()])
            .collect();
        let summary = {
            let mut refs: Vec<&mut [[f64; 3]]> =
                layer_h_mel.iter_mut().map(|v| v.as_mut_slice()).collect();
            eng.add_h_mel_and_energies_multilayer(
                mst,
                map,
                &layer_ms,
                current_time(cur_states),
                &mut refs,
            )
            .map_err(|e| RunError {
                message: format!("multilayer mechanical energy & H_mel eval failed: {e}"),
            })?
        };
        Ok(Some((summary, layer_h_mel)))
    };

    let has_piezo = plan
        .elastodynamics
        .as_ref()
        .is_some_and(|p| p.has_piezoelectricity);
    let apply_mech_to_stats = |stats: &mut StepStats, summary: Option<MechanicalEnergySummary>| {
        if let Some(m) = summary {
            stats.e_mel = m.e_mel;
            stats.e_el = m.e_el;
            stats.e_kin_el = m.e_kin_el;
            stats.e_elec = m.e_elec;
            stats.h_piezo = m.h_piezo;
            stats.elastic_residual_norm = m.elastic_residual_norm;
            stats.gauss_residual_norm = m.gauss_residual_norm;
            stats.e_total += if has_piezo { m.h_piezo } else { m.e_el } + m.e_mel + m.e_kin_el;
        }
    };

    // Spatial energy densities live on the scalar carrier. Always use the
    // full observed state, including the IEC quadrature, at the same clock
    // as the other fields. Mechanical totals have a separate schedule.
    let record_magnetic_fields = |
        states: &[ExchangeLlgState],
        obs: &StateObservables,
        step: u64,
        time: f64,
        dt: f64,
        schedules: &mut [crate::schedules::OutputSchedule],
        artifacts: &mut ArtifactRecorder,
        terminal: bool,
    | -> Result<(), RunError> {
        if !terminal && !schedules.iter().any(|s| matches!(s.name.as_str(), "eden_ex" | "eden_total")) {
            return record_due_fields_on_clock(obs, step, time, dt, schedules, artifacts, output_clock);
        }
        for schedule in schedules {
            let due = if terminal {
                schedule.last_sampled_time != Some(time)
            } else {
                output_clock.output_due(schedule, time)
            };
            if !due {
                continue;
            }
            let name = match schedule.name.as_str() {
                "eden_ex" => "eden_ex",
                "eden_total" => "eden_total",
                _ => {
                    if terminal {
                        // This local schedule will not be resumed after finalization.
                        schedule.next_time = time;
                    }
                    record_due_fields_on_clock(
                        obs, step, time, dt, std::slice::from_mut(schedule), artifacts, output_clock,
                    )?;
                    continue;
                }
            };
            let mut fields = build_multilayer_scalar_fields(plan, &contexts, states, obs, &[name])?;
            let values = fields.remove(name).ok_or_else(|| RunError {
                message: format!("missing multilayer scalar field '{name}'"),
            })?;
            artifacts.record_field_snapshot(FieldSnapshot::spatial_scalar(name, step, time, dt, values))?;
            if !terminal {
                output_clock.advance_outputs(std::slice::from_mut(schedule), time);
            }
            schedule.last_sampled_time = Some(time);
        }
        Ok(())
    };

    let record_ml_mech_fields = |mech: &mut Option<(
        FdmCpuElastodynamicsEngine,
        StaggeredMechanicalState,
        MultilayerMagneticMapping,
    )>,
                                 cur_states: &[ExchangeLlgState],
                                 observables: &StateObservables,
                                 mtj_driver: Option<&super::multilayer_mtj_driver::MultilayerMtjDriver>,
                                 step: u64,
                                 time: f64,
                                 solver_dt: f64,
                                 schedules: &mut [crate::schedules::OutputSchedule],
                                 force_all: bool,
                                 artifacts: &mut ArtifactRecorder|
     -> Result<(), RunError> {
        if schedules.is_empty() {
            return Ok(());
        }
        let due_indices: Vec<usize> = schedules
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                if force_all {
                    s.last_sampled_time != Some(time)
                } else {
                    output_clock.output_due(s, time)
                }
            })
            .map(|(i, _)| i)
            .collect();
        if due_indices.is_empty() {
            return Ok(());
        }
        let Some((eng, mst, map)) = mech.as_mut() else {
            if plan.elastodynamics.as_ref().is_some_and(|p| p.mode == fullmag_ir::FdmMechanicalModeIR::PrescribedStrain) {
                for &idx in &due_indices {
                    let name = schedules[idx].name.as_str();
                    let vector = name == "H_mel";
                    if name == "eden_total" {
                        let mut fields = build_multilayer_scalar_fields(plan, &contexts, cur_states, observables, &["eden_total"])?;
                        artifacts.record_field_snapshot(FieldSnapshot { name: name.into(), step, time, solver_dt,
                            component_count: 1, component_order: "scalar".into(), location: "sample".into(), scope: "full".into(),
                            revision: step.saturating_add(1), values: fields.remove("eden_total").unwrap_or_default() })?;
                        schedules[idx].last_sampled_time = Some(time);
                        continue;
                    }
                    if !vector && name != "eden_mel" {
                        return Err(RunError { message: format!("prescribed strain does not evolve '{name}'") });
                    }
                    let mut values = Vec::new();
                    for (context, state) in contexts.iter().zip(cur_states) {
                        if vector {
                            values.extend(context.problem.magnetoelastic_field(state.magnetization()).into_iter().flatten());
                        } else {
                            values.extend(context.problem.magnetoelastic_energy_density_from_vectors(state.magnetization()));
                        }
                    }
                    artifacts.record_field_snapshot(FieldSnapshot { name: name.into(), step, time, solver_dt,
                        component_count: if vector { 3 } else { 1 }, component_order: if vector { "xyz" } else { "scalar" }.into(),
                        location: "sample".into(), scope: "full".into(), revision: step.saturating_add(1), values })?;
                    schedules[idx].last_sampled_time = Some(time);
                }
                if !force_all { output_clock.advance_outputs(schedules, time); }
            }
            return Ok(());
        };
        let layer_ms: Vec<&[[f64; 3]]> = cur_states.iter().map(|s| s.magnetization()).collect();
        // Non-mutating clone for P0.1 save-list invariance!
        let mut mst_clone = mst.clone();
        let mut native_mel = due_indices.iter().any(|&i| schedules[i].name == "eden_total")
            .then(|| layer_ms.iter().map(|m| vec![0.0; m.len()]).collect::<Vec<_>>());
        let rec = eng
            .reconstruct_multilayer_observables_with_densities(
                &mut mst_clone, map, &layer_ms, time, native_mel.as_deref_mut(),
            )
            .map_err(|e| RunError {
                message: format!("multilayer mechanical observable reconstruction failed: {e}"),
            })?;
        let mut native_total = native_mel.map(|mel| coupled_multilayer_total_density(
            &contexts, cur_states, observables, mtj_driver, mel,
        )).transpose()?;
        for &idx in &due_indices {
            let name = &schedules[idx].name;
            let snap = if name == "eden_total" {
                // All schedules due at this accepted state share its native-layer payload.
                let Some(values) = native_total.take() else { continue };
                FieldSnapshot {
                    name: name.clone(), step, time, solver_dt, component_count: 1,
                    component_order: "scalar".into(), location: "sample".into(), scope: "full".into(),
                    revision: step.saturating_add(1),
                    values,
                }
            } else {
                super::elastodynamics_driver::build_mechanical_field_snapshot(
                    name, &rec, Some(&observables.magnetoelastic_field), step, time, solver_dt,
                )?
            };
            artifacts.record_field_snapshot(snap)?;
        }
        if force_all {
            for &idx in &due_indices {
                schedules[idx].last_sampled_time = Some(time);
            }
        } else {
            output_clock.advance_outputs(schedules, time);
        }
        Ok(())
    };

    if let Some(ref mut driver) = mtj_driver {
        let layer_m_refs = states
            .iter()
            .map(ExchangeLlgState::magnetization)
            .collect::<Vec<_>>();
        let views = build_mtj_layer_views(&contexts, &layer_m_refs);
        driver.initialize_consistent_state(&views, current_time(&states))?;
    }
    if let Some(ref mut driver) = tier2_driver {
        let layer_ms = states
            .iter()
            .map(|s| s.magnetization().to_vec())
            .collect::<Vec<_>>();
        driver.initialize_consistent_state(&layer_ms, current_time(&states))?;
    }

    let initial_mech = eval_ml_mech_summary_and_h_mel(&mut mech_coupled, &states)?;
    let initial_mech_summary = initial_mech.as_ref().map(|(s, _)| *s);
    let initial_observables = observe_multilayer_with_extra_and_mtj(
        &contexts,
        &states,
        demag_runtime.as_ref(),
        initial_mech.as_ref().map(|(_, h)| h.as_slice()),
        mtj_driver.as_ref(),
        tier2_driver.as_ref(),
    )?;
    // Frozen magnetic degrees of freedom do not freeze an evolving lattice.
    let all_active_dofs_frozen = !has_bidirectional_mech && frozen_spins
        .as_ref()
        .is_some_and(fullmag_engine::FrozenSpinsState::all_active_dofs_frozen);
    if default_scalar_trace || output_clock.is_mechanical() {
        let mut stats = make_step_stats(
            step_count,
            current_time(&states),
            0.0,
            0,
            &initial_observables,
        );
        apply_mech_to_stats(&mut stats, initial_mech_summary);
        attach_cpu_mtj_and_vortex_observables(
            &mut stats,
            plan,
            &contexts,
            &states,
            &initial_observables,
            mtj_driver.as_ref(),
            track_vortex,
            &vortex_tracker,
        );
        artifacts.record_scalar(&stats)?;
        steps.push(stats);
        if output_clock.is_mechanical() {
            output_clock.advance_outputs(&mut scalar_schedules, current_time(&states));
        }
    }
    record_magnetic_fields(
        &states,
        &initial_observables,
        step_count,
        current_time(&states),
        0.0,
        &mut field_schedules,
        &mut artifacts,
        false,
    )?;
    record_ml_mech_fields(
        &mut mech_coupled,
        &states,
        &initial_observables,
        mtj_driver.as_ref(),
        step_count,
        current_time(&states),
        0.0,
        &mut mech_field_schedules,
        false,
        &mut artifacts,
    )?;

    let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();
    let mut completion_metrics = crate::relaxation::RelaxationCompletionMetrics::default();
    let mut cancelled = false;
    let mut paused = false;
    let mut last_accepted_dt = 0.0;
    if !all_active_dofs_frozen {
        while current_time(&states) < until_seconds {
            let t_step_start = current_time(&states);
            let (dt_step, coupled_endpoint) = if output_clock.is_mechanical() {
                let Some((step, end)) =
                    crate::schedules::next_coupled_step(t_step_start, until_seconds, dt)?
                else {
                    break;
                };
                (step, Some(end))
            } else {
                (dt.min(until_seconds - t_step_start), None)
            };
            let wall_start = Instant::now();
            // Stage-synchronized multilayer magnetic + mechanical stepping happens INSIDE step_multilayer!
            {
                let _thermal_guard =
                    MultilayerThermalStepGuard::enter(&contexts, dt_step, step_count, plan)?;
                step_multilayer(
                    &contexts,
                    &mut states,
                    demag_runtime.as_ref(),
                    dt_step,
                    plan.integrator,
                    frozen_spins.as_ref(),
                    abm3_history.as_mut(),
                    mech_coupled.as_mut(),
                    mtj_driver.as_mut(),
                    tier2_driver.as_mut(),
                )?;
            }
            if let Some(end) = coupled_endpoint {
                let end = mechanical_grid.advance(t_step_start, dt_step, end, until_seconds);
                for state in &mut states {
                    state.time_seconds = end;
                }
            }
            let wall_time_ns = wall_start.elapsed().as_nanos() as u64;
            last_accepted_dt = dt_step;
            step_count += 1;

            let final_abm3_checkpoint = if let Some(history) = abm3_history.as_ref() {
                Some(multilayer_abm3_checkpoint_value(
                    plan,
                    &states,
                    frozen_spins.as_ref(),
                    history,
                    step_count,
                    dt_step,
                )?)
            } else {
                None
            };

            let step_mech = eval_ml_mech_summary_and_h_mel(&mut mech_coupled, &states)?;
            let step_mech_summary = step_mech.as_ref().map(|(s, _)| *s);
            let observables = observe_multilayer_with_extra_and_mtj(
                &contexts,
                &states,
                demag_runtime.as_ref(),
                step_mech.as_ref().map(|(_, h)| h.as_slice()),
                mtj_driver.as_ref(),
                tier2_driver.as_ref(),
            )?;
            let mut latest_stats = make_step_stats(
                step_count,
                current_time(&states),
                dt_step,
                wall_time_ns,
                &observables,
            );
            apply_mech_to_stats(&mut latest_stats, step_mech_summary);
            attach_cpu_mtj_and_vortex_observables(
                &mut latest_stats,
                plan,
                &contexts,
                &states,
                &observables,
                mtj_driver.as_ref(),
                track_vortex,
                &vortex_tracker,
            );

            if default_scalar_trace
                || scalar_schedules
                    .iter()
                    .any(|s| output_clock.output_due(s, latest_stats.time))
            {
                artifacts.record_scalar(&latest_stats)?;
                steps.push(latest_stats.clone());
                output_clock.advance_outputs(&mut scalar_schedules, latest_stats.time);
            }

            record_magnetic_fields(
                &states,
                &observables,
                latest_stats.step,
                latest_stats.time,
                latest_stats.dt,
                &mut field_schedules,
                &mut artifacts,
                false,
            )?;
            record_ml_mech_fields(
                &mut mech_coupled,
                &states,
                &observables,
                mtj_driver.as_ref(),
                latest_stats.step,
                latest_stats.time,
                latest_stats.dt,
                &mut mech_field_schedules,
                false,
                &mut artifacts,
            )?;

            if let Some((grid, field_cadence, layout, on_step)) = live.as_mut() {
                let magnetization = field_cadence
                    .multilayer_field_due_at(latest_stats.step, latest_stats.is_physical_observation().then_some(latest_stats.time))
                    .then(|| flatten_vectors(&observables.magnetization));
                let magnetization_carrier = magnetization.as_ref().and_then(|_| {
                    crate::types::fdm_multilayer_live_magnetization_carrier(
                        *layout,
                        &latest_stats,
                    )
                });
                let cached_preview_fields = if magnetization.is_some()
                    && field_cadence.publishes_full_catalog()
                {
                    match live_fields_from_observables(plan, &contexts, &states, &observables,
                        mech_coupled.as_mut(), mtj_driver.as_ref(), &latest_stats) {
                        Ok(fields) => {
                            latest_stats.field_materialization_states = fields.iter().map(|field| crate::types::LiveFieldMaterializationStatus {
                                quantity: field.quantity.clone(), source_step: latest_stats.step,
                                request_revision: latest_stats.step, state: crate::types::LiveFieldMaterializationState::Complete, error: None,
                            }).collect();
                            Some(fields)
                        }
                        Err(error) => {
                            eprintln!("[fullmag-runner] CPU multilayer live observation: {}", error.message);
                            latest_stats.field_materialization_states = active_fdm_multilayer_preview_quantities(
                                plan, &crate::quantities::field_materialization_quantity_ids(),
                            ).into_iter().map(|quantity| crate::types::LiveFieldMaterializationStatus {
                                quantity: quantity.into(), source_step: latest_stats.step,
                                request_revision: latest_stats.step, state: crate::types::LiveFieldMaterializationState::Error,
                                error: Some(error.message.clone()),
                            }).collect();
                            None
                        }
                    }
                } else { None };
                let action = on_step(StepUpdate {
                    coupled_checkpoint: final_abm3_checkpoint.clone(),
                    stats: latest_stats.clone(),
                    grid: [grid[0], grid[1], grid[2]],
                    fem_mesh_generation_id: None,
                    magnetization,
                    preview_field: None,
                    cached_preview_fields,
                    hysteresis_field_m_t: None,
                    hysteresis_point_index: None,
                    hysteresis_settle_step_index: None,
                    hysteresis_settle_step_kind: None,
                    hysteresis_settle_step_method: None,
                    scalar_row_due: false,
                    terminal_field_snapshot: false,
                    finished: false,
                    magnetization_carrier,
                });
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
                // The native-layer terminal payload below runs only on
                // completion; republish a step the wall-clock gate skipped.
                if let Some((grid, field_cadence, layout, on_step)) = live.as_mut() {
                    if field_cadence.take_deferred_step().is_some() {
                        let _ = on_step(crate::live_field_cadence::deferred_magnetization_update(
                            &latest_stats,
                            [grid[0], grid[1], grid[2]],
                            None,
                            flatten_vectors(&observables.magnetization),
                            crate::types::fdm_multilayer_live_magnetization_carrier(
                                *layout,
                                &latest_stats,
                            ),
                        ));
                    }
                }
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
            completion_metrics = crate::relaxation::RelaxationCompletionMetrics {
                max_torque_apm: Some(latest_stats.max_torque_Apm),
                torque_confirmed: torque_confirmation.confirmed(),
                accepted_energy_plateau_range_j: energy_plateau_range,
                steps: step_count,
                relaxation_time_s: Some(latest_stats.time),
                numerical_stagnation: false,
            };
            if stop_for_relaxation {
                break;
            }
        }
    }

    if all_active_dofs_frozen
        && plan.relaxation.is_none()
        && until_seconds.is_finite()
        && !paused
        && !cancelled
    {
        // A fully constrained multilayer dynamics stage is an analytical
        // constant-state evolution.  Advance only the observation clock and
        // materialize requested schedules; never invoke an RHS/integrator.
        let initial_time = current_time(&states);
        if scalar_schedules
            .iter()
            .any(|schedule| output_clock.output_due(schedule, initial_time))
        {
            let mut initial_stats =
                make_step_stats(step_count, initial_time, 0.0, 0, &initial_observables);
            attach_cpu_mtj_and_vortex_observables(
                &mut initial_stats,
                plan,
                &contexts,
                &states,
                &initial_observables,
                mtj_driver.as_ref(),
                track_vortex,
                &vortex_tracker,
            );
            artifacts.record_scalar(&initial_stats)?;
            steps.push(initial_stats);
            output_clock.advance_outputs(&mut scalar_schedules, initial_time);
        }
        while current_time(&states) < until_seconds {
            let next_time = scalar_schedules
                .iter()
                .chain(field_schedules.iter())
                .chain(mech_field_schedules.iter().filter(|_| plan.elastodynamics.is_some()))
                .filter(|schedule| output_clock.output_due(schedule, until_seconds))
                .map(|schedule| schedule.next_time)
                .filter(|time| time.is_finite() && *time > current_time(&states))
                .min_by(f64::total_cmp);
            let Some(next_time) = next_time else {
                break;
            };
            for state in &mut states {
                state.time_seconds = next_time.min(until_seconds);
            }
            let observables = observe_multilayer_with_mtj(
                &contexts,
                &states,
                demag_runtime.as_ref(),
                mtj_driver.as_ref(),
                tier2_driver.as_ref(),
            )?;
            let time = current_time(&states);
            let mut stats = make_step_stats(step_count, time, 0.0, 0, &observables);
            attach_cpu_mtj_and_vortex_observables(
                &mut stats,
                plan,
                &contexts,
                &states,
                &observables,
                mtj_driver.as_ref(),
                track_vortex,
                &vortex_tracker,
            );
            if scalar_schedules
                .iter()
                .any(|schedule| output_clock.output_due(schedule, time))
            {
                artifacts.record_scalar(&stats)?;
                steps.push(stats);
                output_clock.advance_outputs(&mut scalar_schedules, time);
            }
            record_magnetic_fields(
                &states,
                &observables,
                step_count,
                time,
                0.0,
                &mut field_schedules,
                &mut artifacts,
                false,
            )?;
            record_ml_mech_fields(
                &mut mech_coupled,
                &states,
                &observables,
                mtj_driver.as_ref(),
                step_count,
                time,
                0.0,
                &mut mech_field_schedules,
                false,
                &mut artifacts,
            )?;
        }
        if current_time(&states) < until_seconds {
            for state in &mut states {
                state.time_seconds = until_seconds;
            }
        }
    }

    let final_abm3_checkpoint = if let Some(history) = abm3_history.as_ref() {
        Some(multilayer_abm3_checkpoint_value(
            plan,
            &states,
            frozen_spins.as_ref(),
            history,
            step_count,
            history.last_dt,
        )?)
    } else {
        None
    };
    let final_mech = eval_ml_mech_summary_and_h_mel(&mut mech_coupled, &states)?;
    let final_mech_summary = final_mech.as_ref().map(|(s, _)| *s);
    let final_observables = observe_multilayer_with_extra_and_mtj(
        &contexts,
        &states,
        demag_runtime.as_ref(),
        final_mech.as_ref().map(|(_, h)| h.as_slice()),
        mtj_driver.as_ref(),
        tier2_driver.as_ref(),
    )?;
    let mut final_stats = make_step_stats(
        step_count,
        current_time(&states),
        last_accepted_dt,
        0,
        &final_observables,
    );
    apply_mech_to_stats(&mut final_stats, final_mech_summary);
    attach_cpu_mtj_and_vortex_observables(
        &mut final_stats,
        plan,
        &contexts,
        &states,
        &final_observables,
        mtj_driver.as_ref(),
        track_vortex,
        &vortex_tracker,
    );
    if !steps
        .iter()
        .any(|step| step.step == final_stats.step && step.time == final_stats.time)
    {
        artifacts.record_scalar(&final_stats)?;
        steps.push(final_stats.clone());
    }
    record_magnetic_fields(
        &states,
        &final_observables,
        final_stats.step,
        final_stats.time,
        final_stats.dt,
        &mut field_schedules,
        &mut artifacts,
        true,
    )?;
    record_ml_mech_fields(
        &mut mech_coupled,
        &states,
        &final_observables,
        mtj_driver.as_ref(),
        final_stats.step,
        final_stats.time,
        final_stats.dt,
        &mut mech_field_schedules,
        true,
        &mut artifacts,
    )?;

    // Multilayer fields are concatenated in native-layer order, so they cannot
    // use the ordinary `grid` preview contract (the common FFT grid is not a
    // physical carrier). Publish the final native payload explicitly as a
    // multilayer field; the API then slices it using the artifact layout.
    if !paused && !cancelled {
        if let Some((grid, _field_cadence, layout, on_step)) = live.as_mut() {
            let quantities = crate::quantities::field_materialization_quantity_ids();
            let quantities = active_fdm_multilayer_preview_quantities(plan, &quantities);
            let terminal_magnetization = flatten_vectors(&final_observables.magnetization);
            let magnetization_carrier = crate::types::fdm_multilayer_live_magnetization_carrier(
                *layout,
                &final_stats,
            );
            let mut terminal_stats = final_stats.clone();
            let source_step = final_stats.step;
            for quantity in &quantities {
                terminal_stats
                    .field_materialization_states
                    .retain(|status| status.quantity != *quantity);
                terminal_stats.field_materialization_states.push(
                    crate::types::LiveFieldMaterializationStatus {
                        quantity: (*quantity).to_string(),
                        source_step,
                        request_revision: source_step,
                        state: crate::types::LiveFieldMaterializationState::Pending,
                        error: None,
                    },
                );
            }
            for quantity in &quantities {
                let cached_preview_fields = match live_field_from_observables(
                    plan,
                    &contexts,
                    &states,
                    &final_observables,
                    mech_coupled.as_mut(),
                    mtj_driver.as_ref(),
                    &final_stats,
                    quantity,
                ) {
                    Ok(field) => {
                        terminal_stats
                            .field_materialization_states
                            .retain(|status| status.quantity != *quantity);
                        terminal_stats.field_materialization_states.push(
                            crate::types::LiveFieldMaterializationStatus {
                                quantity: (*quantity).to_string(),
                                source_step,
                                request_revision: source_step,
                                state: crate::types::LiveFieldMaterializationState::Complete,
                                error: None,
                            },
                        );
                        Some(vec![field])
                    }
                    Err(error) => {
                        eprintln!(
                            "[fullmag-runner] CPU multilayer terminal observation quantity {}: {}",
                            quantity, error.message
                        );
                        terminal_stats
                            .field_materialization_states
                            .retain(|status| status.quantity != *quantity);
                        terminal_stats.field_materialization_states.push(
                            crate::types::LiveFieldMaterializationStatus {
                                quantity: (*quantity).to_string(),
                                source_step,
                                request_revision: source_step,
                                state: crate::types::LiveFieldMaterializationState::Error,
                                error: Some(error.message),
                            },
                        );
                        None
                    }
                };
                let _ = on_step(StepUpdate {
                    stats: terminal_stats.clone(),
                    scalar_row_due: true,
                    grid: [grid[0], grid[1], grid[2]],
                    fem_mesh_generation_id: None,
                    magnetization: Some(terminal_magnetization.clone()),
                    preview_field: None,
                    cached_preview_fields,
                    hysteresis_field_m_t: None,
                    hysteresis_point_index: None,
                    hysteresis_settle_step_index: None,
                    hysteresis_settle_step_kind: None,
                    hysteresis_settle_step_method: None,
                    terminal_field_snapshot: true,
                    finished: false,
                    coupled_checkpoint: final_abm3_checkpoint.clone(),
                    magnetization_carrier: magnetization_carrier.clone(),
                });
            }
        }
    }

    if let (Some(elasto_plan), Some((_, mst, _))) =
        (plan.elastodynamics.as_ref(), mech_coupled.as_ref())
    {
        if let Some(piezo_tel) = super::elastodynamics_driver::build_fdm_piezo_telemetry(
            elasto_plan,
            mst.last_e_elec,
            mst.last_h_piezo,
            mst.last_gauss_residual_norm,
            mst.last_max_abs_phi_e_v,
        ) {
            let mut rec_prov = artifacts.provenance_snapshot();
            rec_prov.piezoelectric_telemetry = Some(piezo_tel);
            artifacts.replace_provenance_synchronously(rec_prov)?;
        }
    }

    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    let mut auxiliary_artifacts = Vec::new();
    if let Some(checkpoint) = final_abm3_checkpoint {
        auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
            relative_path: "solver/fdm_cpu_multilayer_abm3_checkpoint.v1.json".to_string(),
            bytes: serde_json::to_vec_pretty(&checkpoint).map_err(|error| RunError {
                message: format!("serializing final FDM CPU multilayer ABM3 checkpoint: {error}"),
            })?,
        });
    }
    if let Some(electrical) = mtj_driver
        .as_ref()
        .and_then(super::multilayer_mtj_driver::MultilayerMtjDriver::final_electrical_artifact)
    {
        auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
            relative_path: super::multilayer_mtj_driver::MTJ_ELECTRICAL_FINAL_ARTIFACT_PATH
                .to_string(),
            bytes: serde_json::to_vec_pretty(&electrical).map_err(|error| RunError {
                message: format!("serializing final MTJ electrical artifact: {error}"),
            })?,
        });
    }
    if let Some(tier2_artifact) = tier2_driver
        .as_ref()
        .and_then(super::multilayer_tier2_driver::MultilayerTier2Driver::final_tier2_artifact)
    {
        auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
            relative_path: super::multilayer_tier2_driver::MTJ_TIER2_FINAL_ARTIFACT_PATH
                .to_string(),
            bytes: serde_json::to_vec_pretty(&tier2_artifact).map_err(|error| RunError {
                message: format!("serializing final Tier-2 spin transport artifact: {error}"),
            })?,
        });
    }
    let status = if paused {
        RunStatus::Paused
    } else if cancelled {
        RunStatus::Cancelled
    } else {
        RunStatus::Completed
    };
    let completion = if all_active_dofs_frozen {
        StageCompletionIR {
            status: "completed".to_string(),
            converged: true,
            reason: None,
            metric: None,
            metric_name: Some(
                if plan.relaxation.is_some() {
                    "all_active_dofs_frozen_relaxation"
                } else {
                    "all_active_dofs_frozen_time_advance"
                }
                .to_string(),
            ),
            metric_value: Some(0.0),
            threshold: None,
        }
    } else {
        crate::relaxation::resolve_stage_completion(
            status,
            plan.relaxation.as_ref(),
            completion_metrics,
        )
    };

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
        auxiliary_artifacts,
        provenance,
    })
}

fn layer_cell_range(plan: &FdmMultilayerPlanIR, target_layer_index: usize) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    for (idx, layer) in plan.layers.iter().enumerate() {
        let len = layer.initial_magnetization.len();
        if idx == target_layer_index {
            return Some((offset, offset + len));
        }
        offset += len;
    }
    None
}

fn evaluate_cpu_vortex_core_row(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    observables: &StateObservables,
    tracker: &crate::fdm::multilayer::ResolvedVortexTrackerParams,
    time_s: f64,
) -> Option<fullmag_quantities::step_data::VortexCoreObservablesRow> {
    let li = tracker.target_layer_index;
    let layer = plan.layers.get(li)?;
    let context = contexts.get(li)?;
    let state = states.get(li)?;
    let (start, end) = layer_cell_range(plan, li)?;
    let h_ex_slice = (plan.enable_exchange && observables.exchange_field.len() >= end)
        .then(|| &observables.exchange_field[start..end]);
    let h_demag_slice = (plan.enable_demag && observables.demag_field.len() >= end)
        .then(|| &observables.demag_field[start..end]);
    let combined_dmi: Option<Vec<[f64; 3]>> = if plan.bulk_dmi.is_some()
        && observables.dmi_field.len() >= end
        && observables.bulk_dmi_field.len() >= end
    {
        Some(
            observables.dmi_field[start..end]
                .iter()
                .zip(observables.bulk_dmi_field[start..end].iter())
                .map(|(a, b)| [a[0] + b[0], a[1] + b[1], a[2] + b[2]])
                .collect(),
        )
    } else {
        None
    };
    let h_dmi_slice = if let Some(ref combined) = combined_dmi {
        Some(combined.as_slice())
    } else if plan.interfacial_dmi.is_some() && observables.dmi_field.len() >= end {
        Some(&observables.dmi_field[start..end])
    } else {
        None
    };
    let has_rot_dmi = plan.rotated_interfacial_dmi.is_some() || layer.rotated_interfacial_dmi.is_some();
    let h_rot_dmi_slice = (has_rot_dmi && observables.rotated_dmi_field.len() >= end)
        .then(|| &observables.rotated_dmi_field[start..end]);

    let view = fullmag_engine::mtj_observables::VortexLayerFieldView {
        grid: [
            layer.native_grid[0] as usize,
            layer.native_grid[1] as usize,
            layer.native_grid[2] as usize,
        ],
        cell_size_m: layer.native_cell_size,
        origin_xy_m: [layer.native_origin[0], layer.native_origin[1]],
        ms_apm: context.problem.material.saturation_magnetisation,
        m: state.magnetization(),
        active_mask: context.problem.active_mask.as_deref(),
        e_total_j_per_m3: None,
        h_ex_apm: h_ex_slice,
        h_demag_apm: h_demag_slice,
        external_field_apm: context.problem.terms.external_field,
        uniaxial_anisotropy: context.problem.terms.uniaxial_anisotropy.clone(),
        ms_field: context.problem.ms_field.as_deref(),
        ku1_field: context.problem.ku1_field.as_deref(),
        ku2_field: context.problem.ku2_field.as_deref(),
        anisotropy_axis_field: context.problem.anisotropy_axis_field.as_deref(),
        cubic_anisotropy: context.problem.terms.cubic_anisotropy.clone(),
        h_dmi_apm: h_dmi_slice,
        h_rotated_dmi_apm: h_rot_dmi_slice,
    };
    let obs = fullmag_engine::mtj_observables::evaluate_vortex_core_observables(
        &view,
        &tracker.config,
        time_s,
    );
    Some(crate::fdm::multilayer::vortex_core_row_from_engine(&obs))
}

#[allow(clippy::too_many_arguments)]
fn attach_cpu_mtj_and_vortex_observables(
    stats: &mut StepStats,
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    observables: &StateObservables,
    mtj_driver: Option<&super::multilayer_mtj_driver::MultilayerMtjDriver>,
    track_vortex: bool,
    tracker: &crate::fdm::multilayer::ResolvedVortexTrackerParams,
) {
    if let Some(driver) = mtj_driver {
        stats.mtj_electrical = driver.evaluate_electrical_observables();
    }
    if track_vortex {
        stats.vortex_core =
            evaluate_cpu_vortex_core_row(plan, contexts, states, observables, tracker, stats.time);
    }
}

/// Atomic pre-point rollback snapshot for [`PersistentCpuMultilayerMtjSession`].
pub(crate) struct PersistentCpuRollback {
    layer_magnetizations: Vec<Vec<[f64; 3]>>,
    times_s: Vec<f64>,
    step_count: u64,
    mtj_snapshot: Option<super::multilayer_mtj_driver::MultilayerMtjDriverRollback>,
}

/// Persistent CPU multilayer MTJ session reusing FFT demag plans, charge solver sparsity,
/// and circuit DAE allocations across sweep/hysteresis points.
pub(crate) struct PersistentCpuMultilayerMtjSession {
    plan: FdmMultilayerPlanIR,
    contexts: Vec<LayerContext>,
    original_dampings: Vec<f64>,
    states: Vec<ExchangeLlgState>,
    demag_runtime: Option<MultilayerDemagRuntime>,
    mtj_driver: Option<super::multilayer_mtj_driver::MultilayerMtjDriver>,
    frozen_spins: Option<fullmag_engine::FrozenSpinsState>,
    tracker: crate::fdm::multilayer::ResolvedVortexTrackerParams,
    step_count: u64,
    provenance: ExecutionProvenance,
}

impl PersistentCpuMultilayerMtjSession {
    pub(crate) fn create(
        plan: &FdmMultilayerPlanIR,
        pure_damping_relax: bool,
        tracker: crate::fdm::multilayer::ResolvedVortexTrackerParams,
    ) -> Result<Self, RunError> {
        if plan.temperature.is_some_and(|t| !t.is_finite() || t < 0.0) {
            return Err(RunError {
                message: format!(
                    "invalid multilayer thermal temperature {:?}",
                    plan.temperature
                ),
            });
        }
        if plan.temperature.is_some_and(|t| t > 0.0)
            && (plan.integrator != IntegratorChoice::Heun || plan.relaxation.is_some())
        {
            return Err(RunError {
                message: "persistent CPU multilayer thermal sLLG requires dynamic fixed-step Heun"
                    .to_string(),
            });
        }
        let resolved_thermal_seed =
            resolve_multilayer_thermal_seed(plan.temperature, plan.thermal_seed_config.as_ref())?;
        let integrator = match plan.integrator {
            IntegratorChoice::Heun => fullmag_engine::TimeIntegrator::Heun,
            IntegratorChoice::Rk4 => fullmag_engine::TimeIntegrator::RK4,
            IntegratorChoice::Rk23 => fullmag_engine::TimeIntegrator::RK23,
            _ => fullmag_engine::TimeIntegrator::Heun,
        };
        let (contexts, states) = build_contexts_and_states(
            plan,
            integrator,
            pure_damping_relax,
            resolved_thermal_seed,
        )?;
        let original_dampings = contexts
            .iter()
            .map(|c| c.problem.material.damping)
            .collect();
        let mut mtj_driver = super::multilayer_mtj_driver::MultilayerMtjDriver::from_plan(plan)?;
        if plan.tier2_spin_transport.is_some() {
            return Err(RunError {
                message: "mtj_tier2_unsupported_persistent_session: PersistentCpuMultilayerMtjSession does not support Tier-2 sweeps yet".to_string(),
            });
        }
        let demag_runtime = if plan.enable_demag {
            Some(build_multilayer_demag_runtime(plan)?)
        } else {
            None
        };
        let active_mask = multilayer_active_mask(plan);
        let frozen_spins = plan
            .frozen_spins
            .as_ref()
            .map(|frozen_plan| {
                fullmag_engine::FrozenSpinsState::capture_at_activation(
                    frozen_plan,
                    active_mask.as_deref(),
                    &flatten_layers(
                        &states
                            .iter()
                            .map(|state| state.magnetization().to_vec())
                            .collect::<Vec<_>>(),
                    ),
                )
                .map_err(|error| RunError {
                    message: format!("persistent CPU multilayer Frozen Spins activation: {error}"),
                })
            })
            .transpose()?;
        if let Some(ref mut driver) = mtj_driver {
            let layer_m_refs = states
                .iter()
                .map(ExchangeLlgState::magnetization)
                .collect::<Vec<_>>();
            let views = build_mtj_layer_views(&contexts, &layer_m_refs);
            driver.initialize_consistent_state(&views, current_time(&states))?;
        }
        let fdm_fft_execution = super::reference::resolve_cpu_fft_execution_for_demag(
            plan.enable_demag,
            plan.fft.as_ref(),
        )?;
        let fft_backend = fdm_fft_execution
            .as_ref()
            .map(|execution| execution.executed_backend.clone());
        let provenance = ExecutionProvenance {
            execution_engine: "cpu_reference_multilayer".to_string(),
            precision: "double".to_string(),
            demag_operator_kind: plan
                .enable_demag
                .then(|| "multilayer_tensor_fft_newell".to_string()),
            fft_backend,
            fdm_fft_execution,
            random_seed: resolved_thermal_seed,
            ..Default::default()
        };
        Ok(Self {
            plan: plan.clone(),
            contexts,
            original_dampings,
            states,
            demag_runtime,
            mtj_driver,
            frozen_spins,
            tracker,
            step_count: 0,
            provenance,
        })
    }

    pub(crate) fn current_time(&self) -> f64 {
        current_time(&self.states)
    }

    pub(crate) fn step_count(&self) -> u64 {
        self.step_count
    }

    pub(crate) fn plan(&self) -> &FdmMultilayerPlanIR {
        &self.plan
    }

    pub(crate) fn provenance(&self) -> ExecutionProvenance {
        self.provenance.clone()
    }

    pub(crate) fn set_external_field(&mut self, h_ext_apm: Option<[f64; 3]>) {
        self.plan.external_field = h_ext_apm;
        for ctx in &mut self.contexts {
            ctx.problem.terms.external_field = h_ext_apm;
        }
    }

    pub(crate) fn set_precession_enabled(&mut self, enabled: bool) {
        for ctx in &mut self.contexts {
            ctx.problem.dynamics.precession_enabled = enabled;
        }
    }

    pub(crate) fn set_damping_override(&mut self, alpha_override: Option<f64>) {
        for (ctx, &orig) in self.contexts.iter_mut().zip(self.original_dampings.iter()) {
            ctx.problem.material.damping = alpha_override.unwrap_or(orig);
        }
    }

    pub(crate) fn set_flat_magnetization(&mut self, flat_m: &[[f64; 3]]) -> Result<(), RunError> {
        let mut offset = 0usize;
        for state in &mut self.states {
            let count = state.magnetization().len();
            let end = offset.checked_add(count).ok_or_else(|| RunError {
                message: "persistent CPU multilayer magnetization slice overflow".to_string(),
            })?;
            let slice = flat_m.get(offset..end).ok_or_else(|| RunError {
                message: format!(
                    "persistent CPU multilayer magnetization length mismatch: expected at least {end}, got {}",
                    flat_m.len()
                ),
            })?;
            state
                .set_magnetization(slice.to_vec())
                .map_err(|error| RunError {
                    message: format!("persistent CPU multilayer set_magnetization failed: {error}"),
                })?;
            offset = end;
        }
        Ok(())
    }

    pub(crate) fn flat_magnetization(&self) -> Vec<[f64; 3]> {
        flatten_layers(
            &self
                .states
                .iter()
                .map(|state| state.magnetization().to_vec())
                .collect::<Vec<_>>(),
        )
    }

    pub(crate) fn layer_magnetization(&self, layer_index: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.states
            .get(layer_index)
            .map(|state| state.magnetization().to_vec())
            .ok_or_else(|| RunError {
                message: format!("layer_index {layer_index} out of range"),
            })
    }

    pub(crate) fn per_layer_m_avg(&self) -> BTreeMap<String, [f64; 3]> {
        let mut out = BTreeMap::new();
        for (ctx, state) in self.contexts.iter().zip(self.states.iter()) {
            let avg = crate::scalar_metrics::average_magnetization_components_with_active_mask(
                state.magnetization(),
                ctx.problem.active_mask.as_deref(),
            );
            out.insert(ctx.magnet_name.clone(), avg);
        }
        out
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
            self.set_external_field(Some(h));
        }
        self.plan.mtj_circuit = Some(circ.clone());
        let Some(ref mut driver) = self.mtj_driver else {
            return Err(RunError {
                message: "persistent CPU multilayer session has no MTJ transport driver".to_string(),
            });
        };
        driver.reconfigure_circuit_with_window(
            circ,
            reset_lockin,
            reset_reactive_state,
            lockin_window_start_s,
            lockin_window_end_s,
            v_dc_baseline_v,
        )?;
        let layer_m_refs = self
            .states
            .iter()
            .map(ExchangeLlgState::magnetization)
            .collect::<Vec<_>>();
        let views = build_mtj_layer_views(&self.contexts, &layer_m_refs);
        driver.initialize_consistent_state(&views, current_time(&self.states))
    }

    pub(crate) fn capture_rollback(&self) -> PersistentCpuRollback {
        PersistentCpuRollback {
            layer_magnetizations: self
                .states
                .iter()
                .map(|s| s.magnetization().to_vec())
                .collect(),
            times_s: self.states.iter().map(|s| s.time_seconds).collect(),
            step_count: self.step_count,
            mtj_snapshot: self
                .mtj_driver
                .as_ref()
                .map(super::multilayer_mtj_driver::MultilayerMtjDriver::begin_step_snapshot),
        }
    }

    pub(crate) fn restore_rollback(&mut self, snap: PersistentCpuRollback) -> Result<(), RunError> {
        for ((state, m), t) in self
            .states
            .iter_mut()
            .zip(snap.layer_magnetizations)
            .zip(snap.times_s)
        {
            state.set_magnetization(m).map_err(|error| RunError {
                message: format!("persistent CPU rollback set_magnetization failed: {error}"),
            })?;
            state.time_seconds = t;
        }
        self.step_count = snap.step_count;
        if let (Some(driver), Some(mtj_snap)) = (self.mtj_driver.as_mut(), snap.mtj_snapshot) {
            driver.rollback_step(mtj_snap);
        }
        Ok(())
    }

    pub(crate) fn step(
        &mut self,
        dt_s: f64,
        integrator: IntegratorChoice,
        include_vortex: bool,
    ) -> Result<StepStats, RunError> {
        if self.plan.temperature.is_some_and(|t| t > 0.0) && integrator != IntegratorChoice::Heun {
            return Err(RunError {
                message: format!(
                    "persistent CPU multilayer thermal sLLG requires Heun integrator, got {:?}",
                    integrator
                ),
            });
        }
        let wall_start = Instant::now();
        {
            let _thermal_guard =
                MultilayerThermalStepGuard::enter(&self.contexts, dt_s, self.step_count, &self.plan)?;
            step_multilayer(
                &self.contexts,
                &mut self.states,
                self.demag_runtime.as_ref(),
                dt_s,
                integrator,
                self.frozen_spins.as_ref(),
                None,
                None,
                self.mtj_driver.as_mut(),
                None,
            )?;
        }
        let wall_time_ns = wall_start.elapsed().as_nanos() as u64;
        self.step_count += 1;
        let observables = observe_multilayer_with_mtj(
            &self.contexts,
            &self.states,
            self.demag_runtime.as_ref(),
            self.mtj_driver.as_ref(),
            None,
        )?;
        let mut stats = make_step_stats(
            self.step_count,
            current_time(&self.states),
            dt_s,
            wall_time_ns,
            &observables,
        );
        attach_cpu_mtj_and_vortex_observables(
            &mut stats,
            &self.plan,
            &self.contexts,
            &self.states,
            &observables,
            self.mtj_driver.as_ref(),
            include_vortex,
            &self.tracker,
        );
        Ok(stats)
    }

    pub(crate) fn snapshot_observables(
        &self,
        include_vortex: bool,
    ) -> Result<StepStats, RunError> {
        let observables = observe_multilayer_with_mtj(
            &self.contexts,
            &self.states,
            self.demag_runtime.as_ref(),
            self.mtj_driver.as_ref(),
            None,
        )?;
        let mut stats = make_step_stats(
            self.step_count,
            current_time(&self.states),
            0.0,
            0,
            &observables,
        );
        attach_cpu_mtj_and_vortex_observables(
            &mut stats,
            &self.plan,
            &self.contexts,
            &self.states,
            &observables,
            self.mtj_driver.as_ref(),
            include_vortex,
            &self.tracker,
        );
        Ok(stats)
    }

    pub(crate) fn evaluate_zero_bias_electrical(
        &mut self,
    ) -> Result<fullmag_quantities::step_data::MtjElectricalObservablesRow, RunError> {
        let Some(ref mut driver) = self.mtj_driver else {
            return Err(RunError {
                message: "persistent CPU multilayer session has no MTJ transport driver".to_string(),
            });
        };
        let layer_m_refs = self
            .states
            .iter()
            .map(ExchangeLlgState::magnetization)
            .collect::<Vec<_>>();
        let views = build_mtj_layer_views(&self.contexts, &layer_m_refs);
        driver.evaluate_zero_bias_probe(&views, current_time(&self.states))
    }

    pub(crate) fn electrical_detail(
        &self,
    ) -> Option<(
        fullmag_engine::circuit::MtjCircuitStageState,
        fullmag_engine::multilayer_mtj_transport::MtjBreakdownInfo,
        f64,
    )> {
        let driver = self.mtj_driver.as_ref()?;
        let state = driver.circuit_stage_state().unwrap_or_default();
        let bd = driver.last_breakdown();
        let r_p_ref = driver.r_p_ref_ohm();
        Some((state, bd, r_p_ref))
    }
}

fn validate_multilayer_bb_scope(plan: &FdmMultilayerPlanIR) -> Result<(), RunError> {
    fullmag_plan::fdm_multilayer_projected_bb_error(plan)
        .map_or(Ok(()), |message| Err(RunError { message }))
}

fn is_multilayer_projected_gradient_bb(plan: &FdmMultilayerPlanIR) -> bool {
    plan.relaxation.as_ref().is_some_and(|control| {
        control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb
    })
}

fn execute_reference_fdm_multilayer_bb(
    control: &RelaxationControlIR,
    contexts: Vec<LayerContext>,
    mut states: Vec<ExchangeLlgState>,
    demag_runtime: Option<MultilayerDemagRuntime>,
    active_mask: Option<Vec<bool>>,
    initial_magnetization: Vec<[f64; 3]>,
    outputs: &[OutputIR],
    mut live: Option<(
        &[u32; 3],
        crate::LiveFieldCadence,
        Option<&serde_json::Value>,
        &mut dyn FnMut(StepUpdate) -> StepAction,
    )>,
    mut artifacts: ArtifactRecorder,
) -> Result<ExecutedRun, RunError> {
    let (ms_apm, volumes_m3) = multilayer_bb_metric_arrays(&contexts, &states, active_mask.as_deref())?;
    let initial_observables = observe_multilayer(&contexts, &states, demag_runtime.as_ref())?;
    if initial_observables.magnetization != initial_magnetization {
        return Err(RunError {
            message: "CPU multilayer PG-BB initial observation differs from the authored native state".into(),
        });
    }

    let mut scalar_schedules = collect_scalar_schedules(outputs)?;
    let mut field_schedules = collect_field_schedules(outputs)?;
    let mut sampled_field_steps = BTreeMap::<String, u64>::new();
    let default_scalar_trace = scalar_schedules.is_empty();
    let mut steps = Vec::<StepStats>::new();
    let mut last_artifact_scalar_step = None;
    let mut last_live_payload_at = None::<Instant>;

    let mut evaluate = |magnetization: &[[f64; 3]]| {
        install_multilayer_magnetization_exact(&mut states, magnetization)?;
        observe_multilayer(&contexts, &states, demag_runtime.as_ref())
    };
    let mut observe = |event: crate::relaxation::multilayer_bb::MultilayerBbEvent<'_>| {
        match event {
            crate::relaxation::multilayer_bb::MultilayerBbEvent::Accepted {
                observables,
                stats,
            } => {
                let scalar_due = default_scalar_trace
                    || scalar_schedules
                        .iter()
                        .any(|schedule| is_due(stats.time, schedule.next_time));
                if scalar_due {
                    artifacts.record_scalar(stats)?;
                    last_artifact_scalar_step = Some(stats.step);
                    steps.push(stats.clone());
                    advance_due_schedules(&mut scalar_schedules, stats.time);
                }

                record_multilayer_bb_due_fields(
                    observables,
                    stats.step,
                    stats.time,
                    stats.dt,
                    &mut field_schedules,
                    &mut sampled_field_steps,
                    &mut artifacts,
                )?;
                let autosave_fields = accepted_step_autosave_fields(&mut artifacts, stats.step, false);
                record_multilayer_bb_autosave_fields(
                    &autosave_fields,
                    observables,
                    stats.step,
                    stats.time,
                    stats.dt,
                    &mut sampled_field_steps,
                    &mut artifacts,
                )?;

                let payload_interval_elapsed = last_live_payload_at
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(2));
                let live_payload_enabled = live
                    .as_ref()
                    .is_some_and(|(_, field_cadence, _, _)| field_cadence.every_n() != u64::MAX);
                let live_payload_due = live_payload_enabled && payload_interval_elapsed;
                if live_payload_due {
                    last_live_payload_at = Some(Instant::now());
                }
                publish_multilayer_bb_live_update(
                    &mut live,
                    stats,
                    Some(observables),
                    live_payload_due,
                    scalar_due,
                )
            }
            crate::relaxation::multilayer_bb::MultilayerBbEvent::Poll { stats } => {
                // Polls carry only the last accepted scalar state. The evaluator may
                // currently hold a rejected line-search candidate, so never source
                // a field payload from the mutable CPU states on this path.
                publish_multilayer_bb_live_update(&mut live, stats, None, false, false)
            }
        }
    };
    let outcome = crate::relaxation::multilayer_bb::execute_multilayer_bb(
        initial_observables,
        control,
        &ms_apm,
        &volumes_m3,
        active_mask.as_deref(),
        &mut evaluate,
        &mut observe,
    )?;
    drop(observe);
    drop(evaluate);

    let final_observables = outcome.final_observables;
    let final_stats = outcome.final_stats;
    let final_magnetization = flatten_layers(
        &states
            .iter()
            .map(|state| state.magnetization().to_vec())
            .collect::<Vec<_>>(),
    );
    if final_magnetization != final_observables.magnetization {
        return Err(RunError {
            message: "CPU multilayer PG-BB final state differs from the accepted optimizer state".into(),
        });
    }

    if last_artifact_scalar_step != Some(final_stats.step) {
        artifacts.record_scalar(&final_stats)?;
    }
    if !steps
        .iter()
        .any(|step| step.step == final_stats.step && same_time(step.time, final_stats.time))
    {
        steps.push(final_stats.clone());
    }

    let final_autosave_fields = accepted_step_autosave_fields(&mut artifacts, final_stats.step, true);
    record_multilayer_bb_due_fields(
        &final_observables,
        final_stats.step,
        final_stats.time,
        final_stats.dt,
        &mut field_schedules,
        &mut sampled_field_steps,
        &mut artifacts,
    )?;
    record_multilayer_bb_autosave_fields(
        &final_autosave_fields,
        &final_observables,
        final_stats.step,
        final_stats.time,
        final_stats.dt,
        &mut sampled_field_steps,
        &mut artifacts,
    )?;
    record_multilayer_bb_terminal_fields(
        &final_observables,
        final_stats.step,
        final_stats.time,
        final_stats.dt,
        &mut field_schedules,
        &mut sampled_field_steps,
        &mut artifacts,
    )?;

    if let Some((grid, _, layout, on_step)) = live.as_mut() {
        let _ = on_step(StepUpdate {
            stats: final_stats.clone(),
            coupled_checkpoint: None,
            grid: [grid[0], grid[1], grid[2]],
            fem_mesh_generation_id: None,
            magnetization: Some(flatten_vectors(&final_observables.magnetization)),
            preview_field: None,
            cached_preview_fields: None,
            hysteresis_field_m_t: None,
            hysteresis_point_index: None,
            hysteresis_settle_step_index: None,
            hysteresis_settle_step_kind: None,
            hysteresis_settle_step_method: None,
            scalar_row_due: false,
            terminal_field_snapshot: false,
            finished: false,
            magnetization_carrier: crate::types::fdm_multilayer_live_magnetization_carrier(
                *layout,
                &final_stats,
            ),
        });
    }

    let status = if outcome.cancelled {
        RunStatus::Cancelled
    } else {
        RunStatus::Completed
    };
    let completion = crate::relaxation::resolve_stage_completion(
        status,
        Some(control),
        crate::relaxation::RelaxationCompletionMetrics {
            max_torque_apm: Some(final_stats.max_torque_Apm),
            torque_confirmed: outcome.torque_confirmed,
            accepted_energy_plateau_range_j: outcome.final_energy_plateau_range_j,
            steps: outcome.accepted_steps,
            relaxation_time_s: None,
            numerical_stagnation: outcome.numerical_stagnation,
        },
    );
    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();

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

fn multilayer_bb_metric_arrays(
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    active_mask: Option<&[bool]>,
) -> Result<(Vec<f64>, Vec<f64>), RunError> {
    let cell_count = states
        .iter()
        .map(|state| state.magnetization().len())
        .sum::<usize>();
    if contexts.len() != states.len() || active_mask.is_some_and(|mask| mask.len() != cell_count) {
        return Err(RunError {
            message: "CPU multilayer PG-BB native layer and active-mask lengths disagree".into(),
        });
    }
    let mut ms_apm = Vec::with_capacity(cell_count);
    let mut volumes_m3 = Vec::with_capacity(cell_count);
    let mut offset = 0;
    for (context, state) in contexts.iter().zip(states) {
        let count = state.magnetization().len();
        let cell_volume = context.problem.cell_size.volume();
        if !cell_volume.is_finite() || cell_volume <= 0.0 {
            return Err(RunError {
                message: format!(
                    "CPU multilayer PG-BB has invalid native cell volume for magnet '{}'",
                    context.magnet_name
                ),
            });
        }
        for cell in 0..count {
            let active = active_mask.map(|mask| mask[offset + cell]).unwrap_or(true);
            let ms = if active {
                context.problem.ms_at(cell)
            } else {
                0.0
            };
            ms_apm.push(ms);
            volumes_m3.push(if active { cell_volume } else { 0.0 });
        }
        offset += count;
    }
    Ok((ms_apm, volumes_m3))
}

fn install_multilayer_magnetization_exact(
    states: &mut [ExchangeLlgState],
    magnetization: &[[f64; 3]],
) -> Result<(), RunError> {
    let expected_count = states
        .iter()
        .map(|state| state.magnetization().len())
        .sum::<usize>();
    if expected_count != magnetization.len() {
        return Err(RunError {
            message: format!(
                "CPU multilayer PG-BB trial has {} values for {expected_count} native cells",
                magnetization.len()
            ),
        });
    }
    let mut offset = 0;
    for state in states {
        let end = offset + state.magnetization().len();
        // The shared BB driver supplies normalized accepted/trial vectors and
        // checks exact restoration; re-normalizing here can change FP64 bits.
        state
            .magnetization_mut()
            .copy_from_slice(&magnetization[offset..end]);
        offset = end;
    }
    Ok(())
}

fn accepted_step_autosave_fields(
    artifacts: &mut ArtifactRecorder,
    step: u64,
    final_sample: bool,
) -> Vec<String> {
    #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
    {
        artifacts.due_accepted_step_fields(step, final_sample)
    }
    #[cfg(not(any(feature = "cuda", feature = "fem-gpu")))]
    {
        let _ = (artifacts, step, final_sample);
        Vec::new()
    }
}

fn record_multilayer_bb_due_fields(
    observables: &StateObservables,
    step: u64,
    time: f64,
    solver_dt: f64,
    field_schedules: &mut [crate::schedules::OutputSchedule],
    sampled_field_steps: &mut BTreeMap<String, u64>,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    let due_field_names = field_schedules
        .iter()
        .filter(|schedule| is_due(time, schedule.next_time))
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();
    record_due_fields(
        observables,
        step,
        time,
        solver_dt,
        field_schedules,
        artifacts,
    )?;
    for name in due_field_names {
        sampled_field_steps.insert(name, step);
    }
    Ok(())
}

fn field_was_sampled_at_step(
    name: &str,
    step: u64,
    sampled_field_steps: &BTreeMap<String, u64>,
) -> bool {
    sampled_field_steps.get(name) == Some(&step)
}

fn record_multilayer_bb_autosave_fields(
    names: &[String],
    observables: &StateObservables,
    step: u64,
    time: f64,
    solver_dt: f64,
    sampled_field_steps: &mut BTreeMap<String, u64>,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    for name in names {
        if field_was_sampled_at_step(name, step, sampled_field_steps) {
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
        sampled_field_steps.insert(name.clone(), step);
    }
    Ok(())
}

fn record_multilayer_bb_terminal_fields(
    observables: &StateObservables,
    step: u64,
    time: f64,
    solver_dt: f64,
    field_schedules: &mut [crate::schedules::OutputSchedule],
    sampled_field_steps: &mut BTreeMap<String, u64>,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    for schedule in field_schedules {
        if field_was_sampled_at_step(&schedule.name, step, sampled_field_steps) {
            continue;
        }
        let values = select_state_observable_field(observables, &schedule.name, false)?;
        artifacts.record_field_snapshot(FieldSnapshot {
            name: schedule.name.clone(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: step.saturating_add(1),
            values: FieldSnapshot::flatten_vec3(values),
        })?;
        sampled_field_steps.insert(schedule.name.clone(), step);
        schedule.last_sampled_time = Some(time);
    }
    Ok(())
}

fn publish_multilayer_bb_live_update(
    live: &mut Option<(
        &[u32; 3],
        crate::LiveFieldCadence,
        Option<&serde_json::Value>,
        &mut dyn FnMut(StepUpdate) -> StepAction,
    )>,
    stats: &StepStats,
    observables: Option<&StateObservables>,
    include_magnetization: bool,
    scalar_row_due: bool,
) -> Result<StepAction, RunError> {
    let Some((grid, _, layout, on_step)) = live.as_mut() else {
        return Ok(StepAction::Continue);
    };
    let magnetization = include_magnetization
        .then(|| observables.map(|value| flatten_vectors(&value.magnetization)))
        .flatten();
    let magnetization_carrier = magnetization.as_ref().and_then(|_| {
        crate::types::fdm_multilayer_live_magnetization_carrier(*layout, stats)
    });
    Ok(on_step(StepUpdate {
        stats: stats.clone(),
        coupled_checkpoint: None,
        grid: [grid[0], grid[1], grid[2]],
        fem_mesh_generation_id: None,
        magnetization,
        preview_field: None,
        cached_preview_fields: None,
        hysteresis_field_m_t: None,
        hysteresis_point_index: None,
        hysteresis_settle_step_index: None,
        hysteresis_settle_step_kind: None,
        hysteresis_settle_step_method: None,
        scalar_row_due,
        terminal_field_snapshot: false,
        finished: false,
        magnetization_carrier,
    }))
}

#[cfg(test)]
fn build_multilayer_live_preview_fields(
    plan: &FdmMultilayerPlanIR,
    observables: &StateObservables,
    source_step: u64,
) -> Vec<LivePreviewField> {
    let carrier_grid = multilayer_carrier_grid(plan);
    let active_mask = multilayer_active_mask(plan);
    let mut fields = Vec::with_capacity(if plan.enable_demag { 2 } else { 1 });
    let mut push_field = |quantity: &'static str, values: &[[f64; 3]]| {
        if values.is_empty() {
            return;
        }
        fields.push(LivePreviewField {
            config_revision: 0,
            source_step,
            source_time_seconds: None,
            source_revision: source_step,
            materialized_at_unix_ms: 0,
            materialization_wall_time_ns: 0,
            quantity: quantity.to_string(),
            unit: quantity_unit(quantity).to_string(),
            spatial_kind: "fdm_multilayer".to_string(),
            quantity_domain: quantity_spatial_domain(quantity).to_string(),
            preview_grid: carrier_grid,
            original_grid: carrier_grid,
            vector_field_values: flatten_vectors(values),
            x_chosen_size: 0,
            y_chosen_size: 0,
            applied_x_chosen_size: 0,
            applied_y_chosen_size: 0,
            applied_layer_stride: 1,
            auto_downscaled: false,
            auto_downscale_message: None,
            active_mask: active_mask.clone(),
        });
    };
    push_field("m", &observables.magnetization);
    if plan.enable_demag {
        push_field("H_demag", &observables.demag_field);
    }
    drop(push_field);
    if let Some(frozen) = plan.frozen_spins.as_ref() {
        fields.push(LivePreviewField {
            config_revision: 0,
            source_step,
            source_time_seconds: None,
            source_revision: source_step,
            materialized_at_unix_ms: 0,
            materialization_wall_time_ns: 0,
            quantity: "frozen_spins".to_string(),
            unit: quantity_unit("frozen_spins").to_string(),
            spatial_kind: "fdm_multilayer".to_string(),
            quantity_domain: quantity_spatial_domain("frozen_spins").to_string(),
            preview_grid: carrier_grid,
            original_grid: carrier_grid,
            vector_field_values: frozen
                .frozen_mask
                .iter()
                .map(|value| if *value { 1.0 } else { 0.0 })
                .collect(),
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
    fields
}

/// Materialize the current CPU multilayer state for the idle field store.
///
/// The common FFT grid is an implementation layout, not a physical carrier;
/// the payload therefore remains concatenated in native-layer order and is
/// marked `fdm_multilayer` so the API can resolve layer/object scopes against
/// the artifact layout. This path is intentionally CPU-reference only until
/// the native CUDA multilayer snapshot contract is available.
pub(crate) fn snapshot_preview(
    plan: &FdmMultilayerPlanIR,
    request: &crate::types::LivePreviewRequest,
) -> Result<LivePreviewField, RunError> {
    let quantity = request.quantity.as_str();
    let mut fields = snapshot_fields(plan, &[quantity], request)?;
    fields.pop().ok_or_else(|| RunError {
        message: format!(
            "multilayer preview quantity '{}' is unavailable",
            request.quantity
        ),
    })
}

pub(crate) fn snapshot_vector_fields(
    plan: &FdmMultilayerPlanIR,
    quantities: &[&str],
    request: &crate::types::LivePreviewRequest,
) -> Result<Vec<LivePreviewField>, RunError> {
    snapshot_fields(plan, quantities, request)
}

/// Evaluate observables for an already accepted multilayer magnetization.
/// This constructs the same native-layer evaluator as preview generation but
/// never advances an integration step. The caller has already installed and
/// validated the exact accepted M in the plan.
pub(crate) fn observe_accepted_state(
    plan: &FdmMultilayerPlanIR,
    time_seconds: f64,
) -> Result<StateObservables, RunError> {
    if is_multilayer_projected_gradient_bb(plan) {
        validate_multilayer_bb_scope(plan)?;
    } else {
        crate::fdm::reject_adaptive_multilayer_plan(plan)?;
    }
    if plan.precision != ExecutionPrecision::Double {
        return Err(RunError {
            message: "accepted CPU multilayer observations require double precision".into(),
        });
    }
    if !time_seconds.is_finite() {
        return Err(RunError {
            message: "accepted multilayer observation time must be finite".into(),
        });
    }
    if plan.frozen_spins.is_some() {
        return Err(RunError {
            message: "accepted multilayer observation cannot reconstruct the Frozen Spins activation reference".into(),
        });
    }
    crate::fdm::validate_multilayer_grid_budget(
        plan,
        fullmag_fdm_demag::KernelAdmissionModel::CpuFp64Catalog,
    )?;

    let integrator = match plan.integrator {
        IntegratorChoice::Heun => fullmag_engine::TimeIntegrator::Heun,
        IntegratorChoice::Rk4 => fullmag_engine::TimeIntegrator::RK4,
        IntegratorChoice::Rk23 => fullmag_engine::TimeIntegrator::RK23,
        IntegratorChoice::Rk45 => fullmag_engine::TimeIntegrator::RK45,
        IntegratorChoice::Abm3 => fullmag_engine::TimeIntegrator::ABM3,
    };
    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
    let (contexts, mut states) = build_contexts_and_states(plan, integrator, pure_damping_relax, None)?;
    for state in &mut states {
        state.time_seconds = time_seconds;
    }
    let demag_runtime = if plan.enable_demag {
        Some(build_multilayer_demag_runtime(plan)?)
    } else {
        None
    };
    let mut mtj_driver = super::multilayer_mtj_driver::MultilayerMtjDriver::from_plan(plan)?;
    if let Some(ref mut driver) = mtj_driver {
        let layer_m_refs = states
            .iter()
            .map(ExchangeLlgState::magnetization)
            .collect::<Vec<_>>();
        let views = build_mtj_layer_views(&contexts, &layer_m_refs);
        driver.initialize_consistent_state(&views, time_seconds)?;
    }
    let mut tier2_driver = super::multilayer_tier2_driver::MultilayerTier2Driver::from_plan(plan)?;
    if let Some(ref mut driver) = tier2_driver {
        let layer_ms = states
            .iter()
            .map(|s| s.magnetization().to_vec())
            .collect::<Vec<_>>();
        driver.initialize_consistent_state(&layer_ms, time_seconds)?;
    }
    observe_multilayer_with_mtj(
        &contexts,
        &states,
        demag_runtime.as_ref(),
        mtj_driver.as_ref(),
        tier2_driver.as_ref(),
    )
}

fn snapshot_fields(
    plan: &FdmMultilayerPlanIR,
    quantities: &[&str],
    request: &crate::types::LivePreviewRequest,
) -> Result<Vec<LivePreviewField>, RunError> {
    if is_multilayer_projected_gradient_bb(plan) {
        validate_multilayer_bb_scope(plan)?;
    } else {
        crate::fdm::reject_adaptive_multilayer_plan(plan)?;
    }
    if plan.precision != ExecutionPrecision::Double {
        return Err(RunError {
            message: "CPU multilayer field snapshots require double precision".to_string(),
        });
    }
    let integrator = match plan.integrator {
        IntegratorChoice::Heun => fullmag_engine::TimeIntegrator::Heun,
        IntegratorChoice::Rk4 => fullmag_engine::TimeIntegrator::RK4,
        IntegratorChoice::Rk23 => fullmag_engine::TimeIntegrator::RK23,
        IntegratorChoice::Rk45 => fullmag_engine::TimeIntegrator::RK45,
        IntegratorChoice::Abm3 => fullmag_engine::TimeIntegrator::ABM3,
    };
    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
    let (contexts, states) = build_contexts_and_states(plan, integrator, pure_damping_relax, None)?;
    let demag_runtime = if plan.enable_demag {
        Some(build_multilayer_demag_runtime(plan)?)
    } else {
        None
    };
    let mut mtj_driver = super::multilayer_mtj_driver::MultilayerMtjDriver::from_plan(plan)?;
    if let Some(ref mut driver) = mtj_driver {
        let layer_m_refs = states
            .iter()
            .map(ExchangeLlgState::magnetization)
            .collect::<Vec<_>>();
        let views = build_mtj_layer_views(&contexts, &layer_m_refs);
        driver.initialize_consistent_state(&views, current_time(&states))?;
    }
    let mut tier2_driver = super::multilayer_tier2_driver::MultilayerTier2Driver::from_plan(plan)?;
    if let Some(ref mut driver) = tier2_driver {
        let layer_ms = states
            .iter()
            .map(|s| s.magnetization().to_vec())
            .collect::<Vec<_>>();
        driver.initialize_consistent_state(&layer_ms, current_time(&states))?;
    }
    let observables = observe_multilayer_with_mtj(
        &contexts,
        &states,
        demag_runtime.as_ref(),
        mtj_driver.as_ref(),
        tier2_driver.as_ref(),
    )?;
    snapshot_fields_from_observables(plan, &contexts, &states, &observables, None, mtj_driver.as_ref(), quantities, request)
}

type CoupledMechanicalState = (FdmCpuElastodynamicsEngine, StaggeredMechanicalState, MultilayerMagneticMapping);

fn live_fields_from_observables(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    observables: &StateObservables,
    mechanical: Option<&mut CoupledMechanicalState>,
    mtj_driver: Option<&super::multilayer_mtj_driver::MultilayerMtjDriver>,
    stats: &StepStats,
) -> Result<Vec<LivePreviewField>, RunError> {
    let quantities = crate::quantities::field_materialization_quantity_ids();
    let active = crate::live_demand::retain_demanded_live_quantities(
        active_fdm_multilayer_preview_quantities(plan, &quantities),
    );
    let request = crate::types::LivePreviewRequest {
        all_layers: true, every_n: 1, auto_scale_enabled: false, max_points: u32::MAX,
        ..crate::types::LivePreviewRequest::default()
    };
    let mut fields = snapshot_fields_from_observables(plan, contexts, states, observables, mechanical, mtj_driver, &active, &request)?;
    for field in &mut fields {
        field.source_step = stats.step;
        field.source_time_seconds = Some(stats.time);
        field.source_revision = stats.step;
    }
    Ok(fields)
}

fn live_field_from_observables(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    observables: &StateObservables,
    mechanical: Option<&mut CoupledMechanicalState>,
    mtj_driver: Option<&super::multilayer_mtj_driver::MultilayerMtjDriver>,
    stats: &StepStats,
    quantity: &str,
) -> Result<LivePreviewField, RunError> {
    let request = crate::types::LivePreviewRequest {
        all_layers: true,
        every_n: 1,
        auto_scale_enabled: false,
        max_points: u32::MAX,
        ..crate::types::LivePreviewRequest::default()
    };
    let fields = snapshot_fields_from_observables(
        plan,
        contexts,
        states,
        observables,
        mechanical,
        mtj_driver,
        &[quantity],
        &request,
    )?;
    if fields.len() != 1 {
        return Err(RunError {
            message: format!(
                "CPU multilayer terminal observation did not produce active quantity '{quantity}'"
            ),
        });
    }
    let mut field = fields.into_iter().next().expect("one captured field");
    field.source_step = stats.step;
    field.source_time_seconds = Some(stats.time);
    field.source_revision = stats.step;
    Ok(field)
}

fn snapshot_fields_from_observables(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    observables: &StateObservables,
    mechanical: Option<&mut CoupledMechanicalState>,
    mtj_driver: Option<&super::multilayer_mtj_driver::MultilayerMtjDriver>,
    quantities: &[&str],
    request: &crate::types::LivePreviewRequest,
) -> Result<Vec<LivePreviewField>, RunError> {
    let native_point_count = observables.magnetization.len();
    let active_mask = multilayer_active_mask(plan);
    let active_quantities = active_fdm_multilayer_preview_quantities(plan, quantities);
    let mut regular = active_quantities.clone();
    let mut energies = std::collections::HashMap::new();
    if plan.elastodynamics.as_ref().is_some_and(|p| p.mode != fullmag_ir::FdmMechanicalModeIR::PrescribedStrain)
        && regular.iter().any(|q| matches!(*q, "eden_mel" | "eden_total")) {
        let (engine, state, mapping) = mechanical.ok_or_else(|| RunError {
            message: "bidirectional multilayer energy density requires the accepted mechanical state".into(),
        })?;
        let ms: Vec<_> = states.iter().map(ExchangeLlgState::magnetization).collect();
        let mut native: Vec<_> = ms.iter().map(|m| vec![0.0; m.len()]).collect();
        let mut snapshot_state = state.clone();
        engine.reconstruct_multilayer_observables_with_densities(&mut snapshot_state, mapping, &ms,
            current_time(states), Some(&mut native)).map_err(|e| RunError {
                message: format!("multilayer accepted MEL density: {e}"),
            })?;
        if regular.contains(&"eden_mel") {
            energies.insert("eden_mel", native.iter().flatten().copied().collect());
        }
        if regular.contains(&"eden_total") {
            energies.insert("eden_total", coupled_multilayer_total_density(
                contexts, states, observables, mtj_driver, native,
            )?);
        }
        regular.retain(|q| !matches!(*q, "eden_mel" | "eden_total"));
    }
    let mut scalar_fields = build_multilayer_scalar_fields(plan, contexts, states, observables, &regular)?;
    scalar_fields.extend(energies);
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for requested in quantities {
        let quantity = normalized_quantity_name(requested)?;
        if !active_quantities.iter().any(|active| *active == quantity) {
            continue;
        }
        if !seen.insert(quantity) {
            continue;
        }
        let mut field = LivePreviewField {
            config_revision: request.revision,
            source_step: 0,
            source_time_seconds: None,
            // The host aligns an idle snapshot to the latest completed solver
            // step. A request/config revision is not a scientific generation
            // and must not outrank the terminal field solely because it is
            // numerically larger than the final step.
            source_revision: 0,
            materialized_at_unix_ms: 0,
            materialization_wall_time_ns: 0,
            quantity: quantity.to_string(),
            unit: quantity_unit(quantity).to_string(),
            spatial_kind: "fdm_multilayer".to_string(),
            quantity_domain: quantity_spatial_domain(quantity).to_string(),
            preview_grid: multilayer_carrier_grid(plan),
            original_grid: multilayer_carrier_grid(plan),
            vector_field_values: Vec::new(),
            x_chosen_size: request.x_chosen_size,
            y_chosen_size: request.y_chosen_size,
            applied_x_chosen_size: 0,
            applied_y_chosen_size: 0,
            applied_layer_stride: 1,
            auto_downscaled: false,
            auto_downscale_message: None,
            active_mask: active_mask.clone(),
        };
        let spec = quantity_spec(quantity).ok_or_else(|| RunError {
            message: format!("multilayer quantity '{}' has no catalog entry", quantity),
        })?;
        match spec.shape {
            fullmag_quantities::QuantityShape::SpatialScalar => {
                field.vector_field_values =
                    scalar_fields
                        .remove(quantity)
                        .ok_or_else(|| RunError {
                            message: format!(
                            "multilayer scalar quantity '{}' is unavailable for the current plan",
                            quantity
                        ),
                        })?;
            }
            fullmag_quantities::QuantityShape::VectorField => {
                field.vector_field_values =
                    flatten_vectors(select_observables(&observables, quantity)?);
            }
            _ => {
                return Err(RunError {
                    message: format!("multilayer quantity '{}' is not a spatial field", quantity),
                });
            }
        }
        let expected_value_count = native_point_count
            .checked_mul(spec.n_comp as usize)
            .ok_or_else(|| RunError {
                message: format!(
                    "multilayer quantity '{}' payload length overflow for {} native points and {} components",
                    quantity, native_point_count, spec.n_comp
                ),
            })?;
        if field.vector_field_values.len() != expected_value_count {
            return Err(RunError {
                message: format!(
                    "multilayer quantity '{}' has {} values, expected {} for {} native points and {} components",
                    quantity,
                    field.vector_field_values.len(),
                    expected_value_count,
                    native_point_count,
                    spec.n_comp
                ),
            });
        }
        result.push(field);
    }
    Ok(result)
}

fn multilayer_active_mask(plan: &FdmMultilayerPlanIR) -> Option<Vec<bool>> {
    let mut mask = Vec::new();
    let mut any = false;
    for layer in &plan.layers {
        if let Some(layer_mask) = layer.native_active_mask.as_deref() {
            mask.extend_from_slice(layer_mask);
            any = true;
        } else {
            let cell_count = layer
                .native_grid
                .iter()
                .map(|value| *value as usize)
                .product::<usize>();
            mask.extend(std::iter::repeat(true).take(cell_count));
        }
    }
    any.then_some(mask)
}

fn multilayer_carrier_grid(plan: &FdmMultilayerPlanIR) -> [u32; 3] {
    let native_cell_count = plan
        .layers
        .iter()
        .map(|layer| {
            layer
                .native_grid
                .iter()
                .map(|value| *value as u64)
                .product::<u64>()
        })
        .sum::<u64>();
    [native_cell_count.min(u32::MAX as u64) as u32, 1, 1]
}

/// Add the accepted magnetic energy to the per-native-cell MEL density.
/// Cross-layer demag uses the field returned by the global convolution.
fn coupled_multilayer_total_density(
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    observed: &StateObservables,
    mtj_driver: Option<&super::multilayer_mtj_driver::MultilayerMtjDriver>,
    mut densities: Vec<Vec<f64>>,
) -> Result<Vec<f64>, RunError> {
    let samples = states.iter().map(|s| s.magnetization().len()).sum::<usize>();
    if contexts.len() != states.len() || densities.len() != states.len()
        || observed.exchange_field.len() != samples || observed.demag_field.len() != samples {
        return Err(RunError { message: "coupled energy fields do not match the native magnetic layers".into() });
    }
    let mut offset = 0;
    for ((context, state), density) in contexts.iter().zip(states).zip(&mut densities) {
        let end = offset + state.magnetization().len();
        if density.len() != end - offset {
            return Err(RunError { message: "MEL density does not match the native magnetic layer".into() });
        }
        let fields = (&observed.exchange_field[offset..end], &observed.demag_field[offset..end]);
        let base = context.problem.total_energy_density_with_observed_fields(state, Some(fields))
            .map_err(|e| RunError { message: format!("multilayer magnetic energy density: {e}") })?;
        for (total, magnetic) in density.iter_mut().zip(base) { *total += magnetic; }
        offset = end;
    }
    if let Some(terms) = contexts.first().map(|c| &c.mtj_terms).filter(|t| !t.is_empty()) {
        let magnetizations: Vec<_> = states.iter().map(ExchangeLlgState::magnetization).collect();
        let views = build_mtj_layer_views(contexts, &magnetizations);
        let coupling = mtj_driver.and_then(|d| d.latest_observation_coupling(&views));
        let vcma = coupling.as_ref().map(|c| c.vcma_modulations.iter()
            .map(super::multilayer_mtj_driver::OwnedVcmaBindingModulation::as_view).collect::<Vec<_>>());
        fullmag_engine::multilayer_mtj::visit_multilayer_mtj_face_energies(
            &views, &terms.interlayer_couplings, &terms.exchange_bias_interfaces,
            &terms.interfacial_anisotropies, vcma.as_deref(),
            |layer, cell, joules| densities[layer][cell] += joules / views[layer].cell_volume_m3,
        );
    }
    Ok(densities.into_iter().flatten().collect())
}

/// Distribute each IEC face energy equally to its two native cells.
/// The interface visitor already applies the half-pair factor in joules.
pub(crate) fn interlayer_energy_density(
    views: &[fullmag_engine::multilayer_mtj::MtjLayerView<'_>],
    couplings: &[fullmag_ir::ResolvedFdmInterlayerCouplingIR],
) -> Vec<Vec<f64>> {
    let mut density: Vec<_> = views.iter()
        .map(|view| vec![0.0; view.magnetization.len()]).collect();
    if !couplings.is_empty() {
        fullmag_engine::multilayer_mtj::visit_multilayer_mtj_face_energies(
            views, couplings, &[], &[], None,
            |layer, cell, joules| density[layer][cell] += joules / views[layer].cell_volume_m3,
        );
    }
    density
}

#[cfg(test)]
#[path = "multilayer_iec_density_tests.rs"]
mod multilayer_iec_density_tests;

fn build_multilayer_scalar_fields(
    plan: &FdmMultilayerPlanIR,
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    observables: &StateObservables,
    quantities: &[&'static str],
) -> Result<std::collections::HashMap<&'static str, Vec<f64>>, RunError> {
    let mut fields = std::collections::HashMap::new();
    for quantity in quantities {
        if quantity_spec(quantity)
            .is_some_and(|spec| spec.shape == fullmag_quantities::QuantityShape::SpatialScalar)
        {
            fields.entry(*quantity).or_insert_with(Vec::new);
        }
    }
    if fields.is_empty() {
        return Ok(fields);
    }
    if fields.contains_key("frozen_spins") {
        if let Some(frozen) = plan.frozen_spins.as_ref() {
            fields
                .get_mut("frozen_spins")
                .expect("selected frozen-spin field")
                .extend(
                    frozen
                        .frozen_mask
                        .iter()
                        .map(|value| if *value { 1.0 } else { 0.0 }),
                );
        }
    }
    let need_total = fields.contains_key("eden_total");
    let need_local_observables = need_total
        || fields.contains_key("eden_ex")
        || fields.contains_key("eden_ext");
    let need_demag = need_total || fields.contains_key("eden_demag");
    let mut offset = 0usize;
    for (context, state) in contexts.iter().zip(states) {
        let local = if need_local_observables {
            Some(context.problem.observe(state).map_err(|error| RunError {
                message: format!("multilayer scalar snapshot observables failed: {error}"),
            })?)
        } else {
            None
        };
        let count = state.magnetization().len();
        let m = state.magnetization();
        let demag = if need_demag {
            Some(
                observables
                    .demag_field
                    .get(offset..offset + count)
                    .ok_or_else(|| RunError {
                        message: "multilayer demag snapshot length does not match layer state"
                            .to_string(),
                    })?,
            )
        } else {
            None
        };
        let mut total = if need_total {
            let local = local.as_ref().expect("total energy needs local fields");
            Some(context.problem.exchange_energy_density_from_field(
                m,
                &local.exchange_field,
            ))
        } else {
            None
        };
        if fields.contains_key("eden_ex") {
            let values = if let Some(total_values) = total.as_ref() {
                total_values.clone()
            } else {
                let local = local.as_ref().expect("exchange density needs local fields");
                context
                    .problem
                    .exchange_energy_density_from_field(m, &local.exchange_field)
            };
            if let Some(field) = fields.get_mut("eden_ex") {
                field.extend_from_slice(&values);
            }
        }
        if fields.contains_key("eden_mel") || (need_total && context.problem.terms.magnetoelastic.is_some()) {
            let values = context.problem.magnetoelastic_energy_density_from_vectors(m);
            if let Some(field) = fields.get_mut("eden_mel") { field.extend_from_slice(&values); }
            if let Some(total) = total.as_mut() {
                for (sum, value) in total.iter_mut().zip(values) { *sum += value; }
            }
        }
        if fields.contains_key("eden_demag") || need_total {
            let values = context
                .problem
                .demag_energy_density_from_fields(m, demag.expect("demag density requested"));
            if let Some(field) = fields.get_mut("eden_demag") {
                field.extend_from_slice(&values);
            }
            if let Some(total_values) = total.as_mut() {
                for (sum, value) in total_values.iter_mut().zip(values) {
                    *sum += value;
                }
            }
        }
        if fields.contains_key("eden_ext") || need_total {
            let local = local.as_ref().expect("external density needs local fields");
            let values = context
                .problem
                .external_energy_density_from_fields(m, &local.external_field);
            if let Some(field) = fields.get_mut("eden_ext") {
                field.extend_from_slice(&values);
            }
            if let Some(total_values) = total.as_mut() {
                for (sum, value) in total_values.iter_mut().zip(values) {
                    *sum += value;
                }
            }
        }
        if fields.contains_key("eden_ani") || need_total {
            let values = context.problem.anisotropy_energy_density_from_vectors(m);
            if let Some(field) = fields.get_mut("eden_ani") {
                field.extend_from_slice(&values);
            }
            if let Some(total_values) = total.as_mut() {
                for (sum, value) in total_values.iter_mut().zip(values) {
                    *sum += value;
                }
            }
        }
        if fields.contains_key("eden_dmi") || need_total {
            let values = context.problem.dmi_energy_density_from_vectors(m);
            if let Some(field) = fields.get_mut("eden_dmi") {
                field.extend_from_slice(&values);
            }
            if let Some(total_values) = total.as_mut() {
                for (sum, value) in total_values.iter_mut().zip(values) {
                    *sum += value;
                }
            }
        }
        if let Some(total) = total {
            fields
                .get_mut("eden_total")
                .expect("total energy field was selected")
                .extend(total);
        }
        if fields.contains_key("eden_rotated_dmi") {
            fields
                .get_mut("eden_rotated_dmi")
                .expect("selected rotated-DMI field")
                .extend(context.problem.rotated_interfacial_dmi_energy_density_from_vectors(m));
        }
        if fields.contains_key("mat_ms") {
            fields
                .get_mut("mat_ms")
                .expect("selected Ms field")
                .extend((0..count).map(|index| context.problem.ms_at(index)));
        }
        if fields.contains_key("mat_aex") {
            fields
                .get_mut("mat_aex")
                .expect("selected Aex field")
                .extend((0..count).map(|index| context.problem.a_at(index)));
        }
        if fields.contains_key("mat_alpha") {
            fields
                .get_mut("mat_alpha")
                .expect("selected alpha field")
                .extend((0..count).map(|index| context.problem.alpha_at(index)));
        }
        offset += count;
    }
    if (need_total || fields.contains_key("eden_ex")) && !plan.interlayer_couplings.is_empty() {
        let magnetizations: Vec<_> = states.iter().map(ExchangeLlgState::magnetization).collect();
        let views = build_mtj_layer_views(contexts, &magnetizations);
        let density = interlayer_energy_density(&views, &plan.interlayer_couplings);
        for name in ["eden_ex", "eden_total"] {
            if let Some(values) = fields.get_mut(name) {
                for (value, interface) in values.iter_mut().zip(density.iter().flatten()) {
                    *value += interface;
                }
            }
        }
    }
    Ok(fields)
}

fn splitmix64_u64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

fn resolve_multilayer_thermal_seed(
    temperature: Option<f64>,
    seed_config: Option<&fullmag_ir::ThermalSeedConfig>,
) -> Result<Option<u64>, RunError> {
    let Some(temp) = temperature else {
        return Ok(None);
    };
    if !temp.is_finite() || temp < 0.0 {
        return Err(RunError {
            message: format!("invalid multilayer thermal temperature {temp}"),
        });
    }
    if temp <= 0.0 {
        return Ok(None);
    }
    if let Some(seed) = seed_config.and_then(fullmag_ir::ThermalSeedConfig::resolved_seed) {
        if seed == 0 {
            return Err(RunError { message: "multilayer thermal seed must be positive".into() });
        }
        return Ok(Some(seed));
    }
    let seed = match seed_config.map(|cfg| (cfg.policy, cfg.seed)) {
        Some((fullmag_ir::SeedPolicy::Fixed, Some(seed))) if seed > 0 => seed,
        Some((fullmag_ir::SeedPolicy::Fixed, _)) => {
            return Err(RunError {
                message: "multilayer thermal Fixed seed policy requires positive seed > 0"
                    .to_string(),
            });
        }
        Some((fullmag_ir::SeedPolicy::SystemEntropy, _)) | None => {
            let raw = uuid::Uuid::new_v4().as_u128();
            let mixed = splitmix64_u64((raw as u64) ^ ((raw >> 64) as u64));
            if mixed == 0 {
                0x9E3779B97F4A7C15
            } else {
                mixed
            }
        }
    };
    Ok(Some(seed))
}

fn multilayer_layer_thermal_seed(base_seed: u64, layer_index: usize) -> u64 {
    let z = splitmix64_u64(
        base_seed ^ ((layer_index as u64).wrapping_add(1).wrapping_mul(0x9E3779B97F4A7C15)),
    );
    if z == 0 {
        0x9E3779B97F4A7C15
    } else {
        z
    }
}

struct MultilayerThermalStepGuard<'a> {
    contexts: &'a [LayerContext],
}

impl<'a> MultilayerThermalStepGuard<'a> {
    fn enter(
        contexts: &'a [LayerContext], dt: f64, accepted: u64, plan: &FdmMultilayerPlanIR,
    ) -> Result<Self, RunError> {
        let offset = plan.thermal_seed_config.as_ref().map_or(0, |seed| seed.interval_offset());
        let step_index = offset.checked_add(accepted).filter(|n| *n < u64::MAX)
            .ok_or_else(|| RunError { message: "thermal_interval_exhausted".into() })?;
        for ctx in contexts {
            if ctx.problem.temperature > 0.0 {
                ctx.problem.restore_thermal_step(step_index);
                ctx.problem.set_thermal_dt(dt);
            }
        }
        Ok(Self { contexts })
    }
}

impl Drop for MultilayerThermalStepGuard<'_> {
    fn drop(&mut self) {
        for ctx in self.contexts {
            if ctx.problem.temperature > 0.0 {
                ctx.problem.clear_thermal_dt();
            }
        }
    }
}

fn build_contexts_and_states(
    plan: &FdmMultilayerPlanIR,
    integrator: fullmag_engine::TimeIntegrator,
    pure_damping_relax: bool,
    resolved_thermal_seed: Option<u64>,
) -> Result<(Vec<LayerContext>, Vec<ExchangeLlgState>), RunError> {
    let mut contexts = Vec::with_capacity(plan.layers.len());
    let mut states = Vec::with_capacity(plan.layers.len());

    let mtj_terms = std::sync::Arc::new(MultilayerMtjContextTerms {
        interlayer_couplings: plan.interlayer_couplings.clone(),
        exchange_bias_interfaces: plan.exchange_bias_interfaces.clone(),
        interfacial_anisotropies: plan.interfacial_anisotropies.clone(),
    });
    let fixed_forms = fullmag_engine::fdm::cpu::elastodynamics::prescribed::multilayer_forms(plan)
        .map_err(|e| RunError { message: format!("FDM multilayer prescribed magnetoelasticity: {e}") })?;
    let mut fixed_forms = fixed_forms.map(Vec::into_iter);
    for (layer_index, layer) in plan.layers.iter().enumerate() {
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
        let dynamics = LlgConfig::new(plan.gyromagnetic_ratio, integrator)
            .map_err(|error| RunError {
                message: format!("LLG for magnet '{}': {}", layer.magnet_name, error),
            })?
            .with_precession_enabled(!pure_damping_relax);
        let mut problem = ExchangeLlgProblem::with_terms_and_mask(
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
                .then(|| UniaxialAnisotropyConfig {
                    ku1: layer.material.uniaxial_anisotropy_ku1.unwrap_or(0.0),
                    ku2: layer.material.uniaxial_anisotropy_ku2.unwrap_or(0.0),
                    axis: layer.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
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
        problem = problem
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
        // Wire periodic boundary policy
        if let Some(ref pbc) = plan.periodicity {
            let map_axis = |a: &fullmag_ir::AxisBoundary| match a {
                fullmag_ir::AxisBoundary::Periodic => AxisBoundary::Periodic,
                fullmag_ir::AxisBoundary::Open => AxisBoundary::Open,
            };
            problem.boundary_policy = FdmBoundaryPolicy {
                x: map_axis(&pbc.axes[0]),
                y: map_axis(&pbc.axes[1]),
                z: map_axis(&pbc.axes[2]),
            };
            if let Some(ic) = pbc.image_counts {
                problem.demag_image_counts = ic;
            }
        }
        problem.set_demag_boundary(crate::fdm::resolve_fdm_demag_boundary_for_periodicity(
            plan.periodicity.as_ref(),
            plan.enable_demag,
        )?);
        if let (Some(temp), Some(base_seed)) =
            (plan.temperature.filter(|t| *t > 0.0), resolved_thermal_seed)
        {
            problem.temperature = temp;
            problem.thermal_seed = multilayer_layer_thermal_seed(base_seed, layer_index);
            problem.clear_thermal_dt();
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
            mtj_terms: std::sync::Arc::clone(&mtj_terms),
        });
    }

    Ok((contexts, states))
}

fn build_multilayer_demag_runtime(
    plan: &FdmMultilayerPlanIR,
) -> Result<MultilayerDemagRuntime, RunError> {
    if plan.layers.is_empty() {
        return Err(RunError {
            message: "FDM multilayer runtime requires at least one layer".to_string(),
        });
    }
    if let Some(layer) = plan
        .layers
        .iter()
        .find(|layer| layer.transfer_kind == "unsupported")
    {
        return Err(RunError {
            message: format!(
                "FDM multilayer runtime refuses unsupported transfer_kind='unsupported' for layer_id='{}' magnet_name='{}' before kernel allocation",
                layer.layer_id, layer.magnet_name
            ),
        });
    }
    let mode = match plan.planner_summary.resolved_mode.as_str() {
        "two_d_stack" => ConvolutionMode::TwoDStack,
        "three_d" => ConvolutionMode::ThreeD,
        other => {
            return Err(RunError {
                message: format!("unsupported resolved multilayer mode '{other}'"),
            });
        }
    };
    let conv_grid = [
        plan.common_cells[0] as usize,
        plan.common_cells[1] as usize,
        plan.common_cells[2] as usize,
    ];
    if conv_grid.contains(&0) || (mode == ConvolutionMode::TwoDStack && conv_grid[2] != 1) {
        return Err(RunError {
            message: "resolved multilayer scratch grid is empty or incompatible with mode"
                .to_string(),
        });
    }
    let conv_cell_size = plan
        .layers
        .first()
        .map(|layer| layer.convolution_cell_size)
        .unwrap_or([1.0, 1.0, 1.0]);
    if plan.periodicity.as_ref().is_some_and(|periodicity| {
        periodicity
            .axes
            .iter()
            .any(|axis| matches!(axis, fullmag_ir::AxisBoundary::Periodic))
            && plan
                .layers
                .iter()
                .any(|layer| layer.transfer_kind != "identity")
    }) {
        return Err(RunError {
            message: "CPU multilayer push/pull transfer is fail-closed for periodic boundaries"
                .to_string(),
        });
    }

    let descriptors = plan
        .layers
        .iter()
        .map(|layer| {
            let native = GridGeometry::new(
                layer.native_origin,
                layer.native_grid.map(|value| value as usize),
                layer.native_cell_size,
            )
            .map_err(|error| RunError {
                message: format!("native descriptor '{}': {error}", layer.layer_id),
            })?;
            let scratch = GridGeometry::new(
                layer.convolution_origin,
                layer.convolution_grid.map(|value| value as usize),
                layer.convolution_cell_size,
            )
            .map_err(|error| RunError {
                message: format!("scratch descriptor '{}': {error}", layer.layer_id),
            })?;
            let active_mask = layer
                .native_active_mask
                .as_deref()
                .map(ActiveMaskIdentity::from_mask)
                .unwrap_or_else(ActiveMaskIdentity::all_active);
            let transfer_kind = match layer.transfer_kind.as_str() {
                "identity" => TransferKind::Identity,
                "push_pull" => TransferKind::PushPull,
                other => {
                    return Err(RunError {
                        message: format!(
                            "layer '{}' has unsupported transfer_kind '{other}'",
                            layer.layer_id
                        ),
                    });
                }
            };
            FdmLayerDescriptor::new(
                layer.layer_id.clone(),
                layer.object_id.clone(),
                native,
                scratch,
                mode,
                active_mask,
                transfer_kind,
            )
            .map_err(|error| RunError {
                message: format!("layer descriptor '{}': {error}", layer.layer_id),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    if descriptors.iter().any(|descriptor| {
        descriptor.scratch.shape != conv_grid || descriptor.scratch.spacing != conv_cell_size
    }) {
        return Err(RunError {
            message: "CPU multilayer runtime currently requires one common scratch shape and spacing; native grids remain per-layer"
                .to_string(),
        });
    }
    let fft_shape = [conv_grid[0] * 2, conv_grid[1] * 2, conv_grid[2] * 2];
    let layout = CommonTransformLayout::for_pair(
        conv_grid,
        conv_grid,
        mode,
        [0; 3],
        [0; 3],
        [0; 3],
        conv_grid,
        if mode == ConvolutionMode::TwoDStack {
            [fft_shape[0], fft_shape[1], 1]
        } else {
            fft_shape
        },
        1.0 / (if mode == ConvolutionMode::TwoDStack {
            fft_shape[0] * fft_shape[1]
        } else {
            fft_shape[0] * fft_shape[1] * fft_shape[2]
        }) as f64,
    )
    .map_err(|error| RunError {
        message: format!("common multilayer transform layout: {error}"),
    })?;

    MultilayerDemagRuntime::new_with_layout_descriptors_and_kernel_builder(
        conv_grid,
        conv_cell_size,
        layout,
        descriptors,
        |src_index, dst_index, src_descriptor, dst_descriptor| {
            let source_cell_size = if mode == ConvolutionMode::TwoDStack {
                if src_descriptor.native.shape[2] != 1 {
                    return Err(format!(
                        "two_d_stack source layer '{}' requires one native Z cell for its irregular thickness kernel",
                        src_descriptor.layer_id
                    ));
                }
                [
                    src_descriptor.scratch.spacing[0],
                    src_descriptor.scratch.spacing[1],
                    src_descriptor.native.spacing[2],
                ]
            } else {
                src_descriptor.scratch.spacing
            };
            let destination_cell_size = if mode == ConvolutionMode::TwoDStack {
                if dst_descriptor.native.shape[2] != 1 {
                    return Err(format!(
                        "two_d_stack destination layer '{}' requires one native Z cell for its irregular thickness kernel",
                        dst_descriptor.layer_id
                    ));
                }
                [
                    dst_descriptor.scratch.spacing[0],
                    dst_descriptor.scratch.spacing[1],
                    dst_descriptor.native.spacing[2],
                ]
            } else {
                dst_descriptor.scratch.spacing
            };
            let offset = [
                dst_descriptor.scratch.origin[0] - src_descriptor.scratch.origin[0]
                    + 0.5 * (destination_cell_size[0] - source_cell_size[0]),
                dst_descriptor.scratch.origin[1] - src_descriptor.scratch.origin[1]
                    + 0.5 * (destination_cell_size[1] - source_cell_size[1]),
                dst_descriptor.scratch.origin[2] - src_descriptor.scratch.origin[2]
                    + 0.5 * (destination_cell_size[2] - source_cell_size[2]),
            ];
            let kernel = compute_shifted_kernel_pair(
                conv_grid,
                source_cell_size,
                destination_cell_size,
                offset,
            )
            .map_err(|error| {
                format!(
                    "kernel pair source='{}' destination='{}' rejected: {error}",
                    src_descriptor.layer_id, dst_descriptor.layer_id
                )
            })?;
            let kernel = if mode == ConvolutionMode::TwoDStack {
                collapse_kernel_z_plane(kernel)
                    .map_err(|error| format!("2-D multilayer kernel collapse: {error}"))?
            } else {
                kernel
            };
            Ok(KernelPair {
                src_layer: src_index,
                dst_layer: dst_index,
                kernel,
            })
        },
    )
    .map_err(|error| RunError {
        message: format!("multilayer CPU runtime descriptor validation: {error}"),
    })
}

fn build_mtj_layer_views<'a>(
    contexts: &'a [LayerContext],
    magnetizations: &[&'a [[f64; 3]]],
) -> Vec<fullmag_engine::multilayer_mtj::MtjLayerView<'a>> {
    contexts
        .iter()
        .zip(magnetizations.iter())
        .map(|(context, m)| fullmag_engine::multilayer_mtj::MtjLayerView {
            magnetization: m,
            active_mask: context.problem.active_mask.as_deref(),
            ms_scalar: context.problem.material.saturation_magnetisation,
            ms_field: context.problem.ms_field.as_deref(),
            cell_volume_m3: context.problem.cell_size.volume(),
        })
        .collect()
}

fn accumulate_multilayer_mtj_for_contexts_with_vcma(
    contexts: &[LayerContext],
    magnetizations: &[&[[f64; 3]]],
    vcma_modulations: Option<&[super::multilayer_mtj_driver::OwnedVcmaBindingModulation]>,
) -> Option<fullmag_engine::multilayer_mtj::MtjMultilayerAccumulation> {
    let first = contexts.first()?;
    if first.mtj_terms.is_empty() {
        return None;
    }
    let views = build_mtj_layer_views(contexts, magnetizations);
    let vcma_views = vcma_modulations.map(|mods| {
        mods.iter()
            .map(super::multilayer_mtj_driver::OwnedVcmaBindingModulation::as_view)
            .collect::<Vec<_>>()
    });
    Some(
        fullmag_engine::multilayer_mtj::accumulate_multilayer_mtj_fields_and_energies_with_vcma(
            &views,
            &first.mtj_terms.interlayer_couplings,
            &first.mtj_terms.exchange_bias_interfaces,
            &first.mtj_terms.interfacial_anisotropies,
            vcma_views.as_deref(),
        ),
    )
}

fn observe_multilayer(
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    demag_runtime: Option<&MultilayerDemagRuntime>,
) -> Result<StateObservables, RunError> {
    observe_multilayer_with_extra_and_mtj(contexts, states, demag_runtime, None, None, None)
}

fn observe_multilayer_with_mtj(
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    demag_runtime: Option<&MultilayerDemagRuntime>,
    mtj_driver: Option<&super::multilayer_mtj_driver::MultilayerMtjDriver>,
    tier2_driver: Option<&super::multilayer_tier2_driver::MultilayerTier2Driver>,
) -> Result<StateObservables, RunError> {
    observe_multilayer_with_extra_and_mtj(
        contexts,
        states,
        demag_runtime,
        None,
        mtj_driver,
        tier2_driver,
    )
}

fn observe_multilayer_with_extra_and_mtj(
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    demag_runtime: Option<&MultilayerDemagRuntime>,
    extra_h_mel: Option<&[Vec<[f64; 3]>]>,
    mtj_driver: Option<&super::multilayer_mtj_driver::MultilayerMtjDriver>,
    tier2_driver: Option<&super::multilayer_tier2_driver::MultilayerTier2Driver>,
) -> Result<StateObservables, RunError> {
    let mut layer_demag = compute_demag_fields(contexts, states, demag_runtime)?;
    let layer_m_refs = states
        .iter()
        .map(ExchangeLlgState::magnetization)
        .collect::<Vec<_>>();
    let mtj_views = build_mtj_layer_views(contexts, &layer_m_refs);
    let mtj_coupling = mtj_driver
        .and_then(|d| d.latest_observation_coupling(&mtj_views))
        .or_else(|| {
            tier2_driver.and_then(
                super::multilayer_tier2_driver::MultilayerTier2Driver::latest_observation_coupling,
            )
        });
    let mtj_acc = accumulate_multilayer_mtj_for_contexts_with_vcma(
        contexts,
        &layer_m_refs,
        mtj_coupling
            .as_ref()
            .map(|c| c.vcma_modulations.as_slice()),
    );
    let mut magnetization = Vec::new();
    let mut exchange_field = Vec::new();
    let mut demag_field = Vec::new();
    let mut external_field = Vec::new();
    let mut anisotropy_field = Vec::new();
    let mut cubic_anisotropy_field = Vec::new();
    let mut dmi_field = Vec::new();
    let mut rotated_dmi_field = Vec::new();
    let mut bulk_dmi_field = Vec::new();
    let mut oersted_field = Vec::new();
    let mut effective_field = Vec::new();
    let mut magnetoelastic_field = Vec::new();
    let mut exchange_energy = 0.0;
    let mut demag_energy = 0.0;
    let mut external_energy = 0.0;
    let mut anisotropy_energy = 0.0;
    let mut dmi_energy = 0.0;
    let mut rotated_dmi_energy = 0.0;
    let mut prescribed_energy = 0.0;
    let mut max_dm_dt: f64 = 0.0;
    let mut max_h_eff: f64 = 0.0;
    let mut max_h_demag: f64 = 0.0;
    let mut torque_field = Vec::new();
    let mut per_object_scalars: std::collections::HashMap<
        String,
        std::collections::HashMap<String, f64>,
    > = std::collections::HashMap::new();

    let has_oersted = mtj_coupling
        .as_ref()
        .is_some_and(|c| c.oersted_fields.is_some());

    for (index, context) in contexts.iter().enumerate() {
        let state = &states[index];
        let mut local_demag = layer_demag.remove(0);
        zero_outside_active(&mut local_demag, context.problem.active_mask.as_deref());
        let local_observables = context.problem.observe(state).map_err(|error| RunError {
            message: format!(
                "local observables for magnet '{}': {}",
                context.magnet_name, error
            ),
        })?;
        let (mut local_anisotropy, mut local_cubic_anisotropy) = context
            .problem
            .anisotropy_field_components(state.magnetization());
        let mut local_dmi = context.problem.interfacial_dmi_field(state.magnetization());
        let mut local_rotated_dmi = context
            .problem
            .rotated_interfacial_dmi_field(state.magnetization());
        let mut local_bulk_dmi = context.problem.bulk_dmi_field(state.magnetization());
        let local_exchange = local_observables.exchange_field;
        let mut local_external = local_observables.external_field;
        zero_outside_active(&mut local_external, context.problem.active_mask.as_deref());
        zero_outside_active(
            &mut local_anisotropy,
            context.problem.active_mask.as_deref(),
        );
        zero_outside_active(
            &mut local_cubic_anisotropy,
            context.problem.active_mask.as_deref(),
        );
        zero_outside_active(&mut local_dmi, context.problem.active_mask.as_deref());
        zero_outside_active(
            &mut local_rotated_dmi,
            context.problem.active_mask.as_deref(),
        );
        zero_outside_active(&mut local_bulk_dmi, context.problem.active_mask.as_deref());
        let mut local_oersted = mtj_coupling
            .as_ref()
            .and_then(|c| c.oersted_fields.as_ref())
            .and_then(|layers| layers.get(index))
            .cloned();
        if let Some(ref mut h_oe) = local_oersted {
            zero_outside_active(h_oe, context.problem.active_mask.as_deref());
        }
        let mut local_effective = local_observables.effective_field;
        for cell in 0..local_effective.len() {
            local_effective[cell] = add(local_effective[cell], local_demag[cell]);
            if let Some(ref mtj) = mtj_acc {
                local_effective[cell] = add(local_effective[cell], mtj.fields[index][cell]);
            }
            if let Some(ref h_oe) = local_oersted {
                local_effective[cell] = add(local_effective[cell], h_oe[cell]);
            }
        }
        if let Some(h_mel_layers) = extra_h_mel {
            if let Some(local_h_mel) = h_mel_layers.get(index) {
                for cell in 0..local_effective.len().min(local_h_mel.len()) {
                    local_effective[cell] = add(local_effective[cell], local_h_mel[cell]);
                }
                magnetoelastic_field.extend_from_slice(local_h_mel);
            }
        }
        zero_outside_active(&mut local_effective, context.problem.active_mask.as_deref());
        let mut rhs = llg_rhs_for_layer(context, state.magnetization(), &local_effective);
        if let Some(ref coupling) = mtj_coupling {
            if let Some(layer_tg) = coupling.stt_gilbert_sources.get(index) {
                add_stt_gilbert_sources_to_rhs(
                    context,
                    state.magnetization(),
                    layer_tg,
                    &mut rhs,
                );
                zero_outside_active(&mut rhs, context.problem.active_mask.as_deref());
            }
        }

        let local_mel = context.problem.magnetoelastic_energy(state.magnetization());
        prescribed_energy += local_mel;
        if context.problem.terms.magnetoelastic.is_some() {
            magnetoelastic_field.extend(context.problem.magnetoelastic_field(state.magnetization()));
        }
        let layer_cell_volume = context.problem.cell_size.volume();
        let local_exchange_energy = local_observables.exchange_energy_joules
            + mtj_acc
                .as_ref()
                .map_or(0.0, |mtj| mtj.exchange_energy_delta_j[index]);
        let local_demag_energy = state
            .magnetization()
            .iter()
            .zip(local_demag.iter())
            .enumerate()
            .map(|(cell, (m, h))| {
                -0.5 * MU0 * context.problem.ms_at(cell) * dot(*m, *h) * layer_cell_volume
            })
            .sum::<f64>();
        let local_external_energy = state
            .magnetization()
            .iter()
            .zip(local_external.iter())
            .enumerate()
            .map(|(cell, (m, h))| {
                -MU0 * context.problem.ms_at(cell) * dot(*m, *h) * layer_cell_volume
            })
            .sum::<f64>();
        let local_anisotropy_energy = local_observables.anisotropy_energy_joules
            + mtj_acc
                .as_ref()
                .map_or(0.0, |mtj| mtj.anisotropy_energy_delta_j[index]);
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
        torque_field.extend(compute_torque_field_for_layer(
            state.magnetization(),
            &local_effective,
            &context.problem,
            context.problem.dynamics.precession_enabled,
        ));

        let active_mask = context.problem.active_mask.as_deref();
        let moment_weights = state
            .magnetization()
            .iter()
            .enumerate()
            .map(|(cell, _)| {
                if active_mask.map(|mask| mask[cell]).unwrap_or(true) {
                    context.problem.ms_at(cell) * layer_cell_volume
                } else {
                    0.0
                }
            })
            .collect::<Vec<_>>();
        let [mx, my, mz] = crate::scalar_metrics::weighted_average_magnetization_components(
            state.magnetization(),
            &moment_weights,
        );
        let m_weight = moment_weights.iter().sum::<f64>();
        per_object_scalars.insert(
            context.magnet_name.clone(),
            std::collections::HashMap::from([
                ("e_ex".to_string(), local_exchange_energy),
                ("e_demag".to_string(), local_demag_energy),
                ("e_ext".to_string(), local_external_energy),
                ("e_ani".to_string(), local_anisotropy_energy),
                ("e_dmi".to_string(), local_dmi_energy),
                ("e_rotated_dmi".to_string(), local_rotated_dmi_energy),
                ("e_mel".to_string(), local_mel),
                (
                    "e_total".to_string(),
                    local_exchange_energy
                        + local_demag_energy
                        + local_external_energy
                        + local_anisotropy_energy
                        + local_dmi_energy + local_mel,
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
        cubic_anisotropy_field.extend(local_cubic_anisotropy);
        dmi_field.extend(local_dmi);
        rotated_dmi_field.extend(local_rotated_dmi);
        bulk_dmi_field.extend(local_bulk_dmi);
        if has_oersted {
            if let Some(h_oe) = local_oersted {
                oersted_field.extend(h_oe);
            } else {
                oersted_field.extend(zero_vectors(local_effective.len()));
            }
        }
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
        magnetoelastic_field,
        cubic_anisotropy_field,
        bulk_dmi_field,
        oersted_field,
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
            + dmi_energy + prescribed_energy,
        max_dm_dt,
        max_rhs_all_norm_per_s: max_dm_dt,
        max_h_eff,
        max_h_demag,
        max_torque_Apm: max_torque_apm,
        max_torque_all_Apm: max_torque_apm,
        per_object_scalars,
    })
}

fn step_multilayer(
    contexts: &[LayerContext],
    states: &mut [ExchangeLlgState],
    demag_runtime: Option<&MultilayerDemagRuntime>,
    dt: f64,
    integrator: IntegratorChoice,
    frozen_spins: Option<&fullmag_engine::FrozenSpinsState>,
    abm3_history: Option<&mut MultilayerAbm3History>,
    mut mech_coupled: Option<&mut (
        FdmCpuElastodynamicsEngine,
        StaggeredMechanicalState,
        MultilayerMagneticMapping,
    )>,
    mtj_driver: Option<&mut super::multilayer_mtj_driver::MultilayerMtjDriver>,
    tier2_driver: Option<&mut super::multilayer_tier2_driver::MultilayerTier2Driver>,
) -> Result<(), RunError> {
    if contexts.iter().any(|ctx| ctx.problem.temperature > 0.0)
        && integrator != IntegratorChoice::Heun
    {
        return Err(RunError {
            message: format!(
                "multilayer FDM CPU thermal sLLG requires Heun integrator, got {:?}",
                integrator
            ),
        });
    }
    if integrator == IntegratorChoice::Abm3 {
        if mech_coupled.is_some() {
            return Err(RunError {
                message: "IntegratorChoice::Abm3 is not supported for bidirectional multilayer FDM CPU elastodynamics".to_string(),
            });
        }
        if mtj_driver.is_some() || tier2_driver.is_some() {
            return Err(RunError {
                message: "multilayer MTJ/Tier-2 transport requires fixed-step heun, rk4, or rk23 (abm3 is unsupported)".to_string(),
            });
        }
        let history = abm3_history.ok_or_else(|| RunError {
            message: "multilayer ABM3 execution requires a persistent history buffer".to_string(),
        })?;
        return step_multilayer_abm3(contexts, states, demag_runtime, dt, frozen_spins, history);
    }
    if abm3_history.is_some() {
        return Err(RunError {
            message: "multilayer ABM3 history was supplied for a non-ABM3 integrator".to_string(),
        });
    }
    let t_now = current_time(states);
    let m0 = states
        .iter()
        .map(|state| state.magnetization().to_vec())
        .collect::<Vec<_>>();
    // When bidirectional elastodynamics is active, synchronize mechanical stages directly inside
    // every magnetic RK stage (Heun, RK4, RK23+Hermite, DP45+Hermite)!
    if let Some((eng, mst, map)) = mech_coupled.as_deref_mut() {
        if mtj_driver.is_some() || tier2_driver.is_some() {
            return Err(RunError {
                message: "combined multilayer elastodynamics + MTJ/Tier-2 transport is unsupported in v1".to_string(),
            });
        }
        let eval_ml_rhs = |eng_in: &mut FdmCpuElastodynamicsEngine,
                           mst_in: &mut StaggeredMechanicalState,
                           m_layers: &[Vec<[f64; 3]>],
                           t_eval: f64|
         -> Result<Vec<Vec<[f64; 3]>>, RunError> {
            let mut constrained = m_layers.to_vec();
            if let Some(frozen) = frozen_spins {
                restore_frozen_reference_by_layer_offsets(frozen, &mut constrained)?;
            }
            let layer_ms: Vec<&[[f64; 3]]> = constrained.iter().map(|v| v.as_slice()).collect();
            let mut layer_h_mel: Vec<Vec<[f64; 3]>> = constrained
                .iter()
                .map(|v| vec![[0.0; 3]; v.len()])
                .collect();
            {
                let mut refs: Vec<&mut [[f64; 3]]> =
                    layer_h_mel.iter_mut().map(|v| v.as_mut_slice()).collect();
                eng_in
                    .add_h_mel_and_energies_multilayer(mst_in, map, &layer_ms, t_eval, &mut refs)
                    .map_err(|e| RunError {
                        message: format!("multilayer H_mel stage evaluation failed: {e}"),
                    })?;
            }
            let mut rhs = llg_rhs_multilayer_with_extra_and_mtj(
                contexts,
                &constrained,
                demag_runtime,
                Some(&layer_h_mel),
                None,
            )?;
            let pure_damping = contexts
                .first()
                .is_some_and(|ctx| !ctx.problem.dynamics.precession_enabled);
            if eng_in.mode != fullmag_ir::FdmMechanicalModeIR::Quasistatic
                && !pure_damping
                && eng_in.has_any_barnett()
            {
                let omega_mech = eng_in.compute_cell_omega_lat(mst_in);
                let mut omega_layers: Vec<Vec<[f64; 3]>> = map
                    .layer_cells
                    .iter()
                    .map(|&[nx, ny, nz]| vec![[0.0; 3]; nx * ny * nz])
                    .collect();
                for (c_mech, overlaps) in map.table.cell_overlaps.iter().enumerate() {
                    let mid = eng_in.grid.material_id_mask[c_mech];
                    if mid == 0 {
                        continue;
                    }
                    let mat = &eng_in.grid.materials[mid as usize - 1];
                    if !mat.is_ferromagnet || !mat.include_barnett_gyromagnetic {
                        continue;
                    }
                    let w_c = omega_mech[c_mech];
                    for ov in overlaps {
                        let weight = ov.overlap_vol / map.table.layer_native_volumes[ov.layer];
                        let dst = &mut omega_layers[ov.layer][ov.native_idx];
                        dst[0] += weight * w_c[0];
                        dst[1] += weight * w_c[1];
                        dst[2] += weight * w_c[2];
                    }
                }
                for (l, ctx) in contexts.iter().enumerate() {
                    for i in 0..constrained[l].len() {
                        let active = ctx
                            .problem
                            .active_mask
                            .as_ref()
                            .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
                        if !active {
                            continue;
                        }
                        let alpha = ctx.problem.alpha_at(i);
                        if alpha > 0.0 {
                            let tau = FdmCpuElastodynamicsEngine::eval_barnett_torque(
                                constrained[l][i],
                                omega_layers[l][i],
                                alpha,
                            );
                            rhs[l][i][0] += tau[0];
                            rhs[l][i][1] += tau[1];
                            rhs[l][i][2] += tau[2];
                        }
                    }
                }
            }
            if let Some(frozen) = frozen_spins {
                zero_frozen_rhs_by_layer_offsets(frozen, &mut rhs)?;
            }
            Ok(rhs)
        };

        let push_ml_dm_dt_to_mech =
            |eng_in: &FdmCpuElastodynamicsEngine, k_layers: &[Vec<[f64; 3]>]| -> Vec<[f64; 3]> {
                let mut dm_dt_mech = vec![[0.0; 3]; eng_in.grid.cell_count()];
                for (c_mech, overlaps) in map.table.cell_overlaps.iter().enumerate() {
                    let mut vol_sum = 0.0_f64;
                    let mut acc = [0.0_f64; 3];
                    for ov in overlaps {
                        vol_sum += ov.overlap_vol;
                        let v = k_layers[ov.layer][ov.native_idx];
                        acc[0] += ov.overlap_vol * v[0];
                        acc[1] += ov.overlap_vol * v[1];
                        acc[2] += ov.overlap_vol * v[2];
                    }
                    if vol_sum > 0.0 {
                        dm_dt_mech[c_mech] = [acc[0] / vol_sum, acc[1] / vol_sum, acc[2] / vol_sum];
                    }
                }
                dm_dt_mech
            };

        let mut corrected: Vec<Vec<[f64; 3]>> = match integrator {
            IntegratorChoice::Heun => {
                let k1 = eval_ml_rhs(eng, mst, &m0, t_now)?;
                let mut m_pred = combine_abm3_normalized(&m0, &[(&k1, 1.0)], dt)?;
                if let Some(frozen) = frozen_spins {
                    restore_frozen_reference_by_layer_offsets(frozen, &mut m_pred)?;
                }
                let mech_pre = mst.clone();
                let refs0: Vec<&[[f64; 3]]> = m0.iter().map(|v| v.as_slice()).collect();
                let refs_p: Vec<&[[f64; 3]]> = m_pred.iter().map(|v| v.as_slice()).collect();
                if eng.mode != fullmag_ir::FdmMechanicalModeIR::Quasistatic && eng.has_any_barnett()
                {
                    let dm_dt_mech = push_ml_dm_dt_to_mech(eng, &k1);
                    FdmCpuElastodynamicsEngine::set_dm_dt_mech(mst, Some(&dm_dt_mech));
                }
                eng.advance_stage_subcycled_multilayer(mst, map, t_now, dt, &refs0, &refs_p)
                    .map_err(|e| RunError {
                        message: format!("multilayer Heun stage mechanics failed: {e}"),
                    })?;
                if eng.mode != fullmag_ir::FdmMechanicalModeIR::Quasistatic && eng.has_any_barnett()
                {
                    FdmCpuElastodynamicsEngine::set_dm_dt_mech(mst, None);
                }
                let k2 = eval_ml_rhs(eng, mst, &m_pred, t_now + dt)?;
                let mut m_next = combine_abm3_normalized(&m0, &[(&k1, 0.5), (&k2, 0.5)], dt)?;
                if let Some(frozen) = frozen_spins {
                    restore_frozen_reference_by_layer_offsets(frozen, &mut m_next)?;
                }
                let h_dm0: Vec<Vec<[f64; 3]>> = k1
                    .iter()
                    .map(|l| l.iter().map(|v| [dt * v[0], dt * v[1], dt * v[2]]).collect())
                    .collect();
                let h_dm1: Vec<Vec<[f64; 3]>> = k2
                    .iter()
                    .map(|l| l.iter().map(|v| [dt * v[0], dt * v[1], dt * v[2]]).collect())
                    .collect();
                let refs_n: Vec<&[[f64; 3]]> = m_next.iter().map(|v| v.as_slice()).collect();
                let r_dm0: Vec<&[[f64; 3]]> = h_dm0.iter().map(|v| v.as_slice()).collect();
                let r_dm1: Vec<&[[f64; 3]]> = h_dm1.iter().map(|v| v.as_slice()).collect();
                let mech_pred = mst.clone();
                let _ = eng
                    .advance_hermite_corrector_multilayer(
                        &mech_pre, &mech_pred, mst, map, t_now, dt, &refs0, &r_dm0, &refs_n,
                        &r_dm1, 1.0e-18, 1.0e-6,
                    )
                    .map_err(|e| RunError {
                        message: format!("multilayer Heun Hermite corrector failed: {e}"),
                    })?;
                if eng.mode != fullmag_ir::FdmMechanicalModeIR::Quasistatic && eng.has_any_barnett()
                {
                    let dm_dt_mech = push_ml_dm_dt_to_mech(eng, &k2);
                    FdmCpuElastodynamicsEngine::set_dm_dt_mech(mst, Some(&dm_dt_mech));
                }
                m_next
            }
            IntegratorChoice::Rk4 => {
                let mech_pre = mst.clone();
                let mut mech_work = mech_pre.clone();
                let k1 = eval_ml_rhs(eng, &mut mech_work, &m0, t_now)?;
                let mut m2 = combine_abm3_normalized(&m0, &[(&k1, 0.5)], dt)?;
                if let Some(frozen) = frozen_spins {
                    restore_frozen_reference_by_layer_offsets(frozen, &mut m2)?;
                }
                {
                    let r0: Vec<&[[f64; 3]]> = m0.iter().map(|v| v.as_slice()).collect();
                    let r2: Vec<&[[f64; 3]]> = m2.iter().map(|v| v.as_slice()).collect();
                    if eng.mode != fullmag_ir::FdmMechanicalModeIR::Quasistatic
                        && eng.has_any_barnett()
                    {
                        let dm_dt_mech = push_ml_dm_dt_to_mech(eng, &k1);
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(
                            &mut mech_work,
                            Some(&dm_dt_mech),
                        );
                    }
                    eng.advance_stage_subcycled_multilayer(
                        &mut mech_work,
                        map,
                        t_now,
                        0.5 * dt,
                        &r0,
                        &r2,
                    )
                    .map_err(|e| RunError {
                        message: format!("multilayer RK4 stage 2 mechanics failed: {e}"),
                    })?;
                    if eng.mode != fullmag_ir::FdmMechanicalModeIR::Quasistatic
                        && eng.has_any_barnett()
                    {
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(&mut mech_work, None);
                    }
                }
                let k2 = eval_ml_rhs(eng, &mut mech_work, &m2, t_now + 0.5 * dt)?;
                let mut m3 = combine_abm3_normalized(&m0, &[(&k2, 0.5)], dt)?;
                if let Some(frozen) = frozen_spins {
                    restore_frozen_reference_by_layer_offsets(frozen, &mut m3)?;
                }
                let k3 = eval_ml_rhs(eng, &mut mech_work, &m3, t_now + 0.5 * dt)?;
                let mut m4 = combine_abm3_normalized(&m0, &[(&k3, 1.0)], dt)?;
                if let Some(frozen) = frozen_spins {
                    restore_frozen_reference_by_layer_offsets(frozen, &mut m4)?;
                }
                {
                    let r3: Vec<&[[f64; 3]]> = m3.iter().map(|v| v.as_slice()).collect();
                    let r4: Vec<&[[f64; 3]]> = m4.iter().map(|v| v.as_slice()).collect();
                    if eng.mode != fullmag_ir::FdmMechanicalModeIR::Quasistatic
                        && eng.has_any_barnett()
                    {
                        let dm_dt_mech = push_ml_dm_dt_to_mech(eng, &k3);
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(
                            &mut mech_work,
                            Some(&dm_dt_mech),
                        );
                    }
                    eng.advance_stage_subcycled_multilayer(
                        &mut mech_work,
                        map,
                        t_now + 0.5 * dt,
                        0.5 * dt,
                        &r3,
                        &r4,
                    )
                    .map_err(|e| RunError {
                        message: format!("multilayer RK4 stage 4 mechanics failed: {e}"),
                    })?;
                    if eng.mode != fullmag_ir::FdmMechanicalModeIR::Quasistatic
                        && eng.has_any_barnett()
                    {
                        FdmCpuElastodynamicsEngine::set_dm_dt_mech(&mut mech_work, None);
                    }
                }
                let k4 = eval_ml_rhs(eng, &mut mech_work, &m4, t_now + dt)?;
                let mut m_next = combine_abm3_normalized(
                    &m0,
                    &[
                        (&k1, 1.0 / 6.0),
                        (&k2, 2.0 / 6.0),
                        (&k3, 2.0 / 6.0),
                        (&k4, 1.0 / 6.0),
                    ],
                    dt,
                )?;
                if let Some(frozen) = frozen_spins {
                    restore_frozen_reference_by_layer_offsets(frozen, &mut m_next)?;
                }
                let h_dm0: Vec<Vec<[f64; 3]>> = k1
                    .iter()
                    .map(|l| l.iter().map(|v| [dt * v[0], dt * v[1], dt * v[2]]).collect())
                    .collect();
                let h_dm1: Vec<Vec<[f64; 3]>> = k4
                    .iter()
                    .map(|l| l.iter().map(|v| [dt * v[0], dt * v[1], dt * v[2]]).collect())
                    .collect();
                let r0: Vec<&[[f64; 3]]> = m0.iter().map(|v| v.as_slice()).collect();
                let rn: Vec<&[[f64; 3]]> = m_next.iter().map(|v| v.as_slice()).collect();
                let rd0: Vec<&[[f64; 3]]> = h_dm0.iter().map(|v| v.as_slice()).collect();
                let rd1: Vec<&[[f64; 3]]> = h_dm1.iter().map(|v| v.as_slice()).collect();
                let _ = eng
                    .advance_hermite_corrector_multilayer(
                        &mech_pre, &mech_work, mst, map, t_now, dt, &r0, &rd0, &rn, &rd1, 1.0e-18,
                        1.0e-6,
                    )
                    .map_err(|e| RunError {
                        message: format!("multilayer RK4 Hermite corrector failed: {e}"),
                    })?;
                if eng.mode != fullmag_ir::FdmMechanicalModeIR::Quasistatic && eng.has_any_barnett()
                {
                    let dm_dt_mech = push_ml_dm_dt_to_mech(eng, &k4);
                    FdmCpuElastodynamicsEngine::set_dm_dt_mech(mst, Some(&dm_dt_mech));
                }
                m_next
            }
            IntegratorChoice::Rk23 | IntegratorChoice::Rk45 => {
                // Flatten layers for production step_dp45_hermite_coupled / step_rk23_hermite_coupled!
                let mut offsets = Vec::with_capacity(m0.len() + 1);
                offsets.push(0usize);
                let mut flat_m = Vec::new();
                for l in &m0 {
                    flat_m.extend_from_slice(l);
                    offsets.push(flat_m.len());
                }
                let target = CoupledMechanicsTarget::Multilayer {
                    mapping: map,
                    layer_offsets: &offsets,
                };
                let mut fsal_k1 = None;
                let cfg = CoupledMultirateStepConfig {
                    force_accept: true,
                    renormalize_final_m: true,
                    ..CoupledMultirateStepConfig::default()
                };
                let rhs_flat = |eng_in: &mut FdmCpuElastodynamicsEngine,
                                mst_in: &mut StaggeredMechanicalState,
                                m_flat: &[[f64; 3]],
                                t_eval: f64,
                                dm_flat: &mut [[f64; 3]]|
                 -> Result<(), EngineError> {
                    let layers_in: Vec<Vec<[f64; 3]>> = (0..m0.len())
                        .map(|l| m_flat[offsets[l]..offsets[l + 1]].to_vec())
                        .collect();
                    let rhs_l = eval_ml_rhs(eng_in, mst_in, &layers_in, t_eval)
                        .map_err(|e| EngineError::new(e.message))?;
                    let mut pos = 0;
                    for l in rhs_l {
                        let len = l.len();
                        dm_flat[pos..(pos + len)].copy_from_slice(&l);
                        pos += len;
                    }
                    Ok(())
                };
                if integrator == IntegratorChoice::Rk45 {
                    let _ = step_dp45_hermite_coupled(
                        eng, mst, &mut flat_m, None, &mut fsal_k1, &target, t_now, dt, cfg,
                        rhs_flat,
                    )
                    .map_err(|e| RunError {
                        message: format!("multilayer DP45+Hermite step failed: {e}"),
                    })?;
                } else {
                    let _ = step_rk23_hermite_coupled(
                        eng, mst, &mut flat_m, None, &mut fsal_k1, &target, t_now, dt, cfg,
                        rhs_flat,
                    )
                    .map_err(|e| RunError {
                        message: format!("multilayer RK23+Hermite step failed: {e}"),
                    })?;
                }
                (0..m0.len())
                    .map(|l| flat_m[offsets[l]..offsets[l + 1]].to_vec())
                    .collect()
            }
            IntegratorChoice::Abm3 => unreachable!(),
        };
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
        return Ok(());
    }

    let t0 = t_now;

    let mut corrected = if let Some(driver) = mtj_driver {
        let mtj_snap = driver.begin_step_snapshot();
        let stage_result = crate::fdm::multilayer::explicit_rk_step_staged(
            &m0,
            t0,
            dt,
            integrator,
            |_stage_idx, t_stage, dt_stage, m| {
                let mut constrained = m.to_vec();
                if let Some(frozen) = frozen_spins {
                    restore_frozen_reference_by_layer_offsets(frozen, &mut constrained)
                        .map_err(|error| error.message)?;
                }
                let layer_refs = constrained
                    .iter()
                    .map(Vec::as_slice)
                    .collect::<Vec<_>>();
                let views = build_mtj_layer_views(contexts, &layer_refs);
                let coupling = driver
                    .evaluate_stage(&views, t_stage, dt_stage)
                    .map_err(|error| error.message)?;
                let mut rhs = llg_rhs_multilayer_with_extra_and_mtj(
                    contexts,
                    &constrained,
                    demag_runtime,
                    None,
                    Some(&coupling),
                )
                .map_err(|error| error.message)?;
                if let Some(frozen) = frozen_spins {
                    zero_frozen_rhs_by_layer_offsets(frozen, &mut rhs)
                        .map_err(|error| error.message)?;
                }
                Ok(rhs)
            },
        );
        let mut accepted = match stage_result {
            Ok(next) => next,
            Err(message) => {
                driver.rollback_step(mtj_snap);
                return Err(RunError { message });
            }
        };
        if let Some(frozen) = frozen_spins {
            if let Err(err) = restore_frozen_reference_by_layer_offsets(frozen, &mut accepted) {
                driver.rollback_step(mtj_snap);
                return Err(err);
            }
        }
        let next_refs = accepted.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let next_views = build_mtj_layer_views(contexts, &next_refs);
        if let Err(err) = driver.commit_accepted_step(&next_views, t0 + dt, dt) {
            driver.rollback_step(mtj_snap);
            return Err(err);
        }
        accepted
    } else if let Some(driver) = tier2_driver {
        let t2_snap = driver.begin_step_snapshot();
        let stage_result = crate::fdm::multilayer::explicit_rk_step_staged(
            &m0,
            t0,
            dt,
            integrator,
            |_stage_idx, t_stage, _dt_stage, m| {
                let mut constrained = m.to_vec();
                if let Some(frozen) = frozen_spins {
                    restore_frozen_reference_by_layer_offsets(frozen, &mut constrained)
                        .map_err(|error| error.message)?;
                }
                let coupling = driver
                    .evaluate_stage(&constrained, t_stage)
                    .map_err(|error| error.message)?;
                let mut rhs = llg_rhs_multilayer_with_extra_and_mtj(
                    contexts,
                    &constrained,
                    demag_runtime,
                    None,
                    Some(&coupling),
                )
                .map_err(|error| error.message)?;
                if let Some(frozen) = frozen_spins {
                    zero_frozen_rhs_by_layer_offsets(frozen, &mut rhs)
                        .map_err(|error| error.message)?;
                }
                Ok(rhs)
            },
        );
        let mut accepted = match stage_result {
            Ok(next) => next,
            Err(message) => {
                driver.rollback_step(t2_snap);
                return Err(RunError { message });
            }
        };
        if let Some(frozen) = frozen_spins {
            if let Err(err) = restore_frozen_reference_by_layer_offsets(frozen, &mut accepted) {
                driver.rollback_step(t2_snap);
                return Err(err);
            }
        }
        if let Err(err) = driver.commit_accepted_step(&accepted, t0 + dt) {
            driver.rollback_step(t2_snap);
            return Err(err);
        }
        accepted
    } else {
        let mut accepted = crate::fdm::multilayer::explicit_rk_step(&m0, dt, integrator, |m| {
            let mut constrained = m.to_vec();
            if let Some(frozen) = frozen_spins {
                restore_frozen_reference_by_layer_offsets(frozen, &mut constrained)
                    .map_err(|error| error.message)?;
            }
            let mut rhs = llg_rhs_multilayer(contexts, &constrained, demag_runtime)
                .map_err(|error| error.message)?;
            if let Some(frozen) = frozen_spins {
                zero_frozen_rhs_by_layer_offsets(frozen, &mut rhs)
                    .map_err(|error| error.message)?;
            }
            Ok(rhs)
        })
        .map_err(|message| RunError { message })?;
        if let Some(frozen) = frozen_spins {
            restore_frozen_reference_by_layer_offsets(frozen, &mut accepted)?;
        }
        accepted
    };

    for (state, new_layer) in states.iter_mut().zip(corrected.drain(..)) {
        state
            .set_magnetization(new_layer)
            .map_err(|error| RunError {
                message: format!("setting multilayer magnetization: {}", error),
            })?;
        state.time_seconds += dt;
    }
    Ok(())
}

fn step_multilayer_abm3(
    contexts: &[LayerContext],
    states: &mut [ExchangeLlgState],
    demag_runtime: Option<&MultilayerDemagRuntime>,
    dt: f64,
    frozen_spins: Option<&fullmag_engine::FrozenSpinsState>,
    history: &mut MultilayerAbm3History,
) -> Result<(), RunError> {
    if !dt.is_finite() || dt <= 0.0 {
        return Err(RunError {
            message: format!("multilayer ABM3 requires a finite positive dt, got {dt}"),
        });
    }
    history.restart_if_dt_changed(dt);
    let initial = states
        .iter()
        .map(|state| state.magnetization().to_vec())
        .collect::<Vec<_>>();

    let accepted = if !history.is_ready() {
        // ABM3 startup is the same explicit Heun bootstrap used by the single
        // grid CPU solver.  The endpoint RHS is captured below, so no stale
        // pre-activation derivative can enter the multistep history.
        crate::fdm::multilayer::explicit_rk_step(
            &initial,
            dt,
            IntegratorChoice::Heun,
            |candidate| {
                masked_multilayer_rhs(contexts, candidate, demag_runtime, frozen_spins)
                    .map_err(|error| error.message)
            },
        )
        .map_err(|message| RunError { message })?
    } else {
        let f_n = history.rhs_history.first().ok_or_else(|| RunError {
            message: "multilayer ABM3 history missing f_n".to_string(),
        })?;
        let f_n1 = history.rhs_history.get(1).ok_or_else(|| RunError {
            message: "multilayer ABM3 history missing f_n_minus_1".to_string(),
        })?;
        let f_n2 = history.rhs_history.get(2).ok_or_else(|| RunError {
            message: "multilayer ABM3 history missing f_n_minus_2".to_string(),
        })?;
        let predicted = combine_abm3_normalized(
            &initial,
            &[(f_n, 23.0 / 12.0), (f_n1, -16.0 / 12.0), (f_n2, 5.0 / 12.0)],
            dt,
        )?;
        let predicted_rhs =
            masked_multilayer_rhs(contexts, &predicted, demag_runtime, frozen_spins)?;
        combine_abm3_normalized(
            &initial,
            &[
                (&predicted_rhs, 5.0 / 12.0),
                (f_n, 8.0 / 12.0),
                (f_n1, -1.0 / 12.0),
            ],
            dt,
        )?
    };

    let mut accepted = accepted;
    if let Some(frozen) = frozen_spins {
        restore_frozen_reference_by_layer_offsets(frozen, &mut accepted)?;
    }
    let endpoint_rhs = masked_multilayer_rhs(contexts, &accepted, demag_runtime, frozen_spins)?;
    let next_time = current_time(states) + dt;
    history.push(endpoint_rhs, next_time, dt);
    for (state, new_layer) in states.iter_mut().zip(accepted.into_iter()) {
        if state.magnetization().len() != new_layer.len() {
            return Err(RunError {
                message: "multilayer ABM3 accepted layer length mismatch".to_string(),
            });
        }
        state.magnetization_mut().copy_from_slice(&new_layer);
        state.time_seconds += dt;
    }
    Ok(())
}

fn masked_multilayer_rhs(
    contexts: &[LayerContext],
    candidate: &[Vec<[f64; 3]>],
    demag_runtime: Option<&MultilayerDemagRuntime>,
    frozen_spins: Option<&fullmag_engine::FrozenSpinsState>,
) -> Result<Vec<Vec<[f64; 3]>>, RunError> {
    let mut constrained = candidate.to_vec();
    if let Some(frozen) = frozen_spins {
        restore_frozen_reference_by_layer_offsets(frozen, &mut constrained)?;
    }
    let mut rhs = llg_rhs_multilayer(contexts, &constrained, demag_runtime)?;
    if let Some(frozen) = frozen_spins {
        zero_frozen_rhs_by_layer_offsets(frozen, &mut rhs)?;
    }
    Ok(rhs)
}

fn combine_abm3_normalized(
    initial: &[Vec<[f64; 3]>],
    increments: &[(&Vec<Vec<[f64; 3]>>, f64)],
    dt: f64,
) -> Result<Vec<Vec<[f64; 3]>>, RunError> {
    initial
        .iter()
        .enumerate()
        .map(|(layer_index, layer)| {
            layer
                .iter()
                .enumerate()
                .map(|(cell_index, value)| {
                    let mut candidate = *value;
                    for (rhs, coefficient) in increments {
                        let increment = rhs
                            .get(layer_index)
                            .and_then(|layer_rhs| layer_rhs.get(cell_index))
                            .ok_or_else(|| RunError {
                                message: format!(
                                    "multilayer ABM3 history shape mismatch at layer={layer_index} cell={cell_index}"
                                ),
                            })?;
                        for component in 0..3 {
                            candidate[component] += coefficient * dt * increment[component];
                        }
                    }
                    let magnitude = norm(candidate);
                    // Inactive native-mask cells hold m = 0 with a zero RHS.
                    if magnitude == 0.0 && *value == [0.0; 3] {
                        return Ok([0.0; 3]);
                    }
                    if !magnitude.is_finite() || magnitude == 0.0 {
                        return Err(RunError {
                            message:
                                "multilayer ABM3 stage produced a non-normalizable magnetization"
                                    .to_string(),
                        });
                    }
                    Ok([
                        candidate[0] / magnitude,
                        candidate[1] / magnitude,
                        candidate[2] / magnitude,
                    ])
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()
}

fn multilayer_abm3_plan_sha256(plan: &FdmMultilayerPlanIR) -> Result<String, RunError> {
    let bytes = serde_json::to_vec(plan).map_err(|error| RunError {
        message: format!("serializing multilayer plan for ABM3 checkpoint identity: {error}"),
    })?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn multilayer_abm3_checkpoint_value(
    plan: &FdmMultilayerPlanIR,
    states: &[ExchangeLlgState],
    frozen_spins: Option<&fullmag_engine::FrozenSpinsState>,
    history: &MultilayerAbm3History,
    step: u64,
    dt: f64,
) -> Result<serde_json::Value, RunError> {
    if plan.integrator != IntegratorChoice::Abm3 {
        return Err(RunError {
            message: "multilayer ABM3 checkpoint requested for a non-ABM3 plan".to_string(),
        });
    }
    if states.is_empty()
        || states
            .iter()
            .any(|state| state.time_seconds != states[0].time_seconds)
    {
        return Err(RunError {
            message: "multilayer ABM3 checkpoint requires synchronized layer clocks".to_string(),
        });
    }
    let time_seconds = states[0].time_seconds;
    let plan_sha256 = multilayer_abm3_plan_sha256(plan)?;
    let frozen_checkpoint = match (plan.frozen_spins.as_ref(), frozen_spins) {
        (Some(frozen_plan), Some(frozen)) => Some(
            FrozenSpinsCheckpointV1::from_runtime(
                frozen_plan,
                frozen,
                &flatten_layers(
                    &states
                        .iter()
                        .map(|state| state.magnetization().to_vec())
                        .collect::<Vec<_>>(),
                ),
                step,
                time_seconds,
                dt,
                "cpu_reference_multilayer",
                "cpu",
                "double",
            )
            .map_err(|error| RunError {
                message: format!("building multilayer Frozen Spins checkpoint: {error}"),
            })?
            .with_problem_sha256(plan_sha256.clone()),
        ),
        (None, None) => None,
        (Some(_), None) | (None, Some(_)) => {
            return Err(RunError {
                message: "multilayer ABM3 checkpoint Frozen Spins state/plan mismatch".to_string(),
            })
        }
    };
    let frozen_mask_sha256 = frozen_checkpoint
        .as_ref()
        .map(|checkpoint| checkpoint.mask_sha256.clone());
    let frozen_activation_epoch = frozen_checkpoint
        .as_ref()
        .map(|checkpoint| checkpoint.activation.epoch);
    let checkpoint = MultilayerAbm3CheckpointV1 {
        schema: MULTILAYER_ABM3_CHECKPOINT_SCHEMA.to_string(),
        plan_sha256,
        layer_grid: plan
            .layers
            .iter()
            .map(|layer| {
                [
                    layer.native_grid[0] as usize,
                    layer.native_grid[1] as usize,
                    layer.native_grid[2] as usize,
                ]
            })
            .collect(),
        layer_lengths: states
            .iter()
            .map(|state| state.magnetization().len())
            .collect(),
        step,
        time_seconds,
        last_dt: history.last_dt,
        startup_steps: history.startup_steps,
        history_resets: history.history_resets,
        magnetization: states
            .iter()
            .map(|state| state.magnetization().to_vec())
            .collect(),
        rhs_history: history.rhs_history.clone(),
        rhs_times_seconds: history.rhs_times_seconds.clone(),
        frozen_spins: frozen_checkpoint,
        frozen_mask_sha256,
        frozen_activation_epoch,
    };
    serde_json::to_value(checkpoint).map_err(|error| RunError {
        message: format!("serializing multilayer ABM3 checkpoint: {error}"),
    })
}

fn restore_multilayer_abm3_checkpoint(
    plan: &FdmMultilayerPlanIR,
    value: serde_json::Value,
    states: &mut [ExchangeLlgState],
) -> Result<
    (
        Option<fullmag_engine::FrozenSpinsState>,
        MultilayerAbm3History,
        u64,
    ),
    RunError,
> {
    if plan.integrator != IntegratorChoice::Abm3 {
        return Err(RunError {
            message: "multilayer ABM3 checkpoint requires an ABM3 execution plan".to_string(),
        });
    }
    if value.get("schema").and_then(serde_json::Value::as_str)
        != Some(MULTILAYER_ABM3_CHECKPOINT_SCHEMA)
    {
        return Err(RunError {
            message: format!(
                "unsupported multilayer ABM3 checkpoint schema (expected {MULTILAYER_ABM3_CHECKPOINT_SCHEMA})"
            ),
        });
    }
    let checkpoint: MultilayerAbm3CheckpointV1 =
        serde_json::from_value(value).map_err(|error| RunError {
            message: format!("invalid multilayer ABM3 checkpoint payload: {error}"),
        })?;
    let expected_plan_sha256 = multilayer_abm3_plan_sha256(plan)?;
    if checkpoint.plan_sha256 != expected_plan_sha256 {
        return Err(RunError {
            message: format!(
                "multilayer ABM3 checkpoint plan identity mismatch: checkpoint={}, expected={expected_plan_sha256}",
                checkpoint.plan_sha256
            ),
        });
    }
    if !checkpoint.time_seconds.is_finite()
        || checkpoint.time_seconds < 0.0
        || checkpoint.step == 0 && checkpoint.last_dt != 0.0
        || checkpoint.step > 0 && (!checkpoint.last_dt.is_finite() || checkpoint.last_dt <= 0.0)
    {
        return Err(RunError {
            message: "multilayer ABM3 checkpoint time/dt is invalid".to_string(),
        });
    }
    if checkpoint.layer_grid.len() != states.len()
        || checkpoint.layer_lengths.len() != states.len()
        || checkpoint.magnetization.len() != states.len()
    {
        return Err(RunError {
            message: format!(
                "multilayer ABM3 checkpoint layer count mismatch: checkpoint={}, expected={}",
                checkpoint.layer_grid.len(),
                states.len()
            ),
        });
    }
    for (index, state) in states.iter().enumerate() {
        let expected_grid = plan
            .layers
            .get(index)
            .map(|layer| {
                [
                    layer.native_grid[0] as usize,
                    layer.native_grid[1] as usize,
                    layer.native_grid[2] as usize,
                ]
            })
            .ok_or_else(|| RunError {
                message: format!("multilayer ABM3 plan is missing layer {index}"),
            })?;
        if checkpoint.layer_grid[index] != expected_grid
            || checkpoint.layer_lengths[index] != state.magnetization().len()
            || checkpoint.magnetization[index].len() != state.magnetization().len()
        {
            return Err(RunError {
                message: format!(
                    "multilayer ABM3 checkpoint layer layout mismatch at index {index}"
                ),
            });
        }
    }
    if checkpoint.startup_steps > 3
        || checkpoint.startup_steps as usize != checkpoint.rhs_history.len()
        || checkpoint.rhs_times_seconds.len() != checkpoint.rhs_history.len()
        || checkpoint.rhs_history.len() > 3
    {
        return Err(RunError {
            message: "multilayer ABM3 checkpoint history shape is invalid".to_string(),
        });
    }
    for (slot, rhs) in checkpoint.rhs_history.iter().enumerate() {
        if rhs.len() != states.len()
            || rhs.iter().enumerate().any(|(layer, values)| {
                values.len() != states[layer].magnetization().len()
                    || values.iter().flatten().any(|value| !value.is_finite())
            })
            || !checkpoint.rhs_times_seconds[slot].is_finite()
        {
            return Err(RunError {
                message: format!("multilayer ABM3 checkpoint RHS history slot {slot} is invalid"),
            });
        }
    }
    if checkpoint.rhs_history.is_empty() && checkpoint.last_dt != 0.0 {
        return Err(RunError {
            message: "multilayer ABM3 checkpoint has dt without RHS history".to_string(),
        });
    }

    let frozen = match (plan.frozen_spins.as_ref(), checkpoint.frozen_spins.as_ref()) {
        (Some(frozen_plan), Some(frozen_checkpoint)) => {
            if frozen_checkpoint.schema != FROZEN_SPINS_CHECKPOINT_SCHEMA {
                return Err(RunError {
                    message: "multilayer Frozen Spins checkpoint schema mismatch".to_string(),
                });
            }
            frozen_checkpoint
                .validate_problem_sha256(&expected_plan_sha256)
                .map_err(|error| RunError {
                    message: format!("multilayer Frozen Spins checkpoint identity: {error}"),
                })?;
            frozen_checkpoint
                .validate_for_plan(frozen_plan)
                .map_err(|error| RunError {
                    message: format!("multilayer Frozen Spins checkpoint validation: {error}"),
                })?;
            if frozen_checkpoint.step != checkpoint.step
                || frozen_checkpoint.time_s != checkpoint.time_seconds
                || frozen_checkpoint.dt != checkpoint.last_dt
                || frozen_checkpoint.magnetization != flatten_layers(&checkpoint.magnetization)
                || checkpoint.frozen_mask_sha256.as_deref()
                    != Some(frozen_checkpoint.mask_sha256.as_str())
                || checkpoint.frozen_activation_epoch != Some(frozen_checkpoint.activation.epoch)
            {
                return Err(RunError {
                    message: "multilayer Frozen Spins checkpoint envelope mismatch".to_string(),
                });
            }
            Some(
                frozen_checkpoint
                    .restore_engine_state(frozen_plan)
                    .map_err(|error| RunError {
                        message: format!("multilayer Frozen Spins checkpoint state: {error}"),
                    })?,
            )
        }
        (None, None) => None,
        (Some(_), None) | (None, Some(_)) => {
            return Err(RunError {
                message: "multilayer ABM3 checkpoint Frozen Spins payload does not match plan"
                    .to_string(),
            })
        }
    };

    for (state, magnetization) in states.iter_mut().zip(checkpoint.magnetization.iter()) {
        state
            .restore_exact_checkpoint(magnetization.clone(), checkpoint.time_seconds)
            .map_err(|error| RunError {
                message: format!("restoring multilayer ABM3 magnetization: {error}"),
            })?;
    }
    Ok((
        frozen,
        MultilayerAbm3History {
            rhs_history: checkpoint.rhs_history,
            rhs_times_seconds: checkpoint.rhs_times_seconds,
            startup_steps: checkpoint.startup_steps,
            last_dt: checkpoint.last_dt,
            history_resets: checkpoint.history_resets,
        },
        checkpoint.step,
    ))
}

fn llg_rhs_multilayer(
    contexts: &[LayerContext],
    magnetizations: &[Vec<[f64; 3]>],
    demag_runtime: Option<&MultilayerDemagRuntime>,
) -> Result<Vec<Vec<[f64; 3]>>, RunError> {
    llg_rhs_multilayer_with_extra_and_mtj(contexts, magnetizations, demag_runtime, None, None)
}

fn llg_rhs_multilayer_with_extra_and_mtj(
    contexts: &[LayerContext],
    magnetizations: &[Vec<[f64; 3]>],
    demag_runtime: Option<&MultilayerDemagRuntime>,
    extra_layer_fields: Option<&[Vec<[f64; 3]>]>,
    mtj_coupling: Option<&super::multilayer_mtj_driver::MtjStageCoupling>,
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
    let mut layer_demag = compute_demag_fields(contexts, &states, demag_runtime)?;
    let layer_m_refs = states
        .iter()
        .map(ExchangeLlgState::magnetization)
        .collect::<Vec<_>>();
    let mtj_acc = accumulate_multilayer_mtj_for_contexts_with_vcma(
        contexts,
        &layer_m_refs,
        mtj_coupling.map(|c| c.vcma_modulations.as_slice()),
    );
    let mut rhs_layers = Vec::with_capacity(contexts.len());
    for (index, context) in contexts.iter().enumerate() {
        let state = &states[index];
        let mut local_effective =
            context
                .problem
                .observable_effective_field(state)
                .map_err(|error| RunError {
                    message: format!(
                        "local effective field for magnet '{}': {}",
                        context.magnet_name, error
                    ),
                })?;
        context.problem.thermal_field_add_into(&mut local_effective);
        let mut local_demag = layer_demag.remove(0);
        zero_outside_active(&mut local_demag, context.problem.active_mask.as_deref());
        let local_oersted = mtj_coupling
            .and_then(|c| c.oersted_fields.as_ref())
            .and_then(|layers| layers.get(index));
        for cell in 0..local_effective.len() {
            local_effective[cell] = add(local_effective[cell], local_demag[cell]);
            if let Some(extra) = extra_layer_fields.and_then(|layers| layers.get(index)) {
                local_effective[cell] = add(local_effective[cell], extra[cell]);
            }
            if let Some(ref mtj) = mtj_acc {
                local_effective[cell] = add(local_effective[cell], mtj.fields[index][cell]);
            }
            if let Some(h_oe) = local_oersted {
                local_effective[cell] = add(local_effective[cell], h_oe[cell]);
            }
        }
        zero_outside_active(&mut local_effective, context.problem.active_mask.as_deref());
        let mut rhs = llg_rhs_for_layer(context, state.magnetization(), &local_effective);
        if let Some(coupling) = mtj_coupling {
            if let Some(layer_tg) = coupling.stt_gilbert_sources.get(index) {
                add_stt_gilbert_sources_to_rhs(context, state.magnetization(), layer_tg, &mut rhs);
                zero_outside_active(&mut rhs, context.problem.active_mask.as_deref());
            }
        }
        rhs_layers.push(rhs);
    }
    Ok(rhs_layers)
}

fn add_stt_gilbert_sources_to_rhs(
    context: &LayerContext,
    magnetization: &[[f64; 3]],
    t_g_layer: &[[f64; 3]],
    rhs: &mut [[f64; 3]],
) {
    for (cell, ((m, tg), out)) in magnetization
        .iter()
        .zip(t_g_layer.iter())
        .zip(rhs.iter_mut())
        .enumerate()
    {
        if tg[0] == 0.0 && tg[1] == 0.0 && tg[2] == 0.0 {
            continue;
        }
        let converted = fullmag_engine::multilayer_mtj_transport::apply_single_gilbert_conversion(
            *m,
            *tg,
            context.problem.alpha_at(cell),
        );
        out[0] += converted[0];
        out[1] += converted[1];
        out[2] += converted[2];
    }
}

fn compute_demag_fields(
    contexts: &[LayerContext],
    states: &[ExchangeLlgState],
    demag_runtime: Option<&MultilayerDemagRuntime>,
) -> Result<Vec<Vec<[f64; 3]>>, RunError> {
    let mut zero = contexts
        .iter()
        .map(|context| zero_vectors(context.problem.grid.cell_count()))
        .collect::<Vec<_>>();
    let Some(runtime) = demag_runtime else {
        return Ok(zero);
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
            ms_field: context.problem.ms_field.clone(),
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
    runtime
        .compute_demag_fields_checked(&mut layers)
        .map_err(|error| RunError {
            message: format!("CPU multilayer demag runtime: {error}"),
        })?;
    for (index, layer) in layers.into_iter().enumerate() {
        zero[index] = layer.h_demag;
    }
    Ok(zero)
}

fn current_time(states: &[ExchangeLlgState]) -> f64 {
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

fn llg_rhs_for_layer(
    context: &LayerContext,
    magnetization: &[[f64; 3]],
    field: &[[f64; 3]],
) -> Vec<[f64; 3]> {
    magnetization
        .iter()
        .zip(field.iter())
        .enumerate()
        .map(|(cell, (m, h))| {
            llg_rhs_from_field(
                *m,
                *h,
                context.problem.alpha_at(cell),
                context.problem.dynamics.gyromagnetic_ratio,
                context.problem.dynamics.precession_enabled,
            )
        })
        .collect()
}

fn compute_torque_field_for_layer(
    magnetization: &[[f64; 3]],
    effective_field: &[[f64; 3]],
    problem: &ExchangeLlgProblem,
    precession_enabled: bool,
) -> Vec<[f64; 3]> {
    magnetization
        .iter()
        .zip(effective_field.iter())
        .enumerate()
        .map(|(cell, (m, h))| {
            let damping = problem.alpha_at(cell);
            let b = [MU0 * h[0], MU0 * h[1], MU0 * h[2]];
            let mx_b = cross(*m, b);
            let mx_mx_b = cross(*m, mx_b);
            if precession_enabled {
                scale(
                    add(mx_b, scale(mx_mx_b, damping)),
                    -1.0 / (1.0 + damping * damping),
                )
            } else {
                scale(mx_mx_b, -1.0)
            }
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

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(v: [f64; 3], factor: f64) -> [f64; 3] {
    [v[0] * factor, v[1] * factor, v[2] * factor]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(v: [f64; 3]) -> f64 {
    dot(v, v).sqrt()
}

fn max_norm(values: &[[f64; 3]]) -> f64 {
    values.iter().map(|value| norm(*value)).fold(0.0, f64::max)
}

fn restore_frozen_reference_by_layer_offsets(
    frozen: &fullmag_engine::FrozenSpinsState,
    layers: &mut [Vec<[f64; 3]>],
) -> Result<(), RunError> {
    let total_len = layers.iter().map(Vec::len).sum::<usize>();
    if total_len != frozen.len() {
        return Err(RunError {
            message: format!(
                "frozen_spins_multilayer_state_size_mismatch: flattened layer length {} differs from frozen state length {}",
                total_len,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LivePreviewRequest;
    use fullmag_ir::{
        AxisBoundary, ExchangeBoundaryCondition, FdmDemagPeriodicityIR, FdmLayerPlanIR,
        FdmMaterialIR, FdmPeriodicityIR, RelaxationControlIR, ResolvedFrozenSpinsPlanIR,
        SelectionAuthoredFingerprintIR, SelectionCertificateIR,
        RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION, SELECTION_CERTIFICATE_SCHEMA_VERSION,
    };
    use sha2::Digest;

    fn frozen_spins_state(
        mask: Vec<bool>,
        reference: &[[f64; 3]],
    ) -> fullmag_engine::FrozenSpinsState {
        let plan = frozen_spins_plan(mask);
        fullmag_engine::FrozenSpinsState::capture_at_activation(&plan, None, reference)
            .expect("valid multilayer frozen-spin fixture")
    }

    fn frozen_spins_plan(mask: Vec<bool>) -> ResolvedFrozenSpinsPlanIR {
        let frozen_dof_count = mask.iter().filter(|frozen| **frozen).count() as u64;
        let active_dof_count = mask.len() as u64;
        let free_dof_count = active_dof_count - frozen_dof_count;
        let mut mask_hash = sha2::Sha256::new();
        mask_hash.update((mask.len() as u64).to_le_bytes());
        mask_hash.update(mask.iter().copied().map(u8::from).collect::<Vec<_>>());
        let mask_sha256 = format!("{:x}", mask_hash.finalize());
        ResolvedFrozenSpinsPlanIR {
            schema_version: RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION.to_string(),
            constraint_ids: vec!["multilayer-test".to_string()],
            frozen_mask: mask,
            active_dof_count,
            frozen_dof_count,
            free_dof_count,
            mask_sha256: mask_sha256.clone(),
            grid_or_mesh_fingerprint: "multilayer-test-grid".to_string(),
            source_state_revision: Some(1),
            all_active_dofs_frozen: active_dof_count > 0 && free_dof_count == 0,
            certificate: SelectionCertificateIR {
                schema_version: SELECTION_CERTIFICATE_SCHEMA_VERSION.to_string(),
                evaluator_id: "selection.fdm_cell_center.v1".to_string(),
                constraint_ids: vec!["multilayer-test".to_string()],
                authored_fingerprints: vec![SelectionAuthoredFingerprintIR {
                    constraint_id: "multilayer-test".to_string(),
                    selector_sha256: "b".repeat(64),
                }],
                raw_candidate_dof_count: frozen_dof_count,
                inactive_candidate_dof_count: 0,
                active_dof_count,
                frozen_dof_count,
                free_dof_count,
                bounds_m: None,
                grid_or_mesh_fingerprint: "multilayer-test-grid".to_string(),
                source_state_revision: Some(1),
                mask_sha256,
                resolved_reference_sha256: "c".repeat(64),
                warnings: Vec::new(),
            },
        }
    }

    fn make_plan(enable_demag: bool) -> FdmMultilayerPlanIR {
        let layers = vec![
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
        ];
        let mut plan = FdmMultilayerPlanIR {
            mode: "two_d_stack".to_string(),
            common_cells: [4, 4, 1],
            requested_common_cell_size: None,
            grid_certificate: None,
            resolved_periodic_images: None,
            layers,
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
            precision: ExecutionPrecision::Double,
            precision_policy: fullmag_ir::FdmPrecisionPolicyIR::default(),
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            periodicity: None,
            integrator: IntegratorChoice::Heun,
            fixed_timestep: Some(1e-13),
            field_refresh: None,
            relaxation: Some(RelaxationControlIR {
                algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-4),
                    energy_tolerance_j: None,
                    max_steps: Some(10),
                    max_relaxation_time_s: None,
                },
            }),
            interlayer_couplings: Vec::new(),
            exchange_bias_interfaces: Vec::new(),
            interfacial_anisotropies: Vec::new(),
            mtj_transport: None,
            mtj_circuit: None,
            tier2_spin_transport: None,
            planner_summary: fullmag_ir::FdmMultilayerSummaryIR {
                requested_strategy: "multilayer_convolution".to_string(),
                selected_strategy: "multilayer_convolution".to_string(),
                requested_mode: "two_d_stack".to_string(),
                resolved_mode: "two_d_stack".to_string(),
                eligibility: "eligible".to_string(),
                estimated_pair_kernels: 4,
                estimated_unique_kernels: 3,
                estimated_kernel_bytes: 0,
                warnings: Vec::new(),
            },
            elastodynamics: None,
            voronoi_realizations: Vec::new(),
            temperature: None,
            thermal_seed_config: None,
        };
        let topology_tokens = fullmag_ir::fdm_multilayer_topology_tokens(&plan.mode, &plan.layers);
        plan.grid_certificate = Some(
            fullmag_ir::FdmGridCertificateIR::new_with_topology_tokens(
                [-4e-9, -4e-9, 0.0],
                [4, 4, 1],
                [2e-9, 2e-9, 1e-9],
                16,
                16 * fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
                None,
                &topology_tokens,
            )
            .expect("test certificate should be valid"),
        );
        let estimate = fullmag_plan::resolve_multilayer_kernel_memory(
            &plan.mode,
            plan.common_cells,
            &plan.layers,
            plan.precision,
            plan.enable_demag,
            fullmag_fdm_demag::KernelAdmissionModel::CpuFp64Catalog,
        )
        .expect("test CPU catalog estimate");
        plan.planner_summary.estimated_pair_kernels = estimate.catalog.pair_bindings.len() as u32;
        plan.planner_summary.estimated_unique_kernels = estimate.catalog.keys.len() as u32;
        plan.planner_summary.estimated_kernel_bytes = estimate.accounting.admission_bytes;
        plan
    }

    fn make_projected_bb_aligned_embedding_plan() -> FdmMultilayerPlanIR {
        let mut plan = make_plan(true);
        plan.mode = "three_d".to_string();
        plan.common_cells = [4, 4, 4];
        plan.planner_summary.requested_mode = "three_d".to_string();
        plan.planner_summary.resolved_mode = "three_d".to_string();
        plan.relaxation.as_mut().unwrap().algorithm =
            RelaxationAlgorithmIR::ProjectedGradientBb;
        for layer in &mut plan.layers {
            layer.native_grid = [4, 4, 2];
            let direction = layer.initial_magnetization[0];
            layer.initial_magnetization.resize(32, direction);
            layer.convolution_grid = [4, 4, 4];
            layer.convolution_cell_size = layer.native_cell_size;
            layer.convolution_origin = layer.native_origin;
            layer.transfer_kind = "push_pull".to_string();
        }
        plan
    }

    fn one_cell_magnetization_observables(magnetization: [f64; 3]) -> StateObservables {
        StateObservables {
            magnetization: vec![magnetization],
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
            exchange_energy: 0.0,
            demag_energy: 0.0,
            external_energy: 0.0,
            drive_energy: 0.0,
            anisotropy_energy: 0.0,
            dmi_energy: 0.0,
            rotated_dmi_energy: 0.0,
            total_energy: 0.0,
            max_dm_dt: 0.0,
            max_rhs_all_norm_per_s: 0.0,
            max_h_eff: 0.0,
            max_h_demag: 0.0,
            max_torque_Apm: 0.0,
            max_torque_all_Apm: 0.0,
            per_object_scalars: std::collections::HashMap::new(),
        }
    }

    #[test]
    fn multilayer_projected_bb_accepts_centered_aligned_native_embedding() {
        let plan = make_projected_bb_aligned_embedding_plan();

        assert!(fullmag_plan::fdm_multilayer_projected_bb_error(&plan).is_none());
        validate_multilayer_bb_scope(&plan)
            .expect("CPU PG-BB should honor the planner's aligned embedding contract");
    }

    #[test]
    fn multilayer_bb_field_outputs_deduplicate_by_name_and_accepted_step() {
        let initial = one_cell_magnetization_observables([1.0, 0.0, 0.0]);
        let terminal = one_cell_magnetization_observables([0.0, 1.0, 0.0]);
        let mut schedules = vec![crate::schedules::OutputSchedule {
            name: "m".to_string(),
            every_seconds: 1.0,
            next_time: 0.0,
            last_sampled_time: None,
        }];
        let mut sampled_steps = BTreeMap::<String, u64>::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance::default());

        // The timed field schedule captures the initial accepted state at t=0.
        record_multilayer_bb_due_fields(
            &initial,
            0,
            0.0,
            0.0,
            &mut schedules,
            &mut sampled_steps,
            &mut artifacts,
        )
        .expect("initial scheduled field");
        record_multilayer_bb_autosave_fields(
            &["m".to_string()],
            &initial,
            0,
            0.0,
            0.0,
            &mut sampled_steps,
            &mut artifacts,
        )
        .expect("same-step autosave should deduplicate with the schedule");

        // BB keeps physical time fixed. A later accepted-step autosave must
        // still capture its changed state instead of matching the old t=0 row.
        record_multilayer_bb_due_fields(
            &terminal,
            1,
            0.0,
            0.0,
            &mut schedules,
            &mut sampled_steps,
            &mut artifacts,
        )
        .expect("no later timed field is due");
        record_multilayer_bb_autosave_fields(
            &["m".to_string()],
            &terminal,
            1,
            0.0,
            0.0,
            &mut sampled_steps,
            &mut artifacts,
        )
        .expect("changed accepted-step field should be saved");

        assert!(field_was_sampled_at_step("m", 1, &sampled_steps));
        record_multilayer_bb_terminal_fields(
            &terminal,
            1,
            0.0,
            0.0,
            &mut schedules,
            &mut sampled_steps,
            &mut artifacts,
        )
        .expect("terminal fields should deduplicate against the same accepted step");
        let (snapshots, snapshot_count, _) = artifacts.finish();
        assert_eq!(snapshot_count, 2);
        assert_eq!(snapshots.len(), 2);
        assert_eq!(snapshots[0].step, 0);
        assert_eq!(snapshots[0].values, vec![1.0, 0.0, 0.0]);
        assert_eq!(snapshots[1].step, 1);
        assert_eq!(snapshots[1].values, vec![0.0, 1.0, 0.0]);
    }

    #[test]
    fn frozen_spins_multilayer_restore_uses_flattened_unequal_layer_offsets() {
        let reference = vec![
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [-1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
        ];
        let frozen = frozen_spins_state(vec![false, true, true, false, true], &reference);
        let moved = [0.0, 0.0, -1.0];
        let mut layers = vec![vec![moved; 2], vec![moved; 3]];

        restore_frozen_reference_by_layer_offsets(&frozen, &mut layers)
            .expect("unequal layer layout should map to the flattened frozen carrier");

        assert_eq!(layers[0], vec![moved, reference[1]]);
        assert_eq!(layers[1], vec![reference[2], moved, reference[4]]);
    }

    #[test]
    fn multilayer_frozen_spins_are_hard_restored_through_rk_stages() {
        let mut plan = make_plan(false);
        plan.enable_exchange = false;
        plan.external_field = Some([0.0, 0.0, 2.0e5]);
        plan.relaxation = None;
        let mut mask = vec![false; 32];
        mask[0] = true;
        mask[20] = true;
        plan.frozen_spins = Some(frozen_spins_plan(mask));
        let reference0 = plan.layers[0].initial_magnetization[0].map(f64::to_bits);
        let reference20 = plan.layers[1].initial_magnetization[4].map(f64::to_bits);

        let executed = execute_reference_fdm_multilayer(&plan, 2.0e-13, &[], None, None)
            .expect("multilayer Frozen Spins execution");
        assert_eq!(
            executed.result.final_magnetization[0].map(f64::to_bits),
            reference0
        );
        assert_eq!(
            executed.result.final_magnetization[20].map(f64::to_bits),
            reference20
        );
        assert_ne!(
            executed.result.final_magnetization[1].map(f64::to_bits),
            plan.layers[0].initial_magnetization[1].map(f64::to_bits),
            "an unfrozen site must remain dynamically active"
        );
    }

    #[test]
    fn multilayer_all_frozen_mask_covers_every_layer_without_state_drift() {
        let mut plan = make_plan(false);
        plan.enable_exchange = false;
        plan.external_field = Some([0.0, 0.0, 2.0e5]);
        plan.relaxation = None;
        plan.frozen_spins = Some(frozen_spins_plan(vec![true; 32]));
        let initial = flatten_layers(
            &plan
                .layers
                .iter()
                .map(|layer| layer.initial_magnetization.clone())
                .collect::<Vec<_>>(),
        );
        let until = 3.0 * plan.fixed_timestep.expect("fixed timestep");

        let executed = execute_reference_fdm_multilayer(&plan, until, &[], None, None)
            .expect("all-frozen multilayer time evolution");

        assert_eq!(
            executed
                .result
                .final_magnetization
                .iter()
                .map(|value| value.map(f64::to_bits))
                .collect::<Vec<_>>(),
            initial
                .iter()
                .map(|value| value.map(f64::to_bits))
                .collect::<Vec<_>>(),
            "every frozen layer must remain bitwise constant"
        );
        assert_eq!(
            executed.result.steps.last().map(|step| step.time),
            Some(until),
            "all-frozen dynamics must still advance the observation clock"
        );
    }

    #[test]
    fn multilayer_all_frozen_materializes_scalar_and_field_schedule_without_steps() {
        let mut plan = make_plan(false);
        plan.enable_exchange = false;
        plan.external_field = Some([0.0, 0.0, 2.0e5]);
        plan.relaxation = None;
        plan.frozen_spins = Some(frozen_spins_plan(vec![true; 32]));
        let dt = plan.fixed_timestep.expect("fixed timestep");
        let until = 3.0 * dt;
        let outputs = vec![
            OutputIR::Scalar {
                name: "time".to_string(),
                every_seconds: dt,
            },
            OutputIR::Field {
                name: "m".to_string(),
                every_seconds: dt,
            },
        ];

        let executed = execute_reference_fdm_multilayer(&plan, until, &outputs, None, None)
            .expect("all-frozen scheduled multilayer evolution");

        assert_eq!(
            executed
                .result
                .steps
                .iter()
                .map(|step| step.time)
                .collect::<Vec<_>>(),
            vec![0.0, dt, 2.0 * dt, until]
        );
        assert_eq!(executed.field_snapshots.len(), 4);
        assert!(executed
            .field_snapshots
            .iter()
            .all(|snapshot| snapshot.name == "m" && snapshot.values.len() == 96));
        assert_eq!(
            executed
                .field_snapshots
                .iter()
                .map(|snapshot| snapshot.time)
                .collect::<Vec<_>>(),
            vec![0.0, dt, 2.0 * dt, until]
        );
    }

    #[test]
    fn multilayer_all_frozen_relaxation_completes_without_solver_steps() {
        let mut plan = make_plan(false);
        plan.enable_exchange = false;
        plan.external_field = Some([0.0, 0.0, 2.0e5]);
        plan.frozen_spins = Some(frozen_spins_plan(vec![true; 32]));
        let initial = flatten_layers(
            &plan
                .layers
                .iter()
                .map(|layer| layer.initial_magnetization.clone())
                .collect::<Vec<_>>(),
        );

        let executed = execute_reference_fdm_multilayer(&plan, 1.0e-12, &[], None, None)
            .expect("all-frozen multilayer relaxation");

        assert_eq!(
            executed
                .result
                .final_magnetization
                .iter()
                .map(|value| value.map(f64::to_bits))
                .collect::<Vec<_>>(),
            initial
                .iter()
                .map(|value| value.map(f64::to_bits))
                .collect::<Vec<_>>()
        );
        assert_eq!(executed.result.steps.len(), 1);
        assert_eq!(
            executed
                .result
                .completion
                .as_ref()
                .and_then(|completion| completion.metric_name.as_deref()),
            Some("all_active_dofs_frozen_relaxation")
        );
    }

    #[test]
    fn multilayer_no_mask_parity_matches_explicit_all_free_mask() {
        let mut unconstrained = make_plan(false);
        unconstrained.enable_exchange = false;
        unconstrained.external_field = Some([0.0, 0.0, 2.0e5]);
        unconstrained.relaxation = None;
        let mut explicit_all_free = unconstrained.clone();
        explicit_all_free.frozen_spins = Some(frozen_spins_plan(vec![false; 32]));
        let until = 3.0 * unconstrained.fixed_timestep.expect("fixed timestep");

        let baseline = execute_reference_fdm_multilayer(&unconstrained, until, &[], None, None)
            .expect("unconstrained multilayer run");
        let masked = execute_reference_fdm_multilayer(&explicit_all_free, until, &[], None, None)
            .expect("explicit all-free multilayer run");

        assert_eq!(
            masked
                .result
                .final_magnetization
                .iter()
                .map(|value| value.map(f64::to_bits))
                .collect::<Vec<_>>(),
            baseline
                .result
                .final_magnetization
                .iter()
                .map(|value| value.map(f64::to_bits))
                .collect::<Vec<_>>(),
            "an explicit all-free Frozen Spins plan must preserve no-mask parity"
        );
        assert_eq!(
            masked.result.steps.last().map(|step| step.time),
            baseline.result.steps.last().map(|step| step.time)
        );
    }

    #[test]
    fn multilayer_abm3_frozen_spins_checkpoint_resume_matches_uninterrupted_run() {
        let mut plan = make_plan(false);
        plan.enable_exchange = false;
        plan.external_field = Some([0.0, 0.0, 2.0e5]);
        plan.relaxation = None;
        plan.integrator = IntegratorChoice::Abm3;
        let mut mask = vec![false; 32];
        mask[0] = true;
        mask[20] = true;
        plan.frozen_spins = Some(frozen_spins_plan(mask));

        let dt = plan.fixed_timestep.expect("test plan has a fixed timestep");
        let until = 6.0 * dt;
        let uninterrupted = execute_reference_fdm_multilayer(&plan, until, &[], None, None)
            .expect("uninterrupted multilayer ABM3 run");
        let seed = execute_reference_fdm_multilayer(&plan, 3.0 * dt, &[], None, None)
            .expect("multilayer ABM3 checkpoint seed run");
        let checkpoint_artifact = seed
            .auxiliary_artifacts
            .iter()
            .find(|artifact| {
                artifact.relative_path == "solver/fdm_cpu_multilayer_abm3_checkpoint.v1.json"
            })
            .expect("multilayer ABM3 run must emit a durable checkpoint");
        let checkpoint: serde_json::Value = serde_json::from_slice(&checkpoint_artifact.bytes)
            .expect("multilayer ABM3 checkpoint JSON");
        assert_eq!(
            checkpoint["schema"], MULTILAYER_ABM3_CHECKPOINT_SCHEMA,
            "checkpoint schema must be explicit"
        );
        assert_eq!(checkpoint["startup_steps"], 3);
        assert_eq!(checkpoint["rhs_history"].as_array().unwrap().len(), 3);
        assert_eq!(checkpoint["frozen_activation_epoch"], 1);

        let resumed = execute_reference_fdm_multilayer_with_checkpoint(
            &plan,
            until,
            &[],
            None,
            None,
            Some(checkpoint),
        )
        .expect("resumed multilayer ABM3 run");
        assert_eq!(
            resumed
                .result
                .final_magnetization
                .iter()
                .map(|value| value.map(f64::to_bits))
                .collect::<Vec<_>>(),
            uninterrupted
                .result
                .final_magnetization
                .iter()
                .map(|value| value.map(f64::to_bits))
                .collect::<Vec<_>>(),
            "ABM3 free and frozen state must continue bitwise after resume"
        );
        assert_eq!(
            resumed.result.steps.last().map(|step| step.time),
            uninterrupted.result.steps.last().map(|step| step.time)
        );
        assert_ne!(
            resumed.result.final_magnetization[1].map(f64::to_bits),
            plan.layers[0].initial_magnetization[1].map(f64::to_bits),
            "free multilayer spin must remain mobile through ABM3"
        );
    }

    #[test]
    fn multilayer_frozen_layer_remains_in_demag_influence_on_free_layer() {
        let mut plan = make_plan(true);
        plan.enable_exchange = false;
        plan.external_field = None;
        plan.relaxation = None;
        let mask = (0..32).map(|index| index < 16).collect::<Vec<_>>();
        let reference = flatten_layers(
            &plan
                .layers
                .iter()
                .map(|layer| layer.initial_magnetization.clone())
                .collect::<Vec<_>>(),
        );
        let frozen = frozen_spins_state(mask.clone(), &reference);
        let (contexts, states) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("multilayer demag contexts should build");
        let runtime = build_multilayer_demag_runtime(&plan).expect("demag runtime should build");
        let baseline = states
            .iter()
            .map(|state| state.magnetization().to_vec())
            .collect::<Vec<_>>();
        let baseline_rhs =
            masked_multilayer_rhs(&contexts, &baseline, Some(&runtime), Some(&frozen))
                .expect("baseline frozen demag RHS");

        let mut changed = baseline.clone();
        changed[0].fill([0.0, 0.0, 1.0]);
        let changed_reference = flatten_layers(&changed);
        let changed_frozen = frozen_spins_state(mask, &changed_reference);
        let changed_rhs =
            masked_multilayer_rhs(&contexts, &changed, Some(&runtime), Some(&changed_frozen))
                .expect("changed frozen demag RHS");
        assert!(
            baseline_rhs[1]
                .iter()
                .zip(&changed_rhs[1])
                .any(|(before, after)| before
                    .iter()
                    .zip(after)
                    .any(|(before, after)| (before - after).abs() > 1e-20)),
            "changing the frozen layer must change the free layer demag RHS"
        );
    }

    #[test]
    fn multilayer_snapshot_exposes_frozen_spins_on_the_native_layer_carrier() {
        let mut plan = make_plan(false);
        let mask = (0..32).map(|index| index % 3 == 0).collect::<Vec<_>>();
        plan.frozen_spins = Some(frozen_spins_plan(mask.clone()));
        let preview = snapshot_preview(
            &plan,
            &LivePreviewRequest {
                quantity: "frozen_spins".to_string(),
                ..LivePreviewRequest::default()
            },
        )
        .expect("multilayer Frozen Spins snapshot");

        assert_eq!(preview.spatial_kind, "fdm_multilayer");
        assert_eq!(preview.preview_grid, [32, 1, 1]);
        assert_eq!(
            preview.vector_field_values,
            mask.into_iter()
                .map(|value| if value { 1.0 } else { 0.0 })
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn multilayer_contexts_preserve_spatial_material_fields() {
        let mut plan = make_plan(false);
        plan.layers[0].material.ms_field = Some((0..16).map(|i| 700e3 + i as f64 * 10e3).collect());
        plan.layers[0].material.a_field =
            Some((0..16).map(|i| 11e-12 + i as f64 * 1e-12).collect());
        plan.layers[0].material.alpha_field =
            Some((0..16).map(|i| 0.01 + i as f64 * 0.01).collect());
        plan.layers[1].material.ms_field = Some((0..16).map(|i| 800e3 + i as f64 * 20e3).collect());
        plan.layers[1].material.a_field =
            Some((0..16).map(|i| 13e-12 + i as f64 * 2e-12).collect());
        plan.layers[1].material.alpha_field =
            Some((0..16).map(|i| 0.03 + i as f64 * 0.01).collect());

        let (contexts, _) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("native per-layer material fields should construct contexts");

        assert_eq!(contexts[0].problem.ms_at(0), 700e3);
        assert_eq!(contexts[0].problem.ms_at(1), 710e3);
        assert_eq!(contexts[0].problem.a_at(0), 11e-12);
        assert_eq!(contexts[0].problem.a_at(1), 12e-12);
        assert_eq!(contexts[0].problem.alpha_at(0), 0.01);
        assert_eq!(contexts[0].problem.alpha_at(1), 0.02);
        assert_eq!(contexts[1].problem.ms_at(0), 800e3);
        assert_eq!(contexts[1].problem.ms_at(1), 820e3);
        assert_eq!(contexts[1].problem.a_at(0), 13e-12);
        assert_eq!(contexts[1].problem.a_at(1), 15e-12);
        assert_eq!(contexts[1].problem.alpha_at(0), 0.03);
        assert_eq!(contexts[1].problem.alpha_at(1), 0.04);
    }

    #[test]
    fn multilayer_rhs_uses_cellwise_alpha() {
        let mut plan = make_plan(false);
        plan.layers[0].material.alpha_field = Some(
            (0..16)
                .map(|index| if index == 0 { 0.01 } else { 0.40 })
                .collect(),
        );
        let (contexts, _) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("native alpha field should construct context");
        let magnetization = vec![[1.0, 0.0, 0.0]; 16];
        let field = vec![[0.0, 1.0, 0.0]; 16];

        let rhs = llg_rhs_for_layer(&contexts[0], &magnetization, &field);

        assert_eq!(
            rhs[0],
            llg_rhs_from_field(
                magnetization[0],
                field[0],
                0.01,
                contexts[0].problem.dynamics.gyromagnetic_ratio,
                contexts[0].problem.dynamics.precession_enabled,
            )
        );
        assert_eq!(
            rhs[1],
            llg_rhs_from_field(
                magnetization[1],
                field[1],
                0.40,
                contexts[0].problem.dynamics.gyromagnetic_ratio,
                contexts[0].problem.dynamics.precession_enabled,
            )
        );
        assert_ne!(rhs[0], rhs[1]);

        let torque = compute_torque_field_for_layer(
            &magnetization,
            &field,
            &contexts[0].problem,
            contexts[0].problem.dynamics.precession_enabled,
        );
        assert_ne!(torque[0], torque[1]);
    }

    #[test]
    fn multilayer_observables_weight_demag_external_energy_and_moment_by_ms() {
        let mut plan = make_plan(true);
        plan.external_field = Some([0.0, 2.0e4, 0.0]);
        plan.layers[0].material.ms_field = Some(
            (0..16)
                .map(|cell| if cell % 2 == 0 { 500e3 } else { 1_000e3 })
                .collect(),
        );
        let (contexts, states) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("native Ms field should construct contexts");
        let runtime = build_multilayer_demag_runtime(&plan).expect("demag runtime should build");
        let observables = observe_multilayer(&contexts, &states, Some(&runtime))
            .expect("observables should use native Ms");
        let first = &contexts[0];
        let first_cells = first.problem.grid.cell_count();
        let first_state = &states[0];
        let cell_volume = first.problem.cell_size.volume();
        let expected_demag = first_state
            .magnetization()
            .iter()
            .zip(observables.demag_field[..first_cells].iter())
            .enumerate()
            .map(|(cell, (m, h))| {
                -0.5 * MU0 * first.problem.ms_at(cell) * dot(*m, *h) * cell_volume
            })
            .sum::<f64>();
        let expected_external = first_state
            .magnetization()
            .iter()
            .zip(observables.external_field[..first_cells].iter())
            .enumerate()
            .map(|(cell, (m, h))| -MU0 * first.problem.ms_at(cell) * dot(*m, *h) * cell_volume)
            .sum::<f64>();
        let expected_weight = (0..first_cells)
            .map(|cell| first.problem.ms_at(cell) * cell_volume)
            .sum::<f64>();
        let scalars = &observables.per_object_scalars[&first.magnet_name];

        assert!((scalars["e_demag"] - expected_demag).abs() < 1e-20);
        assert!((scalars["e_ext"] - expected_external).abs() < 1e-20);
        assert!((scalars["m_weight"] - expected_weight).abs() < 1e-30);
        let scalar_average_weight =
            first_cells as f64 * cell_volume * first.problem.material.saturation_magnetisation;
        assert!((scalars["m_weight"] - scalar_average_weight).abs() > 1e-30);
    }

    #[test]
    fn multilayer_final_step_stats_use_ms_weighted_object_means() {
        let mut plan = make_plan(false);
        plan.enable_exchange = false;
        plan.relaxation = None;
        plan.layers[0].initial_magnetization = (0..16)
            .map(|cell| {
                if cell < 8 {
                    [1.0, 0.0, 0.0]
                } else {
                    [0.0, 1.0, 0.0]
                }
            })
            .collect();
        plan.layers[0].material.ms_field = Some(
            (0..16)
                .map(|cell| if cell < 8 { 100e3 } else { 300e3 })
                .collect(),
        );
        plan.layers[1].initial_magnetization = vec![[0.0, 0.0, 1.0]; 16];
        plan.layers[1].material.ms_field = Some(vec![200e3; 16]);

        let executed = execute_reference_fdm_multilayer(&plan, 1e-13, &[], None, None)
            .expect("heterogeneous Ms multilayer run should execute");
        let final_stats = executed
            .result
            .steps
            .last()
            .expect("final StepStats should be published");
        let free = &final_stats.per_object_scalars["free"];

        assert!((free["mx"] - 0.25).abs() < 1e-12);
        assert!((free["my"] - 0.75).abs() < 1e-12);
        assert!(free["mz"].abs() < 1e-12);
        assert!((final_stats.mx - 0.125).abs() < 1e-12);
        assert!((final_stats.my - 0.375).abs() < 1e-12);
        assert!((final_stats.mz - 0.5).abs() < 1e-12);
    }

    #[test]
    fn direct_cpu_multilayer_entry_requires_fixed_timestep_for_every_integrator() {
        for integrator in [
            IntegratorChoice::Heun,
            IntegratorChoice::Rk4,
            IntegratorChoice::Rk23,
            IntegratorChoice::Rk45,
            IntegratorChoice::Abm3,
        ] {
            let mut plan = make_plan(false);
            plan.integrator = integrator;
            plan.fixed_timestep = None;
            let error =
                execute_reference_fdm_multilayer(&plan, 1e-13, &[], None, None).unwrap_err();
            assert!(
                error.message.contains("explicit fixed_timestep"),
                "{integrator:?} must fail closed without fixed_timestep"
            );
        }
    }

    fn coupled_clock_multilayer_plan(dt: f64) -> FdmMultilayerPlanIR {
        let mut plan = make_plan(false);
        plan.fixed_timestep = Some(dt);
        plan.relaxation = None;
        plan.external_field = Some([0.0, 0.0, 1e5]);
        let mut mechanics = crate::fdm::cpu::reference::coupled_clock_tests::coupled_test_elastodynamics();
        mechanics.layout = fullmag_ir::FdmMechanicalLayoutIR::Virieux3d;
        mechanics.mech_grid.cells = [4, 4, 4];
        mechanics.mech_origin_m = plan.layers[0].native_origin;
        mechanics.mech_cell_m = plan.layers[0].native_cell_size;
        mechanics.material_id_mask = [vec![1; 16], vec![2; 32], vec![3; 16]].concat();
        let base = mechanics.materials_voigt_lab[0].clone();
        mechanics.materials_voigt_lab = ["free", "spacer", "ref"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                let mut material = base.clone();
                material.material_id = (i + 1) as u16;
                material.geometry_name = name.to_string();
                material.object_id = name.to_string();
                if name == "spacer" {
                    material.is_ferromagnet = false;
                    material.magnetostriction_law = None;
                }
                material
            })
            .collect();
        plan.elastodynamics = Some(mechanics);
        plan
    }

    #[test]
    fn coupled_fdm_frozen_magnets_do_not_skip_the_multilayer_mechanical_clock() {
        let dt = 1e-22;
        let mut plan = coupled_clock_multilayer_plan(dt);
        plan.frozen_spins = Some(frozen_spins_plan(vec![true; 32]));
        let outputs = [
            OutputIR::Field { name: "m".into(), every_seconds: 2.0 * dt },
            OutputIR::Field { name: "u".into(), every_seconds: 2.0 * dt },
        ];
        let run = execute_reference_fdm_multilayer(&plan, 2.5 * dt, &outputs, None, None)
            .expect("magnetic freezing must leave the elastic clock active");
        let last = run.result.steps.last().unwrap();
        assert_eq!((last.step, last.time), (3, 2.5 * dt));
        let m: Vec<_> = run.field_snapshots.iter().filter(|s| s.name == "m").collect();
        assert_eq!(m.len(), 3);
        assert!(m.iter().all(|sample| sample.values == m[0].values));
        let steps: Vec<_> = run.field_snapshots.iter().filter(|s| s.name == "u")
            .map(|s| s.step).collect();
        assert_eq!(steps, [0, 2, 3]);
    }

    #[test]
    fn coupled_fdm_multilayer_prescribed_strain_does_not_skip_the_periodic_field() {
        let dt = 1e-22;
        let mut plan = coupled_clock_multilayer_plan(dt);
        let mechanics = plan.elastodynamics.as_mut().unwrap();
        mechanics.mode = fullmag_ir::FdmMechanicalModeIR::PrescribedStrain;
        mechanics.loads = vec![fullmag_ir::MechanicalLoadIR::PrescribedStrain {
            strain: [2.0e-6, -1.0e-6, -1.0e-6, 0.0, 0.0, 1.0e-6],
        }];
        let outputs = [
            OutputIR::Field { name: "m".into(), every_seconds: 2.0 * dt },
            OutputIR::Field { name: "H_mel".into(), every_seconds: 2.0 * dt },
            OutputIR::Scalar { name: "E_total".into(), every_seconds: 2.0 * dt },
        ];
        let run = execute_reference_fdm_multilayer(&plan, 2.5 * dt, &outputs, None, None)
            .expect("resolve prescribed multilayer strain");
        for name in ["m", "H_mel"] {
            let steps: Vec<_> = run.field_snapshots.iter()
                .filter(|s| s.name == name).map(|s| s.step).collect();
            assert_eq!(steps, [0, 2, 3], "{name}");
        }
        let steps: Vec<_> = run.result.steps.iter().map(|s| s.step).collect();
        assert_eq!(steps, [0, 2, 3]);
    }

    #[test]
    fn coupled_fdm_multilayer_aligns_scalar_magnetic_and_mechanical_clocks() {
        let dt = 1e-22;
        let plan = coupled_clock_multilayer_plan(dt);
        let period = 2.0 * dt;
        let outputs = [
            OutputIR::Field { name: "m".into(), every_seconds: period },
            OutputIR::Field { name: "u".into(), every_seconds: period },
            OutputIR::Scalar { name: "E_total".into(), every_seconds: period },
        ];
        let executed = execute_reference_fdm_multilayer(&plan, 2.5 * dt, &outputs, None, None)
            .expect("a two-layer clock must retain the terminal partial step");
        let sampled: Vec<_> = executed.result.steps.iter().map(|s| (s.step, s.time)).collect();
        assert_eq!(sampled, [(0, 0.0), (2, 2.0 * dt), (3, 2.5 * dt)]);
        for name in ["m", "u"] {
            let frames: Vec<_> = executed.field_snapshots.iter()
                .filter(|s| s.name == name)
                .map(|s| (s.step, s.time))
                .collect();
            assert_eq!(frames, sampled);
        }
    }

    #[test]
    fn multilayer_reference_run_executes_two_layers() {
        let plan = make_plan(true);
        let executed = execute_reference_fdm_multilayer(&plan, 2e-13, &[], None, None)
            .expect("multilayer run should execute");
        assert_eq!(executed.result.status, RunStatus::Completed);
        assert_eq!(executed.result.final_magnetization.len(), 32);
        assert!(!executed.result.steps.is_empty());
        assert!(executed.result.steps.last().unwrap().e_demag.is_finite());
    }

    #[test]
    fn cpu_cold_catalog_allocation_matches_planner_unique_kernel_estimate() {
        let plan = make_plan(true);
        let estimate = fullmag_plan::resolve_multilayer_kernel_memory(
            &plan.mode,
            plan.common_cells,
            &plan.layers,
            plan.precision,
            true,
            fullmag_fdm_demag::KernelAdmissionModel::CpuFp64Catalog,
        )
        .expect("CPU catalog estimate");
        let runtime = build_multilayer_demag_runtime(&plan).expect("CPU catalog runtime");

        assert_eq!(
            (runtime.telemetry().kernel_catalog_spectrum_bytes
                + runtime.telemetry().kernel_pair_binding_bytes) as u64,
            estimate.accounting.admission_bytes
        );
        assert_eq!(
            runtime.telemetry().unique_kernel_count as u32,
            estimate.catalog.keys.len() as u32
        );
    }

    #[test]
    fn multilayer_reference_run_executes_heterogeneous_xy_native_cells() {
        let mut plan = make_plan(true);
        plan.mode = "three_d".to_string();
        plan.common_cells = [5, 5, 4];
        plan.planner_summary.requested_mode = "auto".to_string();
        plan.planner_summary.resolved_mode = "three_d".to_string();
        plan.layers[0].native_grid = [5, 5, 1];
        plan.layers[0].native_cell_size = [2e-9, 2e-9, 10e-9];
        plan.layers[0].native_origin = [-5e-9, -5e-9, 0.0];
        plan.layers[0].initial_magnetization = vec![[1.0, 0.0, 0.0]; 25];
        plan.layers[1].native_grid = [2, 2, 1];
        plan.layers[1].native_cell_size = [5e-9, 5e-9, 10e-9];
        plan.layers[1].native_origin = [-5e-9, -5e-9, 20e-9];
        plan.layers[1].initial_magnetization = vec![[0.0, 1.0, 0.0]; 4];
        for layer in &mut plan.layers {
            layer.convolution_grid = [5, 5, 4];
            layer.convolution_cell_size = [2e-9, 2e-9, 2.5e-9];
            layer.convolution_origin = [-5e-9, -5e-9, layer.native_origin[2]];
            layer.transfer_kind = "push_pull".to_string();
        }
        let topology_tokens = fullmag_ir::fdm_multilayer_topology_tokens(&plan.mode, &plan.layers);
        plan.grid_certificate = Some(
            fullmag_ir::FdmGridCertificateIR::new_with_topology_tokens(
                [-5e-9, -5e-9, 0.0],
                [5, 5, 4],
                [2e-9, 2e-9, 2.5e-9],
                100,
                100 * fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
                None,
                &topology_tokens,
            )
            .expect("heterogeneous test certificate should be valid"),
        );
        let estimate = fullmag_plan::resolve_multilayer_kernel_memory(
            &plan.mode,
            plan.common_cells,
            &plan.layers,
            plan.precision,
            plan.enable_demag,
            fullmag_fdm_demag::KernelAdmissionModel::CpuFp64Catalog,
        )
        .expect("heterogeneous CPU catalog estimate");
        plan.planner_summary.estimated_pair_kernels = estimate.catalog.pair_bindings.len() as u32;
        plan.planner_summary.estimated_unique_kernels = estimate.catalog.keys.len() as u32;
        plan.planner_summary.estimated_kernel_bytes = estimate.accounting.admission_bytes;

        let executed = execute_reference_fdm_multilayer(&plan, 1e-13, &[], None, None)
            .expect("heterogeneous 2 nm/5 nm transfer should execute");

        assert_eq!(executed.result.status, RunStatus::Completed);
        assert_eq!(executed.result.final_magnetization.len(), 29);
        assert!(executed.result.steps.last().unwrap().e_demag.is_finite());
    }

    #[test]
    fn multilayer_runtime_builds_unequal_two_d_layer_thickness_kernel() {
        let mut plan = make_plan(true);
        plan.layers[1].native_cell_size[2] = 2.0e-9;
        plan.layers[1].transfer_kind = "push_pull".to_string();
        let runtime = build_multilayer_demag_runtime(&plan)
            .expect("unequal two-dimensional source/destination thickness must be explicit");
        let legacy_common_thickness =
            compute_shifted_kernel([4, 4, 1], [2.0e-9, 2.0e-9, 1.0e-9], 3.0e-9);
        let pair = runtime
            .kernel_for_ordered_pair(0, 1)
            .expect("ordered source/destination pair must exist in the runtime catalog");
        let expected_pair = compute_shifted_kernel_pair(
            [4, 4, 1],
            [2.0e-9, 2.0e-9, 1.0e-9],
            [2.0e-9, 2.0e-9, 2.0e-9],
            [0.0, 0.0, 3.5e-9],
        )
        .expect("expected irregular pair kernel should build");
        let expected_pair = collapse_kernel_z_plane(expected_pair)
            .expect("expected irregular pair kernel should collapse");
        assert_eq!(pair.k_xx, expected_pair.k_xx);
        assert_eq!(pair.k_xy, expected_pair.k_xy);
        assert_eq!(pair.k_xz, expected_pair.k_xz);
        assert_eq!(pair.k_yy, expected_pair.k_yy);
        assert_eq!(pair.k_yz, expected_pair.k_yz);
        assert_eq!(pair.k_zz, expected_pair.k_zz);
        let max_kernel_difference = pair
            .k_xx
            .iter()
            .zip(legacy_common_thickness.k_xx.iter())
            .map(|(actual, legacy)| (actual - legacy).norm())
            .fold(0.0_f64, f64::max);
        assert!(
            max_kernel_difference > 1.0e-12,
            "unequal layer thickness must not reuse the common-thickness kernel"
        );
        let (contexts, states) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("unequal-thickness contexts should build");
        let fields = compute_demag_fields(&contexts, &states, Some(&runtime))
            .expect("unequal-thickness demag fields should compute");
        assert_eq!(fields.len(), 2);
        assert!(fields
            .iter()
            .flatten()
            .all(|value| value.iter().all(|component| component.is_finite())));
    }

    #[test]
    fn multilayer_live_preview_publishes_native_payloads_with_explicit_layout() {
        let plan = make_plan(true);
        let (contexts, states) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("test multilayer contexts should build");
        let demag = build_multilayer_demag_runtime(&plan).expect("test demag runtime should build");
        let observables = observe_multilayer(&contexts, &states, Some(&demag))
            .expect("test observables should build");
        let fields = build_multilayer_live_preview_fields(&plan, &observables, 7);

        assert_eq!(
            fields
                .iter()
                .map(|field| field.quantity.as_str())
                .collect::<Vec<_>>(),
            ["m", "H_demag"]
        );
        for field in fields {
            assert_eq!(field.spatial_kind, "fdm_multilayer");
            assert_eq!(field.preview_grid, [32, 1, 1]);
            assert_eq!(field.original_grid, [32, 1, 1]);
            assert_eq!(field.source_step, 7);
            assert_eq!(field.source_revision, 7);
            assert_eq!(field.vector_field_values.len(), 32 * 3);
        }
    }

    #[test]
    fn multilayer_snapshot_vector_fields_materializes_requested_native_payloads() {
        let plan = make_plan(true);
        let request = LivePreviewRequest {
            revision: 23,
            quantity: "m".to_string(),
            all_layers: true,
            auto_scale_enabled: false,
            max_points: 0,
            ..LivePreviewRequest::default()
        };

        let fields =
            snapshot_vector_fields(&plan, &["m", "H_ex", "H_demag", "H_eff", "H_ext"], &request)
                .expect("multilayer vector fields should materialize");

        assert_eq!(
            fields
                .iter()
                .map(|field| field.quantity.as_str())
                .collect::<Vec<_>>(),
            ["m", "H_ex", "H_demag", "H_eff"]
        );
        for field in fields {
            assert_eq!(field.config_revision, 23);
            assert_eq!(field.spatial_kind, "fdm_multilayer");
            assert_eq!(field.preview_grid, [32, 1, 1]);
            assert_eq!(field.original_grid, [32, 1, 1]);
            assert_eq!(field.vector_field_values.len(), 32 * 3);
        }
    }

    #[test]
    fn multilayer_snapshot_preview_uses_requested_quantity_and_current_plan_state() {
        let mut plan = make_plan(true);
        plan.layers[0].initial_magnetization[0] = [0.0, 0.0, 1.0];
        let request = LivePreviewRequest {
            revision: 31,
            quantity: "m".to_string(),
            all_layers: true,
            auto_scale_enabled: false,
            max_points: 0,
            ..LivePreviewRequest::default()
        };

        let field =
            snapshot_preview(&plan, &request).expect("multilayer preview should materialize");

        assert_eq!(field.quantity, "m");
        assert_eq!(&field.vector_field_values[..3], &[0.0, 0.0, 1.0]);
        assert_eq!(field.config_revision, 31);
        assert_eq!(field.preview_grid, [32, 1, 1]);
    }

    #[test]
    fn multilayer_snapshot_materializes_active_vector_and_energy_catalog() {
        let mut plan = make_plan(true);
        plan.external_field = Some([2.0e3, -1.0e3, 3.0e3]);
        plan.interfacial_dmi = Some(1.0e-3);
        plan.bulk_dmi = Some(2.0e-3);
        for layer in &mut plan.layers {
            layer.material.uniaxial_anisotropy_ku1 = Some(5.0e3);
            layer.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
            layer.material.cubic_anisotropy_kc1 = Some(3.0e3);
            layer.material.cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
            layer.material.cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]);
        }
        let request = LivePreviewRequest {
            revision: 41,
            quantity: "m".to_string(),
            all_layers: true,
            auto_scale_enabled: false,
            max_points: 0,
            ..LivePreviewRequest::default()
        };
        let quantities = [
            "m",
            "H_ex",
            "H_demag",
            "H_ext",
            "H_eff",
            "torque",
            "H_ani",
            "H_ani_cubic",
            "H_dmi",
            "H_dmi_bulk",
            "H_ant",
            "eden_ex",
            "eden_demag",
            "eden_ext",
            "eden_ani",
            "eden_dmi",
            "eden_total",
            "mat_ms",
            "mat_aex",
            "mat_alpha",
        ];
        let fields = snapshot_vector_fields(&plan, &quantities, &request)
            .expect("active multilayer field catalog should materialize");
        let by_quantity = fields
            .iter()
            .map(|field| (field.quantity.as_str(), field))
            .collect::<std::collections::HashMap<_, _>>();

        assert!(!by_quantity.contains_key("H_ant"));
        for quantity in quantities.iter().filter(|quantity| **quantity != "H_ant") {
            let field = by_quantity
                .get(quantity)
                .unwrap_or_else(|| panic!("missing active multilayer field {quantity}"));
            let expected_len =
                if quantity.starts_with("H_") || *quantity == "m" || *quantity == "torque" {
                    32 * 3
                } else {
                    32
                };
            assert_eq!(field.vector_field_values.len(), expected_len, "{quantity}");
            assert_eq!(field.preview_grid, [32, 1, 1]);
            assert_eq!(field.config_revision, 41);
        }

        let h_eff = &by_quantity["H_eff"].vector_field_values;
        for index in 0..32 {
            let component = 3 * index;
            for axis in 0..3 {
                let expected = [
                    "H_ex",
                    "H_demag",
                    "H_ext",
                    "H_ani",
                    "H_ani_cubic",
                    "H_dmi",
                    "H_dmi_bulk",
                ]
                .iter()
                .map(|quantity| by_quantity[quantity].vector_field_values[component + axis])
                .sum::<f64>();
                let actual = h_eff[component + axis];
                let abs_diff = (actual - expected).abs();
                let scale = actual.abs().max(expected.abs());
                let tolerance = 1.0e-10_f64.max(32.0 * f64::EPSILON * scale);
                assert!(
                    abs_diff <= tolerance,
                    "H_eff mismatch at cell {index}, axis {axis}: actual={actual:.17e}, expected={expected:.17e}, abs_diff={abs_diff:.17e}, tolerance={tolerance:.17e}",
                );
            }
        }
        for index in 0..32 {
            let expected = ["eden_ex", "eden_demag", "eden_ext", "eden_ani", "eden_dmi"]
                .iter()
                .map(|quantity| by_quantity[quantity].vector_field_values[index])
                .sum::<f64>();
            assert_eq!(
                by_quantity["eden_total"].vector_field_values[index],
                expected
            );
        }
    }

    #[test]
    fn multilayer_snapshot_exposes_cubic_anisotropy_separately_from_uniaxial() {
        let mut plan = make_plan(false);
        for layer in &mut plan.layers {
            layer.material.uniaxial_anisotropy_ku1 = None;
            layer.material.uniaxial_anisotropy_ku2 = None;
            layer.material.cubic_anisotropy_kc1 = Some(5.0e3);
            layer.material.cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
            layer.material.cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]);
            layer.initial_magnetization.fill([0.8, 0.6, 0.0]);
        }
        let request = LivePreviewRequest {
            quantity: "H_ani_cubic".to_string(),
            all_layers: true,
            ..LivePreviewRequest::default()
        };

        let fields = snapshot_vector_fields(&plan, &["H_ani", "H_ani_cubic"], &request)
            .expect("cubic-only multilayer fields should materialize");

        assert_eq!(
            fields
                .iter()
                .map(|field| field.quantity.as_str())
                .collect::<Vec<_>>(),
            ["H_ani_cubic"]
        );
        assert_eq!(fields[0].vector_field_values.len(), 32 * 3);
        assert!(fields[0]
            .vector_field_values
            .iter()
            .any(|component| component.abs() > 0.0));
    }

    #[test]
    fn multilayer_snapshot_exposes_bulk_dmi_separately_from_interfacial_dmi() {
        let mut plan = make_plan(false);
        plan.interfacial_dmi = None;
        plan.bulk_dmi = Some(2.0e-3);
        for layer in &mut plan.layers {
            for (index, magnetization) in layer.initial_magnetization.iter_mut().enumerate() {
                let angle = 0.35 * (index % layer.native_grid[0] as usize) as f64;
                *magnetization = [angle.cos(), angle.sin(), 0.0];
            }
        }
        let request = LivePreviewRequest {
            quantity: "H_dmi_bulk".to_string(),
            all_layers: true,
            ..LivePreviewRequest::default()
        };

        let fields = snapshot_vector_fields(&plan, &["H_dmi", "H_dmi_bulk"], &request)
            .expect("bulk-only multilayer fields should materialize");

        assert_eq!(
            fields
                .iter()
                .map(|field| field.quantity.as_str())
                .collect::<Vec<_>>(),
            ["H_dmi_bulk"]
        );
        assert_eq!(fields[0].vector_field_values.len(), 32 * 3);
        assert!(fields[0]
            .vector_field_values
            .iter()
            .any(|component| component.abs() > 0.0));
    }

    #[test]
    fn multilayer_snapshot_preserves_concatenated_native_active_mask() {
        let mut plan = make_plan(true);
        plan.layers[0].native_active_mask =
            Some((0..16).map(|index| index % 2 == 0).collect::<Vec<_>>());
        let request = LivePreviewRequest {
            quantity: "m".to_string(),
            all_layers: true,
            ..LivePreviewRequest::default()
        };
        let field = snapshot_preview(&plan, &request).expect("masked multilayer preview");
        let mask = field.active_mask.expect("native mask should be carried");
        assert_eq!(mask.len(), 32);
        assert_eq!(
            &mask[..16],
            &(0..16).map(|index| index % 2 == 0).collect::<Vec<_>>()
        );
        assert!(mask[16..].iter().all(|active| *active));
    }

    #[test]
    fn multilayer_exchange_only_has_zero_demag_energy() {
        let plan = make_plan(false);
        let executed = execute_reference_fdm_multilayer(&plan, 1e-13, &[], None, None)
            .expect("exchange-only multilayer run should execute");
        let final_step = executed.result.steps.last().unwrap();
        assert!(final_step.e_demag.abs() < 1e-30);
    }

    #[test]
    fn multilayer_runtime_rejects_unsupported_transfer_before_allocation() {
        let mut plan = make_plan(true);
        plan.layers[0].transfer_kind = "unsupported".to_string();
        let topology_tokens = fullmag_ir::fdm_multilayer_topology_tokens(&plan.mode, &plan.layers);
        plan.grid_certificate = Some(
            fullmag_ir::FdmGridCertificateIR::new_with_topology_tokens(
                [-4e-9, -4e-9, 0.0],
                [4, 4, 1],
                [2e-9, 2e-9, 1e-9],
                16,
                16 * fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
                None,
                &topology_tokens,
            )
            .expect("mutated transfer topology certificate should be valid"),
        );
        let error = execute_reference_fdm_multilayer(&plan, 1e-13, &[], None, None)
            .expect_err("unsupported transfer must fail closed");
        assert!(
            error.message.contains("unsupported transfer"),
            "unexpected error: {}",
            error.message,
        );
        assert!(error.message.contains("layer_id='layer:free'"));
        assert!(error.message.contains("magnet_name='free'"));
    }

    #[test]
    fn multilayer_demag_runtime_rejects_unsupported_transfer_with_layer_identity() {
        let mut plan = make_plan(true);
        plan.layers[1].transfer_kind = "unsupported".to_string();

        let error = match build_multilayer_demag_runtime(&plan) {
            Ok(_) => panic!("unsupported transfer must fail before kernel allocation"),
            Err(error) => error,
        };

        assert!(error.message.contains("transfer_kind='unsupported'"));
        assert!(error.message.contains("layer_id='layer:ref'"));
        assert!(error.message.contains("magnet_name='ref'"));
    }

    #[test]
    fn multilayer_runtime_rejects_push_pull_for_periodic_boundaries() {
        let mut plan = make_plan(true);
        plan.layers[0].transfer_kind = "push_pull".to_string();
        plan.periodicity = Some(FdmPeriodicityIR {
            axes: [
                AxisBoundary::Periodic,
                AxisBoundary::Open,
                AxisBoundary::Open,
            ],
            demag: FdmDemagPeriodicityIR::Open,
            image_counts: None,
        });

        let error = match build_multilayer_demag_runtime(&plan) {
            Ok(_) => panic!("push_pull with periodic boundaries must fail closed"),
            Err(error) => error,
        };
        assert!(error.message.contains("periodic boundaries"));
        assert!(error.message.contains("fail-closed"));
    }

    #[test]
    fn multilayer_reference_cpu_includes_global_dmi_in_observables_and_rhs() {
        let mut plan = make_plan(false);
        plan.enable_exchange = false;
        plan.interfacial_dmi = Some(1.5e-3);
        plan.bulk_dmi = Some(2.5e-3);
        let layer_nx = plan.layers[0].native_grid[0] as usize;
        for (index, value) in plan.layers[0].initial_magnetization.iter_mut().enumerate() {
            let x = (index % layer_nx) as f64;
            let angle = 0.35 * x;
            *value = [angle.cos(), 0.0, angle.sin()];
        }

        let (contexts, states) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("DMI multilayer contexts should build");
        let observables =
            observe_multilayer(&contexts, &states, None).expect("DMI observables should compute");
        assert_eq!(observables.dmi_field.len(), 32);
        assert!(
            max_norm(&observables.dmi_field) > 0.0,
            "global DMI must contribute an observable multilayer field"
        );
        assert!(
            observables.dmi_energy.abs() > 0.0,
            "global DMI must contribute multilayer energy"
        );

        let magnetizations = states
            .iter()
            .map(|state| state.magnetization().to_vec())
            .collect::<Vec<_>>();
        let rhs = llg_rhs_multilayer(&contexts, &magnetizations, None)
            .expect("DMI multilayer RHS should compute");
        assert!(
            rhs.iter().any(|layer| max_norm(layer) > 0.0),
            "global DMI must contribute to the multilayer RHS"
        );
    }

    #[test]
    fn multilayer_reference_cpu_materializes_rotated_dmi_in_energy_and_rhs() {
        let mut plan = make_plan(false);
        plan.enable_exchange = false;
        plan.interfacial_dmi = None;
        plan.bulk_dmi = None;
        plan.rotated_interfacial_dmi = Some(3.0e-3);
        for layer in &mut plan.layers {
            let layer_nx = layer.native_grid[0] as usize;
            for (index, value) in layer.initial_magnetization.iter_mut().enumerate() {
                let x = (index % layer_nx) as f64;
                let y = (index / layer_nx) as f64;
                *value = [0.25 + 0.04 * x, -0.3 + 0.03 * y, 0.5 - 0.02 * x];
            }
        }

        let (contexts, states) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("rotated-DMI multilayer contexts should build");
        assert!(contexts
            .iter()
            .all(|context| { context.problem.terms.rotated_interfacial_dmi == Some(3.0e-3) }));

        let observables = observe_multilayer(&contexts, &states, None)
            .expect("rotated-DMI observables should compute");
        assert!(
            max_norm(&observables.effective_field) > 0.0,
            "rotated DMI must contribute to the multilayer effective field"
        );
        assert!(
            max_norm(&observables.rotated_dmi_field) > 0.0,
            "rotated DMI must be exposed as a separate multilayer field"
        );
        assert_eq!(
            select_state_observable_field(&observables, "H_rotated_dmi", false)
                .expect("scheduled rotated multilayer field"),
            observables.rotated_dmi_field
        );
        assert!(
            observables.dmi_energy.abs() > 0.0,
            "rotated DMI must contribute to multilayer DMI energy"
        );
        assert!(observables.rotated_dmi_energy.abs() > 0.0);
        assert_eq!(observables.dmi_energy, observables.rotated_dmi_energy);

        let magnetizations = states
            .iter()
            .map(|state| state.magnetization().to_vec())
            .collect::<Vec<_>>();
        let rhs = llg_rhs_multilayer(&contexts, &magnetizations, None)
            .expect("rotated-DMI multilayer RHS should compute");
        assert!(
            rhs.iter().any(|layer| max_norm(layer) > 0.0),
            "rotated DMI must contribute to the multilayer RHS"
        );
    }

    #[test]
    fn multilayer_reference_cpu_uses_layer_scoped_rotated_dmi() {
        let mut plan = make_plan(false);
        plan.enable_exchange = false;
        plan.interfacial_dmi = None;
        plan.bulk_dmi = None;
        plan.rotated_interfacial_dmi = None;
        plan.layers[0].rotated_interfacial_dmi = Some(4.0e-3);
        plan.layers[1].rotated_interfacial_dmi = Some(0.0);
        for layer in &mut plan.layers {
            let layer_nx = layer.native_grid[0] as usize;
            for (index, value) in layer.initial_magnetization.iter_mut().enumerate() {
                let x = (index % layer_nx) as f64;
                let y = (index / layer_nx) as f64;
                *value = [0.25 + 0.04 * x, -0.3 + 0.03 * y, 0.5 - 0.02 * x];
            }
        }

        let (contexts, states) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("layer-scoped rotated-DMI contexts should build");
        assert_eq!(
            contexts[0].problem.terms.rotated_interfacial_dmi,
            Some(4.0e-3)
        );
        assert_eq!(
            contexts[1].problem.terms.rotated_interfacial_dmi,
            Some(0.0)
        );

        let observables = observe_multilayer(&contexts, &states, None)
            .expect("layer-scoped rotated-DMI observables should compute");
        let split = plan.layers[0].initial_magnetization.len();
        assert!(max_norm(&observables.rotated_dmi_field[..split]) > 0.0);
        assert!(observables.rotated_dmi_field[split..]
            .iter()
            .flatten()
            .all(|component| *component == 0.0));
        assert_eq!(observables.per_object_scalars["free"]["e_rotated_dmi"],
            contexts[0].problem.rotated_interfacial_dmi_energy_from_vectors(
                states[0].magnetization()));
        assert_eq!(observables.per_object_scalars["ref"]["e_rotated_dmi"], 0.0);
    }

    #[test]
    fn multilayer_reference_cpu_exposes_layer_anisotropy_field_outputs() {
        let mut plan = make_plan(false);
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

        let (contexts, states) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("anisotropy multilayer contexts should build");
        let observables = observe_multilayer(&contexts, &states, None)
            .expect("anisotropy observables should compute");
        assert_eq!(observables.anisotropy_field.len(), 32);
        assert!(
            max_norm(&observables.anisotropy_field) > 0.0,
            "layer anisotropy must contribute an observable multilayer field"
        );

        let selected = select_state_observable_field(&observables, "H_ani", false)
            .expect("H_ani should be selectable from multilayer observables");
        assert_eq!(selected, observables.anisotropy_field);
    }

    #[test]
    fn multilayer_reference_cpu_preserves_ku2_without_ku1() {
        let mut plan = make_plan(false);
        let tilted = [
            std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
        ];
        plan.layers[0].initial_magnetization.fill(tilted);
        plan.layers[0].material.uniaxial_anisotropy_ku1 = None;
        plan.layers[0].material.uniaxial_anisotropy_ku2 = Some(4.0e5);
        plan.layers[0].material.anisotropy_axis = Some([0.0, 0.0, 1.0]);

        let (contexts, states) =
            build_contexts_and_states(&plan, fullmag_engine::TimeIntegrator::Heun, false, None)
                .expect("ku2-only multilayer contexts should build");
        let observables = observe_multilayer(&contexts, &states, None)
            .expect("ku2-only anisotropy observables should compute");
        let field = &observables.anisotropy_field[0];
        let expected_z = 4.0 * 4.0e5 / (MU0 * 800e3) * tilted[2].powi(3);

        assert!(field[0].abs() < 1.0e-9);
        assert!(field[1].abs() < 1.0e-9);
        assert!((field[2] - expected_z).abs() <= expected_z.abs() * 1.0e-12);
    }
}
