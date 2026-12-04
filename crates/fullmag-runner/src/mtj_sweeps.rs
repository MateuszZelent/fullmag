//! Slice M1.2C MTJ parametric sweep workflows (`IvSweep`, `BiasCurrentSweep`, `RfFrequencySweep`).
//!
//! Executes on persistent CPU (`PersistentCpuMultilayerMtjSession`) or persistent device-resident
//! CUDA (`PersistentCudaMultilayerMtjSession`) multilayer sessions with zero warm-step full-vector
//! H2D/D2H transfers and zero silent CPU fallback on forced GPU requests.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use fullmag_ir::mtj::MtjOerstedLeadClosureIR;
use fullmag_ir::mtj::{MtjDcSourceKindIR, ResolvedFdmExternalCircuitIR};
use fullmag_ir::{
    BackendPlanIR, ExecutionPlanIR, FdmMultilayerPlanIR, FemPlanIR, IntegratorChoice,
    IvSweepModeIR, ProblemIR, RelaxStopIR, RelaxationAlgorithmIR, RelaxationControlIR,
    RfPowerSpecIR, StageCompletionIR, StageStopReason, StudyIR, TunnelBreakdownPolicyIR,
};
use fullmag_quantities::step_data::{MtjElectricalObservablesRow, VortexCoreObservablesRow};
use serde::{Deserialize, Serialize};

use crate::dispatch;
use crate::fdm::cpu::multilayer_reference::PersistentCpuMultilayerMtjSession;
use crate::fdm::multilayer::{
    compute_cfl_safe_heun_dt, resolve_vortex_tracker_params, ResolvedVortexTrackerParams,
};
use crate::types::{
    ExecutedRun, ExecutionProvenance, ResolvedFallback, RunError, RunResult, RunStatus,
    StepAction, StepStats, StepUpdate,
};

pub const MTJ_SWEEP_MANIFEST_SCHEMA_VERSION: &str = "mtj_sweep_manifest.v1";
pub const MTJ_SWEEP_MANIFEST_FILENAME: &str = "mtj_sweep_manifest.v1.json";
pub const MTJ_BREAKDOWN_DIAGNOSTIC_CODE: &str = "mtj_barrier_breakdown_exceeded";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MtjSweepManifestV1 {
    pub schema_version: String,
    pub study_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub circuit_id: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
    pub point_count: usize,
    pub completed_points: usize,
    pub max_breakdown_ratio: f64,
    pub zarr_store: String,
    pub points_json: String,
    pub execution_provenance: ExecutionProvenance,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IvSweepPoint {
    pub point_index: usize,
    pub mode: String,
    pub source_value: f64,
    pub mtj_voltage_v: f64,
    pub mtj_current_a: f64,
    pub mtj_resistance_ohm: f64,
    pub mtj_conductance_s: f64,
    pub mtj_tmr: f64,
    pub mtj_joule_power_w: f64,
    pub max_barrier_voltage_v: f64,
    pub mtj_breakdown_ratio: f64,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
    pub settle_steps: u64,
    pub converged: bool,
    pub m_avg: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_layer_m_avg: Option<BTreeMap<String, [f64; 3]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_x_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_y_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_polarity: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_chirality: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_radius_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_local_energy_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_multi_core_detected: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BiasCurrentSweepPoint {
    pub point_index: usize,
    pub current_a: f64,
    pub v_mtj_mean_v: f64,
    pub v_rms_v: f64,
    pub mtj_resistance_ohm: f64,
    pub mtj_tmr: f64,
    pub mtj_joule_power_w: f64,
    pub mtj_breakdown_ratio: f64,
    pub f_peak_hz: f64,
    pub delta_f_fwhm_hz: f64,
    pub p_rf_w: f64,
    pub mean_orbit_radius_m: f64,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
    pub m_avg: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_layer_m_avg: Option<BTreeMap<String, [f64; 3]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_x_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_y_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_polarity: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_chirality: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_radius_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_local_energy_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_multi_core_detected: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpinDiodeSweepPoint {
    pub point_index: usize,
    pub frequency_hz: f64,
    pub rf_power_dbm: f64,
    pub rf_power_w: f64,
    pub field_vector_t: [f64; 3],
    pub dc_bias_current_a: f64,
    pub spin_diode_rectified_voltage_v: f64,
    pub spin_diode_in_phase_v: f64,
    pub spin_diode_quadrature_v: f64,
    pub spin_diode_sensitivity_v_per_w: f64,
    pub rf_to_dc_efficiency: f64,
    pub mtj_resistance_ohm: f64,
    pub mtj_tmr: f64,
    pub mtj_breakdown_ratio: f64,
    pub lockin_window_start_s: f64,
    pub lockin_window_end_s: f64,
    pub lockin_weight_s: f64,
    pub steps_per_cycle: usize,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_zarr_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_x_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_y_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_polarity: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_chirality: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_radius_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_local_energy_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_multi_core_detected: Option<bool>,
}

// ── Unified Persistent Multilayer MTJ Session (shared with hysteresis.rs) ────────

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) struct PersistentFemMtjSession {
    backend: crate::native_fem::NativeFemBackend,
    engine: dispatch::FemEngine,
    strict_gpu: bool,
    plan: FemPlanIR,
    current_time_s: f64,
    step_count: u64,
    stage_steps_since_reconfigure: u64,
    oersted_enabled: bool,
    oersted_lead_closure: MtjOerstedLeadClosureIR,
    field_line_h_basis_xyz: Option<Vec<f64>>,
    fl_object_id: String,
    fl_nodes: Vec<usize>,
    fl_node_weights: Vec<f64>,
    fl_node_positions: Vec<[f64; 3]>,
    body_node_weights: BTreeMap<String, Vec<(usize, f64)>>,
    node_count: usize,
    device_info: crate::native_fem::DeviceInfo,
    bound_gpu: Option<crate::solver_runtime::selection::BoundProblemGpu>,
    fem_crossover_decision: Option<crate::types::FemCrossoverDecision>,
    resolution_fallback: Option<ResolvedFallback>,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl PersistentFemMtjSession {
    fn problem_requests_gpu(problem: &ProblemIR) -> bool {
        problem
            .problem_meta
            .runtime_metadata
            .get("runtime_selection")
            .and_then(|sel| sel.get("device"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|dev| {
                let d = dev.trim().to_ascii_lowercase();
                d == "cuda" || d == "gpu"
            })
    }

    pub(crate) fn create(
        problem: &ProblemIR,
        fem_plan: &FemPlanIR,
        pure_damping_relax: bool,
        damping_override: Option<f64>,
        override_warn_and_record: bool,
    ) -> Result<Self, RunError> {
        let mut session_plan = fem_plan.clone();
        if !matches!(
            session_plan.integrator,
            Some(IntegratorChoice::Heun | IntegratorChoice::Rk4 | IntegratorChoice::Rk23)
        ) {
            session_plan.integrator = Some(IntegratorChoice::Rk4);
        }
        session_plan.adaptive_timestep = None;
        let resolved_dt = resolve_fem_sweep_dt(problem, &session_plan, 5.0e-13);
        session_plan.fixed_timestep = Some(resolved_dt);
        session_plan.time_stage.waveform_origin_time_s =
            Some(session_plan.time_stage.start_time_s.min(0.0));
        session_plan.relaxation = if pure_damping_relax {
            Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::LlgOverdamped,
                stop: RelaxStopIR {
                    torque_tolerance_apm: None,
                    energy_tolerance_j: None,
                    max_steps: None,
                    max_relaxation_time_s: None,
                },
            })
        } else {
            None
        };
        if let Some(alpha) = damping_override.filter(|a| a.is_finite() && *a > 0.0) {
            session_plan.material.damping = alpha;
            for rm in &mut session_plan.region_materials {
                if rm.material.saturation_magnetisation > 0.0 {
                    rm.material.damping = alpha;
                }
            }
        }
        if override_warn_and_record {
            if let Some(ref mut mtj) = session_plan.mtj_interfaces {
                if let Some(ref mut tr) = mtj.tunnel_transport {
                    for barrier in &mut tr.tunnel_barriers {
                        barrier.breakdown_policy = TunnelBreakdownPolicyIR::WarnAndRecord;
                    }
                }
            }
        }

        let resolution = dispatch::resolve_fem_engine_for_plan_with_trail(problem, &session_plan, false)?;
        let forced_gpu = crate::native_fem::plan_requests_gpu_mfem_device(fem_plan)
            || Self::problem_requests_gpu(problem);
        if forced_gpu && resolution.engine != dispatch::FemEngine::NativeGpu {
            return Err(RunError {
                message: "mtj_forced_gpu_fallback_forbidden: FEM GPU MTJ sweeps/hysteresis cannot fall back to CPU".to_string(),
            });
        }

        let strict_gpu = problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Strict;
        let (backend, bound_gpu) = match resolution.engine {
            dispatch::FemEngine::CpuNative => {
                session_plan = crate::native_fem::fem_plan_for_engine_session(
                    dispatch::FemEngine::CpuNative,
                    &session_plan,
                )?;
                let backend =
                    crate::native_fem::NativeFemBackend::create_cpu_with_initial_effective_field(
                        &session_plan,
                        true,
                    )?;
                (backend, None)
            }
            dispatch::FemEngine::NativeGpu => {
                #[cfg(not(feature = "fem-gpu"))]
                {
                    return Err(RunError {
                        message: "mtj_forced_gpu_fallback_forbidden: FEM GPU MTJ sweeps/hysteresis require fullmag-runner built with 'fem-gpu'".to_string(),
                    });
                }
                #[cfg(feature = "fem-gpu")]
                {
                    let bound_gpu = crate::solver_runtime::selection::resolve_and_bind_problem_gpu(
                        problem, "fem", None,
                    )?;
                    session_plan = crate::native_fem::fem_plan_for_engine_session(
                        dispatch::FemEngine::NativeGpu,
                        &session_plan,
                    )?;
                    if strict_gpu
                        && crate::native_fem::fem_execution_mode_label(&session_plan)
                            != "all_in_gpu_legacy_sparse"
                    {
                        return Err(RunError {
                            message: "strict native FEM GPU MTJ sweep preflight rejected non-device-resident execution mode".to_string(),
                        });
                    }
                    let mut backend =
                        crate::native_fem::NativeFemBackend::create_with_initial_effective_field(
                            &session_plan,
                            true,
                        )?;
                    backend.set_gpu_execution_request(strict_gpu)?;
                    if strict_gpu {
                        let rk_info = backend.gpu_rk_plan_info()?;
                        if !dispatch::native_fem_gpu_rk_plan_is_device_resident_for_plan(
                            &session_plan,
                            &rk_info,
                        ) {
                            return Err(RunError {
                                message: format!(
                                    "strict native FEM GPU MTJ sweep preflight rejected non-device-resident RK plan: {}",
                                    rk_info.reason
                                ),
                            });
                        }
                        backend.validate_strict_gpu_rk_plan()?;
                    }
                    (backend, bound_gpu)
                }
            }
        };

        let transport = session_plan
            .mtj_interfaces
            .as_ref()
            .and_then(|m| m.tunnel_transport.as_ref())
            .ok_or_else(|| RunError {
                message: "FEM MTJ persistent session requires resolved tunnel_transport".to_string(),
            })?;
        let oersted_enabled = transport.oersted.enabled;
        let oersted_lead_closure = transport.oersted.lead_closure;
        let field_line_h_basis_xyz = if oersted_enabled {
            transport
                .oersted
                .field_line_basis
                .as_ref()
                .map(|basis| {
                    crate::native_fem::mtj_transport::build_fem_field_line_basis(
                        &session_plan,
                        basis,
                    )
                })
                .transpose()?
        } else {
            None
        };
        let barrier_plus_object = transport
            .tunnel_barriers
            .first()
            .map(|b| b.plus_object_id.clone());

        let (body_node_weights, default_top_body) =
            compute_fem_body_node_weights(&session_plan, barrier_plus_object.as_deref());
        let tracker_target = problem
            .problem_meta
            .runtime_metadata
            .get("vortex_diagnostics")
            .and_then(|m| m.get("target_object_id"))
            .or_else(|| {
                problem
                    .problem_meta
                    .runtime_metadata
                    .get("mtj_vortex_tracker")
                    .and_then(|m| m.get("target_layer"))
            })
            .and_then(serde_json::Value::as_str);
        let fl_object_id = tracker_target
            .filter(|id| body_node_weights.contains_key(*id))
            .map(str::to_string)
            .unwrap_or(default_top_body);
        let (fl_nodes, fl_node_weights): (Vec<usize>, Vec<f64>) = body_node_weights
            .get(&fl_object_id)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .unzip();
        let fl_node_positions: Vec<[f64; 3]> = fl_nodes
            .iter()
            .filter_map(|&nid| session_plan.mesh.nodes.get(nid).copied())
            .collect();

        let device_info = backend.device_info()?;
        let node_count = session_plan.mesh.nodes.len();
        let current_time_s = session_plan.time_stage.start_time_s;
        Ok(Self {
            backend,
            engine: resolution.engine,
            strict_gpu,
            plan: session_plan,
            current_time_s,
            step_count: 0,
            stage_steps_since_reconfigure: 0,
            oersted_enabled,
            oersted_lead_closure,
            field_line_h_basis_xyz,
            fl_object_id,
            fl_nodes,
            fl_node_weights,
            fl_node_positions,
            body_node_weights,
            node_count,
            device_info,
            bound_gpu,
            fem_crossover_decision: resolution.fem_crossover_decision,
            resolution_fallback: resolution.fallback,
        })
    }

    fn current_time(&self) -> f64 {
        self.current_time_s
    }

    fn step_count(&self) -> u64 {
        self.step_count
    }

    #[allow(clippy::too_many_arguments)]
    fn reconfigure_circuit(
        &mut self,
        circ: &ResolvedFdmExternalCircuitIR,
        external_field_am: Option<[f64; 3]>,
        _reset_lockin: bool,
        _reset_reactive_state: bool,
        lockin_window_start_s: f64,
        lockin_window_end_s: Option<f64>,
        v_dc_baseline_v: f64,
    ) -> Result<(), RunError> {
        if let Some(h_ext) = external_field_am {
            self.plan.external_field = Some(h_ext);
            self.plan.time_stage.start_time_s = self.current_time_s;
            self.plan.time_stage.waveform_origin_time_s = Some(self.current_time_s.min(0.0));
            self.backend.reconfigure_hysteresis_stage(&self.plan)?;
            self.stage_steps_since_reconfigure = 0;
        }
        self.backend.reconfigure_mtj_circuit_for_sweep(
            circ,
            self.oersted_enabled,
            self.oersted_lead_closure,
            self.field_line_h_basis_xyz.as_deref(),
            lockin_window_start_s,
            lockin_window_end_s,
            v_dc_baseline_v,
        )
    }

    fn step(&mut self, dt_s: f64, include_vortex: bool) -> Result<StepStats, RunError> {
        let mut stats = self.backend.step(dt_s)?;
        self.step_count += 1;
        self.stage_steps_since_reconfigure += 1;
        self.current_time_s = stats.time;
        stats.step = self.step_count;
        if include_vortex {
            let m = self.backend.copy_m(self.node_count)?;
            stats.vortex_core = crate::native_fem::mtj_transport::compute_fem_vortex_core(
                &self.plan.mesh,
                &self.fl_nodes,
                &self.fl_node_weights,
                &m,
            );
        }
        Ok(stats)
    }

    fn snapshot_observables(&mut self, include_vortex: bool) -> Result<StepStats, RunError> {
        let mut stats = self.backend.snapshot_step_stats(self.node_count)?;
        stats.step = self.step_count;
        stats.time = self.current_time_s;
        if include_vortex {
            let m = self.backend.copy_m(self.node_count)?;
            stats.vortex_core = crate::native_fem::mtj_transport::compute_fem_vortex_core(
                &self.plan.mesh,
                &self.fl_nodes,
                &self.fl_node_weights,
                &m,
            );
        }
        Ok(stats)
    }

    fn per_layer_m_avg(&mut self) -> Result<BTreeMap<String, [f64; 3]>, RunError> {
        let m = self.backend.copy_m(self.node_count)?;
        let mut out = BTreeMap::new();
        for (obj_id, nodes) in &self.body_node_weights {
            let mut sum = [0.0_f64; 3];
            let mut w_tot = 0.0_f64;
            for &(nid, w) in nodes {
                if let Some(mv) = m.get(nid) {
                    let wt = w.max(0.0);
                    sum[0] += wt * mv[0];
                    sum[1] += wt * mv[1];
                    sum[2] += wt * mv[2];
                    w_tot += wt;
                }
            }
            if w_tot > 0.0 {
                out.insert(
                    obj_id.clone(),
                    [sum[0] / w_tot, sum[1] / w_tot, sum[2] / w_tot],
                );
            }
        }
        Ok(out)
    }

    fn electrical_summary_detail(&self) -> Result<(f64, f64, f64), RunError> {
        self.backend.mtj_electrical_summary_detail()
    }

    fn copy_fl_magnetization(&self) -> Result<Vec<[f64; 3]>, RunError> {
        let m = self.backend.copy_m(self.node_count)?;
        Ok(self
            .fl_nodes
            .iter()
            .filter_map(|&nid| m.get(nid).copied())
            .collect())
    }

    fn copy_final_m(&self) -> Result<Vec<[f64; 3]>, RunError> {
        self.backend.copy_m(self.node_count)
    }

    fn upload_flat_magnetization(&mut self, flat_m: &[[f64; 3]]) -> Result<(), RunError> {
        self.backend.upload_magnetization(flat_m)
    }

    fn provenance(&self) -> Result<ExecutionProvenance, RunError> {
        let execution_engine = match self.engine {
            dispatch::FemEngine::CpuNative => {
                crate::native_fem::cpu_execution_engine_name(&self.plan).to_string()
            }
            dispatch::FemEngine::NativeGpu => {
                fullmag_engine::fem::FemBackendId::GpuNative
                    .provenance_name()
                    .to_string()
            }
        };
        let mut prov = ExecutionProvenance {
            execution_engine,
            precision: "double".to_string(),
            demag_operator_kind: if self.plan.enable_demag {
                self.plan
                    .demag_realization
                    .map(|r| r.provenance_name().to_string())
            } else {
                None
            },
            fft_backend: None,
            device_name: Some(self.device_info.name.clone()),
            compute_capability: Some(self.device_info.compute_capability.clone()),
            cuda_driver_version: Some(self.device_info.driver_version),
            cuda_runtime_version: Some(self.device_info.runtime_version),
            requested_integrator: self.plan.integrator.map(|i| format!("{i:?}")),
            resolved_integrator: self.plan.integrator.map(|i| format!("{i:?}")),
            mfem_device: self.plan.mfem_device_string.clone(),
            fem_poisson_demag: dispatch::fem_poisson_demag_provenance(&self.plan, None),
            resolved_fallback: self.resolution_fallback.clone(),
            fem_crossover_decision: self.fem_crossover_decision.clone(),
            gpu_selection: self.bound_gpu.as_ref().map(|gpu| gpu.provenance.clone()),
            ..Default::default()
        };
        let gpu_state_info = self.backend.gpu_state_info()?;
        let gpu_rk_plan_info = self.backend.gpu_rk_plan_info()?;
        dispatch::apply_native_fem_runtime_contract(
            &mut prov,
            &self.plan,
            None,
            Some(&gpu_state_info),
            Some(&gpu_rk_plan_info),
        );
        let gpu_demag_provenance = self.backend.gpu_demag_linear_solver_provenance()?;
        dispatch::apply_native_fem_gpu_demag_linear_solver_provenance(
            &mut prov,
            Some(gpu_demag_provenance.requested_strategy),
            gpu_demag_provenance.resolved_linear_solver,
            gpu_demag_provenance.fallback_reason,
        );
        if self.engine == dispatch::FemEngine::NativeGpu {
            if self.strict_gpu {
                let build_info = crate::native_fem::strict_gpu_runtime_build_info()?;
                prov.mfem_version = Some(build_info.mfem_version);
                prov.hypre_version = Some(build_info.hypre_version);
            }
            let receipt_request = if self.strict_gpu {
                "strict_device"
            } else if crate::native_fem::fem_execution_mode_label(&self.plan)
                == "hybrid_legacy_sparse"
            {
                "hybrid"
            } else {
                "gpu"
            };
            let native_receipt = self.backend.gpu_execution_receipt()?;
            let cuda_wait_mode = self.backend.cuda_wait_mode_provenance()?;
            let mut receipt = native_receipt.into_provenance(receipt_request);
            receipt.cuda_wait_mode = Some(cuda_wait_mode);
            if self.strict_gpu
                && (receipt.accepted_step_count > 0 || self.stage_steps_since_reconfigure > 0)
            {
                crate::fem::execution_receipt::validate_strict_fem_gpu_execution_receipt(
                    &receipt,
                )
                .map_err(|err| RunError {
                    message: format!(
                        "strict native FEM GPU MTJ sweep receipt rejected: {}",
                        err.token()
                    ),
                })?;
            }
            prov.fem_gpu_execution_receipt = Some(receipt);
        }
        Ok(prov)
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn compute_fem_body_node_weights(
    plan: &FemPlanIR,
    preferred_top_object_id: Option<&str>,
) -> (BTreeMap<String, Vec<(usize, f64)>>, String) {
    let mut marker_to_object: BTreeMap<u32, String> = BTreeMap::new();
    if let Some(cert) = plan
        .mesh_build_report
        .as_ref()
        .and_then(|r| r.mixed_layer_topology_certificate_v3.as_ref())
    {
        for reg in &cert.magnetic_regions {
            marker_to_object.insert(reg.body_marker, reg.object_id.clone());
        }
    }
    if marker_to_object.is_empty() {
        for seg in &plan.object_segments {
            if seg.object_id != "__air__" {
                if let Some(&m) = plan.mesh.element_markers.get(seg.element_start as usize) {
                    if m != 0 {
                        marker_to_object
                            .entry(m)
                            .or_insert_with(|| seg.object_id.clone());
                    }
                }
            }
        }
    }

    let mut per_body: BTreeMap<String, BTreeMap<usize, f64>> = BTreeMap::new();
    for (elem_idx, cell_type) in plan.mesh.cells.types.iter().copied().enumerate() {
        let marker = plan.mesh.element_markers.get(elem_idx).copied().unwrap_or(0);
        if marker == 0 {
            continue;
        }
        let Some(obj_id) = marker_to_object.get(&marker) else {
            continue;
        };
        let Some(nodes) = plan.mesh.cells.item_nodes(elem_idx) else {
            continue;
        };
        if nodes.is_empty() {
            continue;
        }
        let pts: Vec<[f64; 3]> = nodes
            .iter()
            .filter_map(|&nid| plan.mesh.nodes.get(nid as usize).copied())
            .collect();
        let vol = if pts.len() == nodes.len() {
            fullmag_ir::cell_volume(cell_type, &pts)
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(1.0)
        } else {
            1.0
        };
        let w_node = vol / (nodes.len() as f64);
        let entry = per_body.entry(obj_id.clone()).or_default();
        for &nid in nodes {
            *entry.entry(nid as usize).or_insert(0.0) += w_node;
        }
    }

    let mut body_node_weights = BTreeMap::new();
    let mut best_z_id = String::new();
    let mut best_z = f64::NEG_INFINITY;
    for (obj_id, w_map) in per_body {
        let mut z_sum = 0.0_f64;
        let mut w_sum = 0.0_f64;
        let mut vec_pairs = Vec::with_capacity(w_map.len());
        for (nid, w) in w_map {
            let wt = if w > 0.0 { w } else { 1.0 };
            if let Some(p) = plan.mesh.nodes.get(nid) {
                z_sum += wt * p[2];
                w_sum += wt;
            }
            vec_pairs.push((nid, wt));
        }
        let mean_z = if w_sum > 0.0 { z_sum / w_sum } else { 0.0 };
        if mean_z > best_z {
            best_z = mean_z;
            best_z_id = obj_id.clone();
        }
        body_node_weights.insert(obj_id, vec_pairs);
    }

    let default_id = preferred_top_object_id
        .filter(|id| body_node_weights.contains_key(*id))
        .map(str::to_string)
        .unwrap_or(best_z_id);
    (body_node_weights, default_id)
}

pub(crate) enum MtjPersistentBackend {
    Cpu(PersistentCpuMultilayerMtjSession),
    #[cfg(feature = "cuda")]
    Cuda(crate::fdm::gpu::cuda::multilayer::PersistentCudaMultilayerMtjSession),
    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    FemCpu(Box<PersistentFemMtjSession>),
    #[cfg(feature = "fem-gpu")]
    FemGpu(Box<PersistentFemMtjSession>),
}

pub(crate) struct MtjSweepSession {
    backend: MtjPersistentBackend,
    integrator: IntegratorChoice,
    fallback: Option<ResolvedFallback>,
    tracker: ResolvedVortexTrackerParams,
}

impl MtjSweepSession {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create(
        problem: &ProblemIR,
        multilayer: &FdmMultilayerPlanIR,
        pure_damping_relax: bool,
        damping_override: Option<f64>,
        #[cfg_attr(not(feature = "cuda"), allow(unused_variables))] track_vortex: bool,
        override_warn_and_record: bool,
    ) -> Result<Self, RunError> {
        let mut session_plan = multilayer.clone();
        if matches!(
            session_plan.integrator,
            IntegratorChoice::Rk45 | IntegratorChoice::Abm3
        ) {
            session_plan.integrator = IntegratorChoice::Heun;
        }
        if session_plan.fixed_timestep.is_none() {
            let dt = resolve_sweep_dt(problem, &session_plan, 1.0e-12);
            session_plan.fixed_timestep = Some(dt);
        }
        session_plan.relaxation = if pure_damping_relax {
            Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::LlgOverdamped,
                stop: RelaxStopIR {
                    torque_tolerance_apm: None,
                    energy_tolerance_j: None,
                    max_steps: None,
                    max_relaxation_time_s: None,
                },
            })
        } else {
            None
        };
        if let Some(alpha) = damping_override.filter(|a| a.is_finite() && *a > 0.0) {
            for layer in &mut session_plan.layers {
                layer.material.damping = alpha;
            }
        }
        if override_warn_and_record {
            if let Some(ref mut transport) = session_plan.mtj_transport {
                for barrier in &mut transport.tunnel_barriers {
                    barrier.breakdown_policy = TunnelBreakdownPolicyIR::WarnAndRecord;
                }
            }
        }

        let tracker = resolve_vortex_tracker_params(
            &session_plan,
            Some(&problem.problem_meta.runtime_metadata),
        );
        let resolution = dispatch::resolve_fdm_engine_with_trail(problem)?;
        let integrator = session_plan.integrator;
        let backend = match resolution.engine {
            dispatch::FdmEngine::CpuReference | dispatch::FdmEngine::CpuNativeHpc => {
                let cpu = PersistentCpuMultilayerMtjSession::create(
                    &session_plan,
                    pure_damping_relax,
                    tracker.clone(),
                )?;
                MtjPersistentBackend::Cpu(cpu)
            }
            #[cfg(feature = "cuda")]
            dispatch::FdmEngine::CudaFdm => {
                let cuda =
                    crate::fdm::gpu::cuda::multilayer::PersistentCudaMultilayerMtjSession::create(
                        &session_plan,
                        &tracker,
                        track_vortex,
                    )?;
                MtjPersistentBackend::Cuda(cuda)
            }
            #[cfg(not(feature = "cuda"))]
            dispatch::FdmEngine::CudaFdm => {
                return Err(RunError {
                    message: "CUDA FDM backend requested for MTJ sweep but fullmag-runner was built without the 'cuda' feature".to_string(),
                });
            }
        };
        Ok(Self {
            backend,
            integrator,
            fallback: resolution.fallback,
            tracker,
        })
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    pub(crate) fn create_fem(
        problem: &ProblemIR,
        fem_plan: &FemPlanIR,
        pure_damping_relax: bool,
        damping_override: Option<f64>,
        override_warn_and_record: bool,
    ) -> Result<Self, RunError> {
        let fem = PersistentFemMtjSession::create(
            problem,
            fem_plan,
            pure_damping_relax,
            damping_override,
            override_warn_and_record,
        )?;
        let integrator = fem.plan.integrator.unwrap_or(IntegratorChoice::Rk4);
        let fallback = fem.resolution_fallback.clone();
        let tracker = ResolvedVortexTrackerParams {
            target_layer_index: 0,
            config: Default::default(),
        };
        let backend = match fem.engine {
            dispatch::FemEngine::CpuNative => MtjPersistentBackend::FemCpu(Box::new(fem)),
            #[cfg(feature = "fem-gpu")]
            dispatch::FemEngine::NativeGpu => MtjPersistentBackend::FemGpu(Box::new(fem)),
            #[cfg(not(feature = "fem-gpu"))]
            dispatch::FemEngine::NativeGpu => {
                return Err(RunError {
                    message: "mtj_forced_gpu_fallback_forbidden: FEM GPU MTJ sweeps/hysteresis require fullmag-runner built with 'fem-gpu'".to_string(),
                });
            }
        };
        Ok(Self {
            backend,
            integrator,
            fallback,
            tracker,
        })
    }

    #[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
    pub(crate) fn create_fem(
        _problem: &ProblemIR,
        _fem_plan: &FemPlanIR,
        _pure_damping_relax: bool,
        _damping_override: Option<f64>,
        _override_warn_and_record: bool,
    ) -> Result<Self, RunError> {
        Err(RunError {
            message: "FEM MTJ sweep/hysteresis requires fullmag-runner built with 'fem-native' or 'fem-gpu'".to_string(),
        })
    }

    pub(crate) fn total_spin_count(&self) -> usize {
        match &self.backend {
            MtjPersistentBackend::Cpu(cpu) => {
                cpu.plan().layers.iter().map(|l| l.initial_magnetization.len()).sum()
            }
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => {
                cuda.plan().layers.iter().map(|l| l.initial_magnetization.len()).sum()
            }
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.node_count,
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.node_count,
        }
    }

    pub(crate) fn current_time(&self) -> f64 {
        match &self.backend {
            MtjPersistentBackend::Cpu(cpu) => cpu.current_time(),
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => cuda.current_time(),
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.current_time(),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.current_time(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn step_count(&self) -> u64 {
        match &self.backend {
            MtjPersistentBackend::Cpu(cpu) => cpu.step_count(),
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => cuda.step_count(),
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.step_count(),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.step_count(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn tracker(&self) -> &ResolvedVortexTrackerParams {
        &self.tracker
    }

    #[allow(clippy::type_complexity)]
    fn fl_snapshot_spec(&self) -> (String, Option<[u32; 3]>, Option<usize>, Option<Vec<[f64; 3]>>) {
        let fl_idx = self.tracker.target_layer_index;
        match &self.backend {
            MtjPersistentBackend::Cpu(cpu) => {
                let grid = cpu
                    .plan()
                    .layers
                    .get(fl_idx)
                    .map(|l| l.native_grid)
                    .unwrap_or([1, 1, 1]);
                (fl_idx.to_string(), Some(grid), Some(fl_idx), None)
            }
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => {
                let grid = cuda
                    .plan()
                    .layers
                    .get(fl_idx)
                    .map(|l| l.native_grid)
                    .unwrap_or([1, 1, 1]);
                (fl_idx.to_string(), Some(grid), Some(fl_idx), None)
            }
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => (
                fem.fl_object_id.clone(),
                None,
                None,
                Some(fem.fl_node_positions.clone()),
            ),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => (
                fem.fl_object_id.clone(),
                None,
                None,
                Some(fem.fl_node_positions.clone()),
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reconfigure_circuit(
        &mut self,
        circ: &ResolvedFdmExternalCircuitIR,
        external_field_am: Option<[f64; 3]>,
        reset_lockin: bool,
        reset_reactive_state: bool,
        lockin_window_start_s: f64,
        lockin_window_end_s: Option<f64>,
        v_dc_baseline_v: f64,
    ) -> Result<(), RunError> {
        match &mut self.backend {
            MtjPersistentBackend::Cpu(cpu) => cpu.reconfigure_circuit(
                circ,
                external_field_am,
                reset_lockin,
                reset_reactive_state,
                lockin_window_start_s,
                lockin_window_end_s,
                v_dc_baseline_v,
            ),
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => cuda.reconfigure_circuit(
                circ,
                external_field_am,
                reset_lockin,
                reset_reactive_state,
                lockin_window_start_s,
                lockin_window_end_s,
                v_dc_baseline_v,
            ),
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.reconfigure_circuit(
                circ,
                external_field_am,
                reset_lockin,
                reset_reactive_state,
                lockin_window_start_s,
                lockin_window_end_s,
                v_dc_baseline_v,
            ),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.reconfigure_circuit(
                circ,
                external_field_am,
                reset_lockin,
                reset_reactive_state,
                lockin_window_start_s,
                lockin_window_end_s,
                v_dc_baseline_v,
            ),
        }
    }

    pub(crate) fn step(&mut self, dt_s: f64, include_vortex: bool) -> Result<StepStats, RunError> {
        match &mut self.backend {
            MtjPersistentBackend::Cpu(cpu) => cpu.step(dt_s, self.integrator, include_vortex),
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => cuda.step(dt_s, include_vortex),
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.step(dt_s, include_vortex),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.step(dt_s, include_vortex),
        }
    }

    pub(crate) fn snapshot_observables(
        &mut self,
        include_vortex: bool,
    ) -> Result<StepStats, RunError> {
        match &mut self.backend {
            MtjPersistentBackend::Cpu(cpu) => cpu.snapshot_observables(include_vortex),
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => cuda.snapshot_observables(include_vortex),
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.snapshot_observables(include_vortex),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.snapshot_observables(include_vortex),
        }
    }

    pub(crate) fn per_layer_m_avg(&mut self) -> Result<BTreeMap<String, [f64; 3]>, RunError> {
        match &mut self.backend {
            MtjPersistentBackend::Cpu(cpu) => Ok(cpu.per_layer_m_avg()),
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => cuda.per_layer_m_avg(),
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.per_layer_m_avg(),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.per_layer_m_avg(),
        }
    }

    /// Return `(max_barrier_voltage_v, lockin_weight_s, r_p_ref_ohm)` from the persistent backend.
    pub(crate) fn electrical_summary_detail(&self) -> Result<(f64, f64, f64), RunError> {
        match &self.backend {
            MtjPersistentBackend::Cpu(cpu) => {
                if let Some((state, bd, r_p_ref)) = cpu.electrical_detail() {
                    let max_v = state.max_barrier_voltage_v.max(bd.peak_voltage_v);
                    Ok((max_v, state.lockin_weight_s, r_p_ref))
                } else {
                    Ok((0.0, 0.0, 0.0))
                }
            }
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => {
                let (state, obs, bd) = cuda.get_electrical_detail()?;
                let max_v = state.max_barrier_voltage_v.max(bd.peak_voltage_v);
                let r_p_ref = if obs.mtj_tmr_ratio.is_finite()
                    && (1.0 + obs.mtj_tmr_ratio).abs() > 1.0e-12
                    && obs.mtj_resistance_ohm.is_finite()
                    && obs.mtj_resistance_ohm > 0.0
                {
                    obs.mtj_resistance_ohm / (1.0 + obs.mtj_tmr_ratio)
                } else {
                    compute_plan_r_p_ref_ohm(cuda.plan())
                };
                Ok((max_v, state.lockin_weight_s, r_p_ref))
            }
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.electrical_summary_detail(),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.electrical_summary_detail(),
        }
    }

    pub(crate) fn copy_fl_m_for_snapshot(&mut self) -> Result<Vec<[f64; 3]>, RunError> {
        let layer_index = self.tracker.target_layer_index;
        match &mut self.backend {
            MtjPersistentBackend::Cpu(cpu) => cpu.layer_magnetization(layer_index),
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => cuda.copy_layer_m_for_snapshot(layer_index),
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.copy_fl_magnetization(),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.copy_fl_magnetization(),
        }
    }

    pub(crate) fn copy_final_m(&self) -> Result<Vec<[f64; 3]>, RunError> {
        match &self.backend {
            MtjPersistentBackend::Cpu(cpu) => Ok(cpu.flat_magnetization()),
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => cuda.copy_final_m(),
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.copy_final_m(),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.copy_final_m(),
        }
    }

    pub(crate) fn upload_flat_magnetization(&mut self, flat_m: &[[f64; 3]]) -> Result<(), RunError> {
        match &mut self.backend {
            MtjPersistentBackend::Cpu(cpu) => cpu.set_flat_magnetization(flat_m),
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => cuda.upload_flat_magnetization(flat_m),
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.upload_flat_magnetization(flat_m),
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.upload_flat_magnetization(flat_m),
        }
    }

    pub(crate) fn provenance(&self) -> Result<ExecutionProvenance, RunError> {
        let mut prov = match &self.backend {
            MtjPersistentBackend::Cpu(cpu) => cpu.provenance(),
            #[cfg(feature = "cuda")]
            MtjPersistentBackend::Cuda(cuda) => cuda.provenance()?,
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            MtjPersistentBackend::FemCpu(fem) => fem.provenance()?,
            #[cfg(feature = "fem-gpu")]
            MtjPersistentBackend::FemGpu(fem) => fem.provenance()?,
        };
        if let Some(ref fb) = self.fallback {
            prov.resolved_fallback = Some(fb.clone());
        }
        Ok(prov)
    }
}

#[allow(dead_code)]
fn compute_plan_r_p_ref_ohm(plan: &FdmMultilayerPlanIR) -> f64 {
    let r_p_4t = plan
        .mtj_transport
        .as_ref()
        .and_then(|tr| tr.tunnel_barriers.first())
        .map(|b| {
            let area: f64 = b.face_areas_m2.iter().copied().sum();
            let g_p = b.g_p_s_per_m2 * area;
            if g_p > 0.0 && g_p.is_finite() {
                1.0 / g_p
            } else {
                0.0
            }
        })
        .unwrap_or(0.0);
    let r_s = plan.mtj_circuit.as_ref().map_or(0.0, |c| match c.topology {
        fullmag_ir::ExternalCircuitTopologyIR::FourTerminal => 0.0,
        fullmag_ir::ExternalCircuitTopologyIR::TwoTerminalWithFieldLine
        | fullmag_ir::ExternalCircuitTopologyIR::SeriesRectenna => c.r_series_ohm,
    });
    r_p_4t + r_s
}

enum MtjSweepTargetPlan<'a> {
    Fdm(&'a FdmMultilayerPlanIR),
    Fem(&'a FemPlanIR),
}

impl<'a> MtjSweepTargetPlan<'a> {
    fn base_circuit(&self, circuit_id: Option<&str>) -> Result<ResolvedFdmExternalCircuitIR, RunError> {
        match self {
            Self::Fdm(ml) => resolve_base_circuit(ml, circuit_id),
            Self::Fem(fem) => resolve_fem_base_circuit(fem, circuit_id),
        }
    }

    fn initial_m(&self) -> Vec<[f64; 3]> {
        match self {
            Self::Fdm(ml) => flatten_initial_m(ml),
            Self::Fem(fem) => fem.initial_magnetization.clone(),
        }
    }

    fn resolve_dt(&self, problem: &ProblemIR, dt_cap_s: f64) -> f64 {
        match self {
            Self::Fdm(ml) => resolve_sweep_dt(problem, ml, dt_cap_s),
            Self::Fem(fem) => resolve_fem_sweep_dt(problem, fem, dt_cap_s),
        }
    }

    fn default_field_t(&self) -> [f64; 3] {
        let ext = match self {
            Self::Fdm(ml) => ml.external_field,
            Self::Fem(fem) => fem.external_field,
        };
        ext.map_or([0.0; 3], |h_am| {
            [
                h_am[0] * crate::MU0,
                h_am[1] * crate::MU0,
                h_am[2] * crate::MU0,
            ]
        })
    }

    fn create_session(
        &self,
        problem: &ProblemIR,
        pure_damping_relax: bool,
        damping_override: Option<f64>,
        track_vortex: bool,
        override_warn_and_record: bool,
    ) -> Result<MtjSweepSession, RunError> {
        match self {
            Self::Fdm(ml) => MtjSweepSession::create(
                problem,
                ml,
                pure_damping_relax,
                damping_override,
                track_vortex,
                override_warn_and_record,
            ),
            Self::Fem(fem) => MtjSweepSession::create_fem(
                problem,
                fem,
                pure_damping_relax,
                damping_override,
                override_warn_and_record,
            ),
        }
    }
}

// ── Public Entry Point ───────────────────────────────────────────────────────────

/// Execute a planned MTJ parametric sweep (`IvSweep`, `BiasCurrentSweep`, or `RfFrequencySweep`).
pub fn run_planned_mtj_sweep(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    on_step: Option<&mut (dyn FnMut(StepUpdate) -> StepAction + Send)>,
) -> Result<RunResult, RunError> {
    let target = match &plan.backend_plan {
        BackendPlanIR::FdmMultilayer(ref multilayer) => MtjSweepTargetPlan::Fdm(multilayer),
        BackendPlanIR::Fem(ref fem)
            if fem
                .mtj_interfaces
                .as_ref()
                .and_then(|m| m.tunnel_transport.as_ref())
                .is_some() =>
        {
            MtjSweepTargetPlan::Fem(fem)
        }
        _ => {
            return Err(RunError {
                message: format!(
                    "MTJ sweep study '{}' requires an accepted FdmMultilayer FP64 or FEM FP64 MTJ execution plan",
                    match &problem.study {
                        StudyIR::IvSweep { .. } => "iv_sweep",
                        StudyIR::BiasCurrentSweep { .. } => "bias_current_sweep",
                        StudyIR::RfFrequencySweep { .. } => "rf_frequency_sweep",
                        _ => "unknown",
                    }
                ),
            });
        }
    };
    fs::create_dir_all(output_dir).map_err(|e| RunError {
        message: format!(
            "Failed to create MTJ sweep output directory '{}': {e}",
            output_dir.display()
        ),
    })?;

    match &problem.study {
        StudyIR::IvSweep {
            mode,
            schedule,
            circuit_id,
            settle_policy,
            stop_on_breakdown_ratio,
            record_per_layer_magnetization,
            ..
        } => execute_iv_sweep(
            problem,
            plan,
            &target,
            *mode,
            schedule,
            circuit_id.as_deref(),
            settle_policy,
            *stop_on_breakdown_ratio,
            *record_per_layer_magnetization,
            until_seconds,
            output_dir,
            on_step,
        ),
        StudyIR::BiasCurrentSweep {
            currents_a,
            transient_discard_s,
            window_duration_s,
            circuit_id,
            record_psd,
            record_vortex_core,
            ..
        } => execute_bias_current_sweep(
            problem,
            plan,
            &target,
            currents_a,
            *transient_discard_s,
            *window_duration_s,
            circuit_id.as_deref(),
            *record_psd,
            *record_vortex_core,
            output_dir,
            on_step,
        ),
        StudyIR::RfFrequencySweep {
            frequencies_hz,
            rf_power_dbm,
            circuit_id,
            field_vector_t,
            field_schedule_t,
            dc_bias_current,
            transient_cycles,
            average_cycles,
            lockin_demodulation,
            record_spatial_fft_snapshots,
            ..
        } => execute_rf_frequency_sweep(
            problem,
            plan,
            &target,
            frequencies_hz,
            rf_power_dbm,
            circuit_id.as_deref(),
            *field_vector_t,
            field_schedule_t.as_deref(),
            *dc_bias_current,
            *transient_cycles,
            *average_cycles,
            *lockin_demodulation,
            *record_spatial_fft_snapshots,
            output_dir,
            on_step,
        ),
        _ => Err(RunError {
            message: "run_planned_mtj_sweep called with a non-MTJ-sweep StudyIR".to_string(),
        }),
    }
}

// ── Sweep 1: IvSweep ─────────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn execute_iv_sweep(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    target: &MtjSweepTargetPlan<'_>,
    mode: IvSweepModeIR,
    schedule: &[f64],
    circuit_id: Option<&str>,
    settle_policy: &str,
    stop_on_breakdown_ratio: f64,
    record_per_layer_magnetization: bool,
    until_seconds: f64,
    output_dir: &Path,
    mut on_step: Option<&mut (dyn FnMut(StepUpdate) -> StepAction + Send)>,
) -> Result<RunResult, RunError> {
    let base_circ = target.base_circuit(circuit_id)?;
    let initial_m = target.initial_m();
    let dt_s = target.resolve_dt(problem, 5.0e-13);
    let max_steps = problem
        .problem_meta
        .runtime_metadata
        .get("mtj_sweep_max_steps")
        .and_then(serde_json::Value::as_u64)
        .filter(|&n| n > 0)
        .unwrap_or_else(|| {
            if until_seconds.is_finite() && until_seconds > 0.0 {
                (until_seconds / dt_s).ceil().clamp(1.0, 20_000.0) as u64
            } else {
                500
            }
        });
    let torque_tol_apm = problem
        .problem_meta
        .runtime_metadata
        .get("mtj_sweep_torque_tol_apm")
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(50.0);
    let quasistatic_only = matches!(settle_policy, "quasistatic_instant" | "none");

    // Use WarnAndRecord inside the sweep session so both CPU and CUDA converge exact nonlinear
    // BDR (V, I, R, breakdown_ratio) at a tripping point while the sweep guardrail enforces
    // `stop_on_breakdown_ratio` before advancing magnetization past the breakdown boundary.
    let mut session = target.create_session(problem, false, None, true, true)?;
    let mode_label = match mode {
        IvSweepModeIR::Current => "current",
        IvSweepModeIR::Voltage => "voltage",
    };

    let mut points = Vec::with_capacity(schedule.len());
    let mut recorded_steps = Vec::with_capacity(schedule.len());
    let mut max_breakdown_ratio = 0.0_f64;
    let mut breakdown_halted = false;
    let mut cancelled = false;
    let mut completed_clean_count = 0usize;

    for (point_index, &source_value) in schedule.iter().enumerate() {
        let mut pt_circ = base_circ.clone();
        pt_circ.rf_enabled = false;
        pt_circ.rf_power_dbm = None;
        pt_circ.rf_v_th_peak_v = 0.0;
        pt_circ.dc_envelope = None;
        pt_circ.field_line_ext_current_a = None;
        pt_circ.field_line_ext_envelope = None;
        if source_value == 0.0 {
            pt_circ.dc_source_kind = MtjDcSourceKindIR::None;
            pt_circ.dc_bias_si = 0.0;
        } else {
            pt_circ.dc_source_kind = match mode {
                IvSweepModeIR::Current => MtjDcSourceKindIR::Current,
                IvSweepModeIR::Voltage => MtjDcSourceKindIR::Voltage,
            };
            pt_circ.dc_bias_si = source_value;
        }

        session.reconfigure_circuit(&pt_circ, None, true, true, 0.0, None, 0.0)?;

        // Check step-0 electrical state before evolving magnetization so a point that already
        // exceeds `stop_on_breakdown_ratio` halts cleanly without corrupting m.
        let mut stats = session.snapshot_observables(true)?;
        let mut settle_steps = 0u64;
        let mut converged = quasistatic_only;
        let mut tripped_here = stats
            .mtj_electrical
            .as_ref()
            .is_some_and(|e| e.mtj_breakdown_ratio >= stop_on_breakdown_ratio);

        if !quasistatic_only && !tripped_here {
            for s in 1..=max_steps {
                let step_stats = session.step(dt_s, false)?;
                settle_steps = s;
                let bd = step_stats
                    .mtj_electrical
                    .as_ref()
                    .map_or(0.0, |e| e.mtj_breakdown_ratio);
                stats = step_stats;
                if bd >= stop_on_breakdown_ratio {
                    tripped_here = true;
                    break;
                }
                if s >= 5 && stats.max_torque_Apm <= torque_tol_apm {
                    converged = true;
                    break;
                }
            }
            if !tripped_here && !converged {
                // Re-snapshot with vortex diagnostics enabled at the terminal point state.
                stats = session.snapshot_observables(true)?;
            } else {
                stats = session.snapshot_observables(true)?;
            }
        }

        let elec = stats
            .mtj_electrical
            .clone()
            .unwrap_or_default();
        let (max_barrier_v, _, _) = session.electrical_summary_detail()?;
        let per_layer_m_avg = if record_per_layer_magnetization {
            Some(session.per_layer_m_avg()?)
        } else {
            None
        };
        max_breakdown_ratio = max_breakdown_ratio.max(elec.mtj_breakdown_ratio);
        if elec.mtj_breakdown_ratio >= stop_on_breakdown_ratio {
            tripped_here = true;
        }

        let (pt_status, pt_diag) = if tripped_here {
            breakdown_halted = true;
            (
                "stopped_breakdown_guardrail".to_string(),
                Some(MTJ_BREAKDOWN_DIAGNOSTIC_CODE.to_string()),
            )
        } else {
            completed_clean_count += 1;
            ("completed".to_string(), None)
        };

        let vc = stats.vortex_core.as_ref();
        points.push(IvSweepPoint {
            point_index,
            mode: mode_label.to_string(),
            source_value,
            mtj_voltage_v: elec.mtj_voltage_v,
            mtj_current_a: elec.mtj_current_a,
            mtj_resistance_ohm: elec.mtj_resistance_ohm,
            mtj_conductance_s: elec.mtj_conductance_s,
            mtj_tmr: elec.mtj_tmr_ratio,
            mtj_joule_power_w: elec.mtj_joule_power_w,
            max_barrier_voltage_v: max_barrier_v,
            mtj_breakdown_ratio: elec.mtj_breakdown_ratio,
            status: pt_status,
            diagnostic_code: pt_diag,
            settle_steps,
            converged: converged && !tripped_here,
            m_avg: [stats.mx, stats.my, stats.mz],
            per_layer_m_avg,
            vortex_core_x_m: vc.map(|v| v.x_m),
            vortex_core_y_m: vc.map(|v| v.y_m),
            vortex_core_polarity: vc.map(|v| v.polarity),
            vortex_core_chirality: vc.map(|v| v.chirality),
            vortex_core_radius_m: vc.map(|v| v.core_radius_m),
            vortex_core_local_energy_j: vc.map(|v| v.core_local_energy_j),
            vortex_multi_core_detected: vc.map(|v| v.multi_core_detected),
        });
        recorded_steps.push(stats.clone());

        if let Some(cb) = on_step.as_deref_mut() {
            let action = emit_sweep_step_update(
                cb,
                stats,
                initial_m.len(),
                breakdown_halted || point_index + 1 == schedule.len(),
            );
            if matches!(action, StepAction::Stop) {
                cancelled = true;
                break;
            }
        }
        if breakdown_halted {
            break;
        }
    }

    let final_m = session.copy_final_m()?;
    let provenance = session.provenance()?;

    // Write iv_sweep_points.json and iv_sweep.zarr/observables/*
    write_json_pretty(&output_dir.join("iv_sweep_points.json"), &points)?;
    write_iv_sweep_zarr(&output_dir.join("iv_sweep.zarr"), &points)?;

    let (manifest_status, stop_reason, diag_code, run_status, completion) = if cancelled {
        (
            "cancelled".to_string(),
            Some("user_cancelled".to_string()),
            None,
            RunStatus::Cancelled,
            Some(StageCompletionIR {
                status: "cancelled".to_string(),
                converged: false,
                reason: Some(StageStopReason::UserCancelled),
                metric: None,
                metric_name: None,
                metric_value: None,
                threshold: None,
            }),
        )
    } else if breakdown_halted {
        (
            "stopped_breakdown_guardrail".to_string(),
            Some("breakdown_guardrail".to_string()),
            Some(MTJ_BREAKDOWN_DIAGNOSTIC_CODE.to_string()),
            RunStatus::Completed,
            Some(StageCompletionIR {
                status: "stopped_breakdown_guardrail".to_string(),
                converged: false,
                reason: Some(StageStopReason::BackendError),
                metric: None,
                metric_name: Some("mtj_breakdown_ratio".to_string()),
                metric_value: Some(max_breakdown_ratio),
                threshold: Some(stop_on_breakdown_ratio),
            }),
        )
    } else {
        (
            "completed".to_string(),
            None,
            None,
            RunStatus::Completed,
            Some(StageCompletionIR {
                status: "completed".to_string(),
                converged: true,
                reason: None,
                metric: None,
                metric_name: None,
                metric_value: None,
                threshold: None,
            }),
        )
    };

    let manifest = MtjSweepManifestV1 {
        schema_version: MTJ_SWEEP_MANIFEST_SCHEMA_VERSION.to_string(),
        study_kind: "iv_sweep".to_string(),
        circuit_id: Some(base_circ.id.clone()),
        status: manifest_status,
        stop_reason,
        diagnostic_code: diag_code,
        point_count: schedule.len(),
        completed_points: completed_clean_count,
        max_breakdown_ratio,
        zarr_store: "iv_sweep.zarr".to_string(),
        points_json: "iv_sweep_points.json".to_string(),
        execution_provenance: provenance.clone(),
    };
    write_json_pretty(&output_dir.join(MTJ_SWEEP_MANIFEST_FILENAME), &manifest)?;

    finalize_sweep_metadata_and_result(
        problem,
        plan,
        output_dir,
        initial_m,
        final_m,
        recorded_steps,
        run_status,
        completion,
        provenance,
    )
}

// ── Sweep 2: BiasCurrentSweep ────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn execute_bias_current_sweep(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    target: &MtjSweepTargetPlan<'_>,
    currents_a: &[f64],
    transient_discard_s: f64,
    window_duration_s: f64,
    circuit_id: Option<&str>,
    record_psd: bool,
    record_vortex_core: bool,
    output_dir: &Path,
    mut on_step: Option<&mut (dyn FnMut(StepUpdate) -> StepAction + Send)>,
) -> Result<RunResult, RunError> {
    let base_circ = target.base_circuit(circuit_id)?;
    let initial_m = target.initial_m();
    let dt_target = target.resolve_dt(problem, 5.0e-13);
    let mut session = target.create_session(problem, false, None, record_vortex_core, false)?;

    let zarr_root = output_dir.join("bias_current_sweep.zarr");
    write_zarr_group(
        &zarr_root,
        Some(&serde_json::json!({
            "schema_version": "mtj_bias_current_sweep_zarr.v1",
            "circuit_id": base_circ.id,
        })),
    )?;
    if record_psd {
        write_zarr_group(&zarr_root.join("psd"), None)?;
    }
    write_zarr_group(&zarr_root.join("traces"), None)?;

    let mut points = Vec::with_capacity(currents_a.len());
    let mut recorded_steps = Vec::with_capacity(currents_a.len());
    let mut max_breakdown_ratio = 0.0_f64;
    let mut cancelled = false;
    let z0 = if base_circ.z0_ohm.is_finite() && base_circ.z0_ohm > 0.0 {
        base_circ.z0_ohm
    } else {
        50.0
    };

    for (point_index, &current_a) in currents_a.iter().enumerate() {
        let mut pt_circ = base_circ.clone();
        pt_circ.rf_enabled = false;
        pt_circ.rf_power_dbm = None;
        pt_circ.rf_v_th_peak_v = 0.0;
        pt_circ.dc_envelope = None;
        pt_circ.field_line_ext_current_a = None;
        pt_circ.field_line_ext_envelope = None;
        if current_a == 0.0 {
            pt_circ.dc_source_kind = MtjDcSourceKindIR::None;
            pt_circ.dc_bias_si = 0.0;
        } else {
            pt_circ.dc_source_kind = MtjDcSourceKindIR::Current;
            pt_circ.dc_bias_si = current_a;
        }
        session.reconfigure_circuit(&pt_circ, None, true, true, 0.0, None, 0.0)?;

        // Phase A: discard initial transient.
        if transient_discard_s > 0.0 {
            let n_tr = (transient_discard_s / dt_target).ceil().max(1.0) as usize;
            let dt_tr = transient_discard_s / (n_tr as f64);
            for _ in 0..n_tr {
                let _ = session.step(dt_tr, false)?;
            }
        }

        // Phase B: uniform sampling window for PSD and vortex orbit diagnostics.
        let n_win_steps = (window_duration_s / dt_target).ceil().max(16.0) as usize;
        let sample_stride = (n_win_steps / 256).max(1);
        let n_samples = n_win_steps.div_ceil(sample_stride).max(16);
        let total_win_steps = n_samples * sample_stride;
        let dt_win = window_duration_s / (total_win_steps as f64);
        let dt_sample = dt_win * (sample_stride as f64);

        let mut trace_t = Vec::with_capacity(n_samples);
        let mut trace_v = Vec::with_capacity(n_samples);
        let mut trace_r = Vec::with_capacity(n_samples);
        let mut trace_i = Vec::with_capacity(n_samples);
        let mut trace_tmr = Vec::with_capacity(n_samples);
        let mut trace_pj = Vec::with_capacity(n_samples);
        let mut vortex_xy = Vec::<(f64, f64)>::with_capacity(n_samples);
        let mut pt_max_bd = 0.0_f64;
        let mut last_stats: Option<StepStats> = None;

        for step_idx in 1..=total_win_steps {
            let sample_due = step_idx % sample_stride == 0;
            let stats = session.step(dt_win, sample_due && record_vortex_core)?;
            if sample_due {
                let elec = stats.mtj_electrical.clone().unwrap_or_default();
                trace_t.push(stats.time);
                trace_v.push(elec.mtj_voltage_v);
                trace_r.push(elec.mtj_resistance_ohm);
                trace_i.push(elec.mtj_current_a);
                trace_tmr.push(elec.mtj_tmr_ratio);
                trace_pj.push(elec.mtj_joule_power_w);
                pt_max_bd = pt_max_bd.max(elec.mtj_breakdown_ratio);
                if let Some(ref vc) = stats.vortex_core {
                    if vc.polarity != 0 && vc.x_m.is_finite() && vc.y_m.is_finite() {
                        vortex_xy.push((vc.x_m, vc.y_m));
                    }
                }
                last_stats = Some(stats);
            }
        }

        let final_stats = match last_stats {
            Some(s) => s,
            None => session.snapshot_observables(record_vortex_core)?,
        };
        let n_f = trace_v.len().max(1) as f64;
        let v_mtj_mean_v = trace_v.iter().sum::<f64>() / n_f;
        let v_var = trace_v
            .iter()
            .map(|&v| {
                let dv = v - v_mtj_mean_v;
                dv * dv
            })
            .sum::<f64>()
            / n_f;
        let v_rms_v = v_var.max(0.0).sqrt();
        let r_mean = trace_r.iter().sum::<f64>() / n_f;
        let tmr_mean = trace_tmr.iter().sum::<f64>() / n_f;
        let pj_mean = trace_pj.iter().sum::<f64>() / n_f;
        max_breakdown_ratio = max_breakdown_ratio.max(pt_max_bd);

        let (freqs_hz, psd_v2_hz, f_peak_hz, delta_f_fwhm_hz) =
            compute_hann_one_sided_psd(&trace_v, dt_sample);
        let p_rf_w = (v_rms_v * v_rms_v) / z0;
        let mean_orbit_radius_m = compute_mean_orbit_radius(&vortex_xy);

        // Write per-point Zarr trace & PSD groups.
        let trace_dir = zarr_root.join("traces").join(format!("pt_{point_index}"));
        write_zarr_group(
            &trace_dir,
            Some(&serde_json::json!({
                "point_index": point_index,
                "current_a": current_a,
                "dt_sample_s": dt_sample,
            })),
        )?;
        write_zarr_f64_1d(&trace_dir.join("time_s"), &trace_t, None)?;
        write_zarr_f64_1d(&trace_dir.join("mtj_voltage_v"), &trace_v, None)?;
        write_zarr_f64_1d(&trace_dir.join("mtj_resistance_ohm"), &trace_r, None)?;
        write_zarr_f64_1d(&trace_dir.join("mtj_current_a"), &trace_i, None)?;

        if record_psd {
            let psd_dir = zarr_root.join("psd").join(format!("pt_{point_index}"));
            write_zarr_group(
                &psd_dir,
                Some(&serde_json::json!({
                    "point_index": point_index,
                    "current_a": current_a,
                    "window": "hann",
                    "dt_sample_s": dt_sample,
                    "f_peak_hz": f_peak_hz,
                    "delta_f_fwhm_hz": delta_f_fwhm_hz,
                })),
            )?;
            write_zarr_f64_1d(&psd_dir.join("frequencies_hz"), &freqs_hz, None)?;
            write_zarr_f64_1d(&psd_dir.join("psd_v2_per_hz"), &psd_v2_hz, None)?;
        }

        let per_layer_m_avg = Some(session.per_layer_m_avg()?);
        let vc = final_stats.vortex_core.as_ref();
        points.push(BiasCurrentSweepPoint {
            point_index,
            current_a,
            v_mtj_mean_v,
            v_rms_v,
            mtj_resistance_ohm: r_mean,
            mtj_tmr: tmr_mean,
            mtj_joule_power_w: pj_mean,
            mtj_breakdown_ratio: pt_max_bd,
            f_peak_hz,
            delta_f_fwhm_hz,
            p_rf_w,
            mean_orbit_radius_m,
            status: "completed".to_string(),
            diagnostic_code: None,
            m_avg: [final_stats.mx, final_stats.my, final_stats.mz],
            per_layer_m_avg,
            vortex_core_x_m: vc.map(|v| v.x_m),
            vortex_core_y_m: vc.map(|v| v.y_m),
            vortex_core_polarity: vc.map(|v| v.polarity),
            vortex_core_chirality: vc.map(|v| v.chirality),
            vortex_core_radius_m: vc.map(|v| v.core_radius_m),
            vortex_core_local_energy_j: vc.map(|v| v.core_local_energy_j),
            vortex_multi_core_detected: vc.map(|v| v.multi_core_detected),
        });
        recorded_steps.push(final_stats.clone());

        if let Some(cb) = on_step.as_deref_mut() {
            let action = emit_sweep_step_update(
                cb,
                final_stats,
                initial_m.len(),
                point_index + 1 == currents_a.len(),
            );
            if matches!(action, StepAction::Stop) {
                cancelled = true;
                break;
            }
        }
    }

    let final_m = session.copy_final_m()?;
    let provenance = session.provenance()?;

    write_json_pretty(&output_dir.join("bias_current_sweep_points.json"), &points)?;
    write_bias_current_sweep_zarr_observables(&zarr_root, &points)?;

    let (status_label, run_status, completion) = if cancelled {
        (
            "cancelled".to_string(),
            RunStatus::Cancelled,
            Some(StageCompletionIR {
                status: "cancelled".to_string(),
                converged: false,
                reason: Some(StageStopReason::UserCancelled),
                metric: None,
                metric_name: None,
                metric_value: None,
                threshold: None,
            }),
        )
    } else {
        (
            "completed".to_string(),
            RunStatus::Completed,
            Some(StageCompletionIR {
                status: "completed".to_string(),
                converged: true,
                reason: None,
                metric: None,
                metric_name: None,
                metric_value: None,
                threshold: None,
            }),
        )
    };

    let manifest = MtjSweepManifestV1 {
        schema_version: MTJ_SWEEP_MANIFEST_SCHEMA_VERSION.to_string(),
        study_kind: "bias_current_sweep".to_string(),
        circuit_id: Some(base_circ.id.clone()),
        status: status_label,
        stop_reason: cancelled.then(|| "user_cancelled".to_string()),
        diagnostic_code: None,
        point_count: currents_a.len(),
        completed_points: points.len(),
        max_breakdown_ratio,
        zarr_store: "bias_current_sweep.zarr".to_string(),
        points_json: "bias_current_sweep_points.json".to_string(),
        execution_provenance: provenance.clone(),
    };
    write_json_pretty(&output_dir.join(MTJ_SWEEP_MANIFEST_FILENAME), &manifest)?;

    finalize_sweep_metadata_and_result(
        problem,
        plan,
        output_dir,
        initial_m,
        final_m,
        recorded_steps,
        run_status,
        completion,
        provenance,
    )
}

// ── Sweep 3: RfFrequencySweep (Spin-Diode & Spatial FFT) ─────────────────────────

#[allow(clippy::too_many_arguments)]
fn execute_rf_frequency_sweep(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    target: &MtjSweepTargetPlan<'_>,
    frequencies_hz: &[f64],
    rf_power_dbm: &RfPowerSpecIR,
    circuit_id: Option<&str>,
    field_vector_t: Option<[f64; 3]>,
    field_schedule_t: Option<&[[f64; 3]]>,
    dc_bias_current: f64,
    transient_cycles: usize,
    average_cycles: usize,
    _lockin_demodulation: bool,
    record_spatial_fft_snapshots: bool,
    output_dir: &Path,
    mut on_step: Option<&mut (dyn FnMut(StepUpdate) -> StepAction + Send)>,
) -> Result<RunResult, RunError> {
    let base_circ = target.base_circuit(circuit_id)?;
    let initial_m = target.initial_m();
    let dt_target = target.resolve_dt(problem, 5.0e-13);
    let snapshots_per_cycle = problem
        .problem_meta
        .runtime_metadata
        .get("mtj_sweep_snapshots_per_cycle")
        .and_then(serde_json::Value::as_u64)
        .filter(|&k| k >= 2)
        .map(|k| k as usize)
        .unwrap_or(8);

    let default_field_t = target.default_field_t();
    let fields_t: Vec<[f64; 3]> = if let Some(sched) = field_schedule_t {
        sched.to_vec()
    } else if let Some(vec_t) = field_vector_t {
        vec![vec_t]
    } else {
        vec![default_field_t]
    };
    let powers_dbm: Vec<f64> = match rf_power_dbm {
        RfPowerSpecIR::Scalar(p) => vec![*p],
        RfPowerSpecIR::List(v) => v.clone(),
    };

    let mut schedule_points = Vec::with_capacity(
        fields_t.len() * powers_dbm.len() * frequencies_hz.len(),
    );
    for &h_t in &fields_t {
        for &p_dbm in &powers_dbm {
            for &f_hz in frequencies_hz {
                schedule_points.push((h_t, p_dbm, f_hz));
            }
        }
    }

    let mut session = target.create_session(problem, false, None, true, false)?;
    let (fl_label, fl_grid_opt, fl_layer_idx_opt, fl_positions_opt) = session.fl_snapshot_spec();

    let zarr_root = output_dir.join("spin_diode_sweep.zarr");
    write_zarr_group(
        &zarr_root,
        Some(&serde_json::json!({
            "schema_version": "mtj_spin_diode_sweep_zarr.v1",
            "circuit_id": base_circ.id,
        })),
    )?;
    if record_spatial_fft_snapshots {
        write_zarr_group(&zarr_root.join("snapshots"), None)?;
    }

    let mut points = Vec::with_capacity(schedule_points.len());
    let mut recorded_steps = Vec::with_capacity(schedule_points.len());
    let mut max_breakdown_ratio = 0.0_f64;
    let mut cancelled = false;
    let total_points = schedule_points.len();

    for (point_index, (field_t, p_dbm, f_hz)) in schedule_points.into_iter().enumerate() {
        let h_ext_am = [
            field_t[0] / crate::MU0,
            field_t[1] / crate::MU0,
            field_t[2] / crate::MU0,
        ];
        let p_inc_w = 10.0_f64.powf((p_dbm - 30.0) / 10.0);
        let z0 = if base_circ.z0_ohm.is_finite() && base_circ.z0_ohm > 0.0 {
            base_circ.z0_ohm
        } else {
            50.0
        };
        let v_th_peak_v = (8.0 * z0 * p_inc_w).sqrt();

        // Compute optional DC baseline voltage at the operating point before enabling RF so
        // V_rec = <V_mtj> - V_dc_baseline removes ohmic DC drop under active DC bias.
        let v_dc_baseline_v = if dc_bias_current != 0.0 {
            let mut dc_circ = base_circ.clone();
            dc_circ.dc_source_kind = MtjDcSourceKindIR::Current;
            dc_circ.dc_bias_si = dc_bias_current;
            dc_circ.dc_envelope = None;
            dc_circ.rf_enabled = false;
            dc_circ.rf_power_dbm = None;
            dc_circ.rf_v_th_peak_v = 0.0;
            dc_circ.field_line_ext_current_a = None;
            dc_circ.field_line_ext_envelope = None;
            session.reconfigure_circuit(&dc_circ, Some(h_ext_am), true, true, 0.0, None, 0.0)?;
            let dc_snap = session.snapshot_observables(false)?;
            dc_snap
                .mtj_electrical
                .as_ref()
                .map_or(0.0, |e| e.mtj_voltage_v)
        } else {
            0.0
        };

        // Exact integer cycle subdivision so t_0, every uniform spatial FFT snapshot timestamp,
        // and t_end land on exact integer step boundaries identically on CPU and CUDA.
        let period_s = 1.0 / f_hz;
        let snap_k = if record_spatial_fft_snapshots {
            snapshots_per_cycle.max(2)
        } else {
            1
        };
        let dt_snap = period_s / (snap_k as f64);
        let substeps_per_snap = ((dt_snap / dt_target).ceil().max(1.0) as usize)
            .max(24usize.div_ceil(snap_k));
        let steps_per_cycle = substeps_per_snap * snap_k;
        let dt_step = period_s / (steps_per_cycle as f64);

        let t_base = session.current_time();
        let t_0 = t_base + (transient_cycles as f64) * period_s;
        let t_end = t_0 + (average_cycles as f64) * period_s;
        let rf_phase_rad =
            (base_circ.rf_phase_rad - 2.0 * PI * f_hz * t_base).rem_euclid(2.0 * PI);

        let mut pt_circ = base_circ.clone();
        pt_circ.dc_source_kind = if dc_bias_current != 0.0 {
            MtjDcSourceKindIR::Current
        } else {
            MtjDcSourceKindIR::None
        };
        pt_circ.dc_bias_si = dc_bias_current;
        pt_circ.dc_envelope = None;
        pt_circ.rf_enabled = true;
        pt_circ.rf_power_dbm = Some(p_dbm);
        pt_circ.rf_v_th_peak_v = v_th_peak_v;
        pt_circ.rf_frequency_hz = f_hz;
        pt_circ.rf_phase_rad = rf_phase_rad;
        pt_circ.field_line_ext_current_a = None;
        pt_circ.field_line_ext_envelope = None;

        session.reconfigure_circuit(
            &pt_circ,
            Some(h_ext_am),
            true,
            true,
            t_0,
            Some(t_end),
            v_dc_baseline_v,
        )?;

        // Phase A: transient cycles before lock-in accumulation window [t_0, t_end].
        let transient_steps = transient_cycles * steps_per_cycle;
        for _ in 0..transient_steps {
            let _ = session.step(dt_step, false)?;
        }

        // Phase B: exact integer-cycle lock-in averaging window + optional uniform snapshots.
        let avg_steps = average_cycles * steps_per_cycle;
        let mut snap_timestamps = Vec::<f64>::new();
        let mut snap_m_flat = Vec::<f64>::new();
        if record_spatial_fft_snapshots {
            let frame_m = session.copy_fl_m_for_snapshot()?;
            snap_timestamps.push(session.current_time());
            for v in &frame_m {
                snap_m_flat.extend_from_slice(v);
            }
        }

        let mut pt_max_bd = 0.0_f64;
        for s in 1..=avg_steps {
            let step_stats = session.step(dt_step, false)?;
            if let Some(ref e) = step_stats.mtj_electrical {
                pt_max_bd = pt_max_bd.max(e.mtj_breakdown_ratio);
            }
            if record_spatial_fft_snapshots && s < avg_steps && (s % substeps_per_snap == 0) {
                let frame_m = session.copy_fl_m_for_snapshot()?;
                snap_timestamps.push(session.current_time());
                for v in &frame_m {
                    snap_m_flat.extend_from_slice(v);
                }
            }
        }

        let final_stats = session.snapshot_observables(true)?;
        let elec = final_stats.mtj_electrical.clone().unwrap_or_default();
        pt_max_bd = pt_max_bd.max(elec.mtj_breakdown_ratio);
        max_breakdown_ratio = max_breakdown_ratio.max(pt_max_bd);
        let (_, lockin_weight_s, _) = session.electrical_summary_detail()?;

        // Passive RF-to-DC power conversion efficiency (docs/physics/1040 §2.2): defined only
        // for zero DC bias and finite positive load resistance R_L (0.0 for open circuit or active bias).
        let rf_to_dc_efficiency = if dc_bias_current == 0.0 && p_inc_w > 0.0 {
            pt_circ
                .r_load_ohm
                .filter(|&rl| rl.is_finite() && rl > 0.0)
                .map_or(0.0, |rl| {
                    let v_rec = elec.spin_diode_rectified_voltage_v;
                    (v_rec * v_rec) / (rl * p_inc_w)
                })
        } else {
            0.0
        };

        let snapshot_zarr_group = if record_spatial_fft_snapshots && !snap_timestamps.is_empty() {
            let group_rel = format!("snapshots/pt_{point_index}");
            let snap_dir = zarr_root.join(&group_rel);
            let n_t = snap_timestamps.len();
            if let (Some(fl_grid), Some(fl_layer_idx)) = (fl_grid_opt, fl_layer_idx_opt) {
                let [nx, ny, nz] = [
                    fl_grid[0] as usize,
                    fl_grid[1] as usize,
                    fl_grid[2] as usize,
                ];
                write_zarr_group(
                    &snap_dir,
                    Some(&serde_json::json!({
                        "point_index": point_index,
                        "frequency_hz": f_hz,
                        "rf_power_dbm": p_dbm,
                        "field_vector_t": field_t,
                        "layer_index": fl_layer_idx,
                        "grid_xyz": [nx, ny, nz],
                        "dt_snapshot_s": dt_snap,
                    })),
                )?;
                write_zarr_f64_1d(&snap_dir.join("timestamps_s"), &snap_timestamps, None)?;
                write_zarr_f64_nd(
                    &snap_dir.join("m"),
                    &[n_t, nz, ny, nx, 3],
                    &snap_m_flat,
                    Some(&serde_json::json!({
                        "axes": ["t", "z", "y", "x", "component"],
                        "layer_index": fl_layer_idx,
                    })),
                )?;
            } else if let Some(ref positions) = fl_positions_opt {
                let n_nodes = positions.len();
                let mut flat_pos = Vec::with_capacity(n_nodes * 3);
                for p in positions {
                    flat_pos.extend_from_slice(p);
                }
                write_zarr_group(
                    &snap_dir,
                    Some(&serde_json::json!({
                        "point_index": point_index,
                        "frequency_hz": f_hz,
                        "rf_power_dbm": p_dbm,
                        "field_vector_t": field_t,
                        "layer_id": fl_label,
                        "node_count": n_nodes,
                        "dt_snapshot_s": dt_snap,
                    })),
                )?;
                write_zarr_f64_1d(&snap_dir.join("timestamps_s"), &snap_timestamps, None)?;
                write_zarr_f64_nd(&snap_dir.join("node_positions_m"), &[n_nodes, 3], &flat_pos, None)?;
                write_zarr_f64_nd(
                    &snap_dir.join("m"),
                    &[n_t, n_nodes, 3],
                    &snap_m_flat,
                    Some(&serde_json::json!({
                        "axes": ["t", "node", "component"],
                        "layer_id": fl_label,
                    })),
                )?;
            }
            Some(group_rel)
        } else {
            None
        };

        let vc = final_stats.vortex_core.as_ref();
        points.push(SpinDiodeSweepPoint {
            point_index,
            frequency_hz: f_hz,
            rf_power_dbm: p_dbm,
            rf_power_w: p_inc_w,
            field_vector_t: field_t,
            dc_bias_current_a: dc_bias_current,
            spin_diode_rectified_voltage_v: elec.spin_diode_rectified_voltage_v,
            spin_diode_in_phase_v: elec.spin_diode_in_phase_v,
            spin_diode_quadrature_v: elec.spin_diode_quadrature_v,
            spin_diode_sensitivity_v_per_w: elec.spin_diode_sensitivity_v_per_w,
            rf_to_dc_efficiency,
            mtj_resistance_ohm: elec.mtj_resistance_ohm,
            mtj_tmr: elec.mtj_tmr_ratio,
            mtj_breakdown_ratio: pt_max_bd,
            lockin_window_start_s: t_0,
            lockin_window_end_s: t_end,
            lockin_weight_s,
            steps_per_cycle,
            status: "completed".to_string(),
            diagnostic_code: None,
            snapshot_zarr_group,
            vortex_core_x_m: vc.map(|v| v.x_m),
            vortex_core_y_m: vc.map(|v| v.y_m),
            vortex_core_polarity: vc.map(|v| v.polarity),
            vortex_core_chirality: vc.map(|v| v.chirality),
            vortex_core_radius_m: vc.map(|v| v.core_radius_m),
            vortex_core_local_energy_j: vc.map(|v| v.core_local_energy_j),
            vortex_multi_core_detected: vc.map(|v| v.multi_core_detected),
        });
        recorded_steps.push(final_stats.clone());

        if let Some(cb) = on_step.as_deref_mut() {
            let action = emit_sweep_step_update(
                cb,
                final_stats,
                initial_m.len(),
                point_index + 1 == total_points,
            );
            if matches!(action, StepAction::Stop) {
                cancelled = true;
                break;
            }
        }
    }

    let final_m = session.copy_final_m()?;
    let provenance = session.provenance()?;

    write_json_pretty(&output_dir.join("spin_diode_sweep_points.json"), &points)?;
    write_spin_diode_sweep_zarr_observables(&zarr_root, &points)?;

    let (status_label, run_status, completion) = if cancelled {
        (
            "cancelled".to_string(),
            RunStatus::Cancelled,
            Some(StageCompletionIR {
                status: "cancelled".to_string(),
                converged: false,
                reason: Some(StageStopReason::UserCancelled),
                metric: None,
                metric_name: None,
                metric_value: None,
                threshold: None,
            }),
        )
    } else {
        (
            "completed".to_string(),
            RunStatus::Completed,
            Some(StageCompletionIR {
                status: "completed".to_string(),
                converged: true,
                reason: None,
                metric: None,
                metric_name: None,
                metric_value: None,
                threshold: None,
            }),
        )
    };

    let manifest = MtjSweepManifestV1 {
        schema_version: MTJ_SWEEP_MANIFEST_SCHEMA_VERSION.to_string(),
        study_kind: "rf_frequency_sweep".to_string(),
        circuit_id: Some(base_circ.id.clone()),
        status: status_label,
        stop_reason: cancelled.then(|| "user_cancelled".to_string()),
        diagnostic_code: None,
        point_count: total_points,
        completed_points: points.len(),
        max_breakdown_ratio,
        zarr_store: "spin_diode_sweep.zarr".to_string(),
        points_json: "spin_diode_sweep_points.json".to_string(),
        execution_provenance: provenance.clone(),
    };
    write_json_pretty(&output_dir.join(MTJ_SWEEP_MANIFEST_FILENAME), &manifest)?;

    finalize_sweep_metadata_and_result(
        problem,
        plan,
        output_dir,
        initial_m,
        final_m,
        recorded_steps,
        run_status,
        completion,
        provenance,
    )
}

// ── Shared Sweep Helpers ─────────────────────────────────────────────────────────

pub(crate) fn resolve_sweep_dt(
    problem: &ProblemIR,
    plan: &FdmMultilayerPlanIR,
    dt_cap_s: f64,
) -> f64 {
    if let Some(dt) = problem
        .problem_meta
        .runtime_metadata
        .get("mtj_sweep_dt_s")
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        return dt;
    }
    if let Some(dt) = plan.fixed_timestep.filter(|v| v.is_finite() && *v > 0.0) {
        return dt;
    }
    compute_cfl_safe_heun_dt(plan, dt_cap_s)
}

fn compute_fem_cfl_safe_rk4_dt(plan: &FemPlanIR, dt_cap_s: f64) -> f64 {
    if !plan.enable_exchange {
        return dt_cap_s;
    }
    let mut h_min_sq = f64::INFINITY;
    for elem_idx in 0..plan.mesh.cell_count() {
        let marker = plan.mesh.element_markers.get(elem_idx).copied().unwrap_or(0);
        if marker == 0 {
            continue;
        }
        let elem_ms = plan
            .ms_element_field
            .as_ref()
            .and_then(|ms| ms.get(elem_idx).copied())
            .unwrap_or(plan.material.saturation_magnetisation);
        if !(elem_ms > 0.0 && elem_ms.is_finite()) {
            continue;
        }
        let Some(nodes) = plan.mesh.cells.item_nodes(elem_idx) else {
            continue;
        };
        for a in 0..nodes.len() {
            let Some(&pa) = plan.mesh.nodes.get(nodes[a] as usize) else {
                continue;
            };
            for &nb in &nodes[(a + 1)..] {
                let Some(&pb) = plan.mesh.nodes.get(nb as usize) else {
                    continue;
                };
                let dx = pa[0] - pb[0];
                let dy = pa[1] - pb[1];
                let dz = pa[2] - pb[2];
                let d_sq = dx * dx + dy * dy + dz * dz;
                if d_sq > 0.0 && d_sq.is_finite() {
                    h_min_sq = h_min_sq.min(d_sq);
                }
            }
        }
    }
    let h_min = h_min_sq.sqrt();
    let mut max_a_over_mu0_ms = 0.0_f64;
    if plan.material.saturation_magnetisation > 0.0 && plan.material.exchange_stiffness > 0.0 {
        max_a_over_mu0_ms = max_a_over_mu0_ms.max(
            plan.material.exchange_stiffness
                / (crate::MU0 * plan.material.saturation_magnetisation),
        );
    }
    for rm in &plan.region_materials {
        if rm.material.saturation_magnetisation > 0.0 && rm.material.exchange_stiffness > 0.0 {
            max_a_over_mu0_ms = max_a_over_mu0_ms.max(
                rm.material.exchange_stiffness
                    / (crate::MU0 * rm.material.saturation_magnetisation),
            );
        }
    }
    if h_min.is_finite() && h_min > 0.0 && max_a_over_mu0_ms > 0.0 {
        let omega_est = plan.gyromagnetic_ratio * 12.0 * max_a_over_mu0_ms / (h_min * h_min);
        if omega_est.is_finite() && omega_est > 0.0 {
            return (1.4 / omega_est).clamp(1.0e-16, dt_cap_s);
        }
    }
    dt_cap_s
}

pub(crate) fn resolve_fem_sweep_dt(
    problem: &ProblemIR,
    plan: &FemPlanIR,
    dt_cap_s: f64,
) -> f64 {
    if let Some(dt) = problem
        .problem_meta
        .runtime_metadata
        .get("mtj_sweep_dt_s")
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        return dt;
    }
    if let Some(dt) = plan.fixed_timestep.filter(|v| v.is_finite() && *v > 0.0) {
        return dt;
    }
    let dt_cfl = compute_fem_cfl_safe_rk4_dt(plan, dt_cap_s);
    if let Some(dt) = plan
        .adaptive_timestep
        .as_ref()
        .and_then(|a| a.dt_initial)
        .filter(|v| v.is_finite() && *v > 0.0)
    {
        return dt.min(dt_cfl);
    }
    dt_cfl
}

fn resolve_fem_base_circuit(
    fem: &FemPlanIR,
    circuit_id: Option<&str>,
) -> Result<ResolvedFdmExternalCircuitIR, RunError> {
    let Some(circ) = fem
        .mtj_interfaces
        .as_ref()
        .and_then(|m| m.tunnel_transport.as_ref())
        .and_then(|tr| tr.external_circuit.as_ref())
    else {
        return Err(RunError {
            message: "FEM MTJ sweep requires a resolved ExternalCircuit in FemPlanIR".to_string(),
        });
    };
    if let Some(cid) = circuit_id {
        if circ.id != cid && circ.id != "__implicit_4t_probe__" {
            return Err(RunError {
                message: format!(
                    "MTJ sweep requested circuit_id='{cid}' but FEM plan resolved '{}'",
                    circ.id
                ),
            });
        }
    }
    Ok(circ.clone())
}

fn resolve_base_circuit(
    multilayer: &FdmMultilayerPlanIR,
    circuit_id: Option<&str>,
) -> Result<ResolvedFdmExternalCircuitIR, RunError> {
    let Some(ref circ) = multilayer.mtj_circuit else {
        return Err(RunError {
            message: "MTJ sweep requires a resolved ExternalCircuit in FdmMultilayerPlanIR"
                .to_string(),
        });
    };
    if let Some(cid) = circuit_id {
        if circ.id != cid && circ.id != "__implicit_4t_probe__" {
            return Err(RunError {
                message: format!(
                    "MTJ sweep requested circuit_id='{cid}' but plan resolved '{}'",
                    circ.id
                ),
            });
        }
    }
    Ok(circ.clone())
}

fn flatten_initial_m(multilayer: &FdmMultilayerPlanIR) -> Vec<[f64; 3]> {
    multilayer
        .layers
        .iter()
        .flat_map(|layer| layer.initial_magnetization.iter().copied())
        .collect()
}

fn emit_sweep_step_update(
    cb: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    stats: StepStats,
    cell_count: usize,
    finished: bool,
) -> StepAction {
    cb(StepUpdate {
        coupled_checkpoint: None,
        stats,
        grid: [cell_count as u32, 1, 1],
        fem_mesh_generation_id: None,
        magnetization: None,
        preview_field: None,
        cached_preview_fields: None,
        hysteresis_field_m_t: None,
        hysteresis_point_index: None,
        hysteresis_settle_step_index: None,
        hysteresis_settle_step_kind: None,
        hysteresis_settle_step_method: None,
        scalar_row_due: true,
        terminal_field_snapshot: false,
        finished,
        magnetization_carrier: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn finalize_sweep_metadata_and_result(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    output_dir: &Path,
    initial_magnetization: Vec<[f64; 3]>,
    final_magnetization: Vec<[f64; 3]>,
    steps: Vec<StepStats>,
    status: RunStatus,
    completion: Option<StageCompletionIR>,
    provenance: ExecutionProvenance,
) -> Result<RunResult, RunError> {
    let mut executed = ExecutedRun {
        result: RunResult {
            status,
            steps,
            final_magnetization,
            completion,
        },
        initial_magnetization,
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts: Vec::new(),
        provenance,
    };
    crate::attach_plan_integrator_resolution(&mut executed, plan);
    crate::physics_graph_execution::attach_executed_module_ids(problem, &mut executed)?;
    crate::artifacts::write_artifacts(output_dir, problem, plan, &executed, None).map_err(
        |error| RunError {
            message: format!("Failed to write MTJ sweep metadata artifacts: {error}"),
        },
    )?;
    Ok(executed.result)
}

// ── Signal Processing Helpers (1040 §2.5) ────────────────────────────────────────

fn compute_hann_one_sided_psd(signal: &[f64], dt_s: f64) -> (Vec<f64>, Vec<f64>, f64, f64) {
    let n = signal.len();
    if n < 2 || !dt_s.is_finite() || dt_s <= 0.0 {
        return (vec![0.0], vec![0.0], 0.0, 0.0);
    }
    let n_f = n as f64;
    let mean = signal.iter().sum::<f64>() / n_f;
    let mut windowed = Vec::with_capacity(n);
    let mut u_sum = 0.0_f64;
    for (i, &v) in signal.iter().enumerate() {
        let w = 0.5 * (1.0 - (2.0 * PI * (i as f64) / ((n - 1) as f64)).cos());
        windowed.push((v - mean) * w);
        u_sum += w * w;
    }
    if u_sum <= 0.0 {
        u_sum = 1.0;
    }

    let n_bins = n / 2 + 1;
    let df_hz = 1.0 / (n_f * dt_s);
    let mut freqs_hz = Vec::with_capacity(n_bins);
    let mut psd = Vec::with_capacity(n_bins);
    for k in 0..n_bins {
        let f_hz = (k as f64) * df_hz;
        let mut re = 0.0_f64;
        let mut im = 0.0_f64;
        for (idx, &val) in windowed.iter().enumerate() {
            let phi = -2.0 * PI * (k as f64) * (idx as f64) / n_f;
            let (s, c) = phi.sin_cos();
            re += val * c;
            im += val * s;
        }
        let scale = if k == 0 || (n % 2 == 0 && k == n / 2) {
            1.0
        } else {
            2.0
        };
        let s_v = (scale * dt_s / u_sum) * (re * re + im * im);
        freqs_hz.push(f_hz);
        psd.push(if s_v.is_finite() { s_v } else { 0.0 });
    }

    let mut peak_bin = 0usize;
    let mut peak_val = 0.0_f64;
    for (k, &val) in psd.iter().enumerate().skip(1) {
        if val > peak_val {
            peak_val = val;
            peak_bin = k;
        }
    }
    if peak_bin == 0 || peak_val <= 0.0 {
        return (freqs_hz, psd, 0.0, 0.0);
    }
    let f_peak_hz = freqs_hz[peak_bin];
    let half = 0.5 * peak_val;

    // Linear interpolation for left & right half-maximum crossings.
    let mut f_left = freqs_hz[peak_bin];
    for k in (1..=peak_bin).rev() {
        if psd[k - 1] <= half && psd[k] >= half {
            let denom = (psd[k] - psd[k - 1]).max(1.0e-300);
            let frac = (half - psd[k - 1]) / denom;
            f_left = freqs_hz[k - 1] + frac * df_hz;
            break;
        }
        f_left = freqs_hz[k - 1];
    }
    let mut f_right = freqs_hz[peak_bin];
    for k in peak_bin..(n_bins - 1) {
        if psd[k] >= half && psd[k + 1] <= half {
            let denom = (psd[k] - psd[k + 1]).max(1.0e-300);
            let frac = (psd[k] - half) / denom;
            f_right = freqs_hz[k] + frac * df_hz;
            break;
        }
        f_right = freqs_hz[k + 1];
    }
    let fwhm_hz = (f_right - f_left).max(0.0);
    (freqs_hz, psd, f_peak_hz, fwhm_hz)
}

fn compute_mean_orbit_radius(xy: &[(f64, f64)]) -> f64 {
    if xy.is_empty() {
        return 0.0;
    }
    let n = xy.len() as f64;
    let cx = xy.iter().map(|p| p.0).sum::<f64>() / n;
    let cy = xy.iter().map(|p| p.1).sum::<f64>() / n;
    xy.iter()
        .map(|&(x, y)| ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt())
        .sum::<f64>()
        / n
}

// ── Zarr v2 Writers (shared with hysteresis.rs) ──────────────────────────────────

fn write_json_pretty<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), RunError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| RunError {
            message: format!("Failed to create directory '{}': {e}", parent.display()),
        })?;
    }
    let json = serde_json::to_string_pretty(value).map_err(|e| RunError {
        message: format!("Failed to serialize '{}': {e}", path.display()),
    })?;
    fs::write(path, json).map_err(|e| RunError {
        message: format!("Failed to write '{}': {e}", path.display()),
    })
}

pub(crate) fn write_zarr_group(
    dir: &Path,
    attrs: Option<&serde_json::Value>,
) -> Result<(), RunError> {
    fs::create_dir_all(dir).map_err(|e| RunError {
        message: format!("Failed to create Zarr group '{}': {e}", dir.display()),
    })?;
    write_json_pretty(&dir.join(".zgroup"), &serde_json::json!({ "zarr_format": 2 }))?;
    let zattrs = attrs.cloned().unwrap_or_else(|| serde_json::json!({}));
    write_json_pretty(&dir.join(".zattrs"), &zattrs)
}

pub(crate) fn write_zarr_f64_1d(
    dir: &Path,
    data: &[f64],
    attrs: Option<&serde_json::Value>,
) -> Result<(), RunError> {
    write_zarr_f64_nd(dir, &[data.len()], data, attrs)
}

pub(crate) fn write_zarr_f64_nd(
    dir: &Path,
    shape: &[usize],
    data: &[f64],
    attrs: Option<&serde_json::Value>,
) -> Result<(), RunError> {
    let expected: usize = shape.iter().product();
    if expected != data.len() {
        return Err(RunError {
            message: format!(
                "Zarr array '{}' shape {:?} expects {} elements, got {}",
                dir.display(),
                shape,
                expected,
                data.len()
            ),
        });
    }
    fs::create_dir_all(dir).map_err(|e| RunError {
        message: format!("Failed to create Zarr array '{}': {e}", dir.display()),
    })?;
    let chunks: Vec<usize> = shape.iter().map(|&d| d.max(1)).collect();
    write_json_pretty(
        &dir.join(".zarray"),
        &serde_json::json!({
            "zarr_format": 2,
            "shape": shape,
            "chunks": chunks,
            "dtype": "<f8",
            "compressor": null,
            "fill_value": 0.0,
            "order": "C",
            "filters": null
        }),
    )?;
    let zattrs = attrs.cloned().unwrap_or_else(|| serde_json::json!({}));
    write_json_pretty(&dir.join(".zattrs"), &zattrs)?;

    if !data.is_empty() {
        let key = vec!["0"; shape.len().max(1)].join(".");
        let chunk_path = dir.join(&key);
        let file = fs::File::create(&chunk_path).map_err(|e| RunError {
            message: format!("Failed to create Zarr chunk '{}': {e}", chunk_path.display()),
        })?;
        let mut writer = BufWriter::new(file);
        for &val in data {
            writer.write_all(&val.to_le_bytes()).map_err(|e| RunError {
                message: format!("Failed to write Zarr chunk '{}': {e}", chunk_path.display()),
            })?;
        }
        writer.flush().map_err(|e| RunError {
            message: format!("Failed to flush Zarr chunk '{}': {e}", chunk_path.display()),
        })?;
    }
    Ok(())
}

pub(crate) fn write_zarr_i32_1d(
    dir: &Path,
    data: &[i32],
    attrs: Option<&serde_json::Value>,
) -> Result<(), RunError> {
    fs::create_dir_all(dir).map_err(|e| RunError {
        message: format!("Failed to create Zarr i32 array '{}': {e}", dir.display()),
    })?;
    write_json_pretty(
        &dir.join(".zarray"),
        &serde_json::json!({
            "zarr_format": 2,
            "shape": [data.len()],
            "chunks": [data.len().max(1)],
            "dtype": "<i4",
            "compressor": null,
            "fill_value": 0,
            "order": "C",
            "filters": null
        }),
    )?;
    let zattrs = attrs.cloned().unwrap_or_else(|| serde_json::json!({}));
    write_json_pretty(&dir.join(".zattrs"), &zattrs)?;

    if !data.is_empty() {
        let chunk_path = dir.join("0");
        let file = fs::File::create(&chunk_path).map_err(|e| RunError {
            message: format!("Failed to create Zarr chunk '{}': {e}", chunk_path.display()),
        })?;
        let mut writer = BufWriter::new(file);
        for &val in data {
            writer.write_all(&val.to_le_bytes()).map_err(|e| RunError {
                message: format!("Failed to write Zarr chunk '{}': {e}", chunk_path.display()),
            })?;
        }
        writer.flush().map_err(|e| RunError {
            message: format!("Failed to flush Zarr chunk '{}': {e}", chunk_path.display()),
        })?;
    }
    Ok(())
}

fn write_iv_sweep_zarr(store_dir: &Path, points: &[IvSweepPoint]) -> Result<(), RunError> {
    write_zarr_group(
        store_dir,
        Some(&serde_json::json!({ "schema_version": "mtj_iv_sweep_zarr.v1" })),
    )?;
    let obs = store_dir.join("observables");
    write_zarr_group(&obs, None)?;
    write_zarr_f64_1d(
        &obs.join("source_value"),
        &points.iter().map(|p| p.source_value).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_current_a"),
        &points.iter().map(|p| p.mtj_current_a).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_voltage_v"),
        &points.iter().map(|p| p.mtj_voltage_v).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_resistance_ohm"),
        &points.iter().map(|p| p.mtj_resistance_ohm).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_conductance_s"),
        &points.iter().map(|p| p.mtj_conductance_s).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_tmr"),
        &points.iter().map(|p| p.mtj_tmr).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_joule_power_w"),
        &points.iter().map(|p| p.mtj_joule_power_w).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_breakdown_ratio"),
        &points.iter().map(|p| p.mtj_breakdown_ratio).collect::<Vec<_>>(),
        None,
    )?;
    write_optional_vortex_zarr(
        &obs,
        &points.iter().map(|p| p.vortex_core_x_m).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_y_m).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_polarity).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_chirality).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_radius_m).collect::<Vec<_>>(),
        &points
            .iter()
            .map(|p| p.vortex_core_local_energy_j)
            .collect::<Vec<_>>(),
    )
}

fn write_bias_current_sweep_zarr_observables(
    store_dir: &Path,
    points: &[BiasCurrentSweepPoint],
) -> Result<(), RunError> {
    let obs = store_dir.join("observables");
    write_zarr_group(&obs, None)?;
    write_zarr_f64_1d(
        &obs.join("current_a"),
        &points.iter().map(|p| p.current_a).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("v_mtj_mean_v"),
        &points.iter().map(|p| p.v_mtj_mean_v).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("v_rms_v"),
        &points.iter().map(|p| p.v_rms_v).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_resistance_ohm"),
        &points.iter().map(|p| p.mtj_resistance_ohm).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_tmr"),
        &points.iter().map(|p| p.mtj_tmr).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_joule_power_w"),
        &points.iter().map(|p| p.mtj_joule_power_w).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_breakdown_ratio"),
        &points.iter().map(|p| p.mtj_breakdown_ratio).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("f_peak_hz"),
        &points.iter().map(|p| p.f_peak_hz).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("delta_f_fwhm_hz"),
        &points.iter().map(|p| p.delta_f_fwhm_hz).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("p_rf_w"),
        &points.iter().map(|p| p.p_rf_w).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mean_orbit_radius_m"),
        &points.iter().map(|p| p.mean_orbit_radius_m).collect::<Vec<_>>(),
        None,
    )?;
    write_optional_vortex_zarr(
        &obs,
        &points.iter().map(|p| p.vortex_core_x_m).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_y_m).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_polarity).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_chirality).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_radius_m).collect::<Vec<_>>(),
        &points
            .iter()
            .map(|p| p.vortex_core_local_energy_j)
            .collect::<Vec<_>>(),
    )
}

fn write_spin_diode_sweep_zarr_observables(
    store_dir: &Path,
    points: &[SpinDiodeSweepPoint],
) -> Result<(), RunError> {
    let obs = store_dir.join("observables");
    write_zarr_group(&obs, None)?;
    write_zarr_f64_1d(
        &obs.join("frequency_hz"),
        &points.iter().map(|p| p.frequency_hz).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("rf_power_dbm"),
        &points.iter().map(|p| p.rf_power_dbm).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("rf_power_w"),
        &points.iter().map(|p| p.rf_power_w).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("spin_diode_rectified_voltage_v"),
        &points
            .iter()
            .map(|p| p.spin_diode_rectified_voltage_v)
            .collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("spin_diode_in_phase_v"),
        &points
            .iter()
            .map(|p| p.spin_diode_in_phase_v)
            .collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("spin_diode_quadrature_v"),
        &points
            .iter()
            .map(|p| p.spin_diode_quadrature_v)
            .collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("spin_diode_sensitivity_v_per_w"),
        &points
            .iter()
            .map(|p| p.spin_diode_sensitivity_v_per_w)
            .collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("rf_to_dc_efficiency"),
        &points
            .iter()
            .map(|p| p.rf_to_dc_efficiency)
            .collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_resistance_ohm"),
        &points
            .iter()
            .map(|p| p.mtj_resistance_ohm)
            .collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_tmr"),
        &points.iter().map(|p| p.mtj_tmr).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs.join("mtj_breakdown_ratio"),
        &points
            .iter()
            .map(|p| p.mtj_breakdown_ratio)
            .collect::<Vec<_>>(),
        None,
    )?;
    write_optional_vortex_zarr(
        &obs,
        &points.iter().map(|p| p.vortex_core_x_m).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_y_m).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_polarity).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_chirality).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_radius_m).collect::<Vec<_>>(),
        &points
            .iter()
            .map(|p| p.vortex_core_local_energy_j)
            .collect::<Vec<_>>(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn write_optional_vortex_zarr(
    obs_dir: &Path,
    x: &[Option<f64>],
    y: &[Option<f64>],
    pol: &[Option<i32>],
    chir: &[Option<i32>],
    rad: &[Option<f64>],
    e_core: &[Option<f64>],
) -> Result<(), RunError> {
    if !pol.iter().any(Option::is_some) {
        return Ok(());
    }
    write_zarr_f64_1d(
        &obs_dir.join("vortex_core_x_m"),
        &x.iter().map(|v| v.unwrap_or(f64::NAN)).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs_dir.join("vortex_core_y_m"),
        &y.iter().map(|v| v.unwrap_or(f64::NAN)).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_i32_1d(
        &obs_dir.join("vortex_core_polarity"),
        &pol.iter().map(|v| v.unwrap_or(0)).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_i32_1d(
        &obs_dir.join("vortex_core_chirality"),
        &chir.iter().map(|v| v.unwrap_or(0)).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs_dir.join("vortex_core_radius_m"),
        &rad.iter().map(|v| v.unwrap_or(f64::NAN)).collect::<Vec<_>>(),
        None,
    )?;
    write_zarr_f64_1d(
        &obs_dir.join("vortex_core_local_energy_j"),
        &e_core
            .iter()
            .map(|v| v.unwrap_or(f64::NAN))
            .collect::<Vec<_>>(),
        None,
    )
}

#[allow(dead_code)]
pub(crate) fn extract_mtj_electrical_and_vortex_from_stats(
    stats: &StepStats,
) -> (
    Option<MtjElectricalObservablesRow>,
    Option<VortexCoreObservablesRow>,
) {
    (stats.mtj_electrical.clone(), stats.vortex_core.clone())
}
