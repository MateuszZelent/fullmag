//! Raw FFI declarations for the Fullmag FEM GPU backend scaffold.
//!
//! These match `native/include/fullmag_fem.h` exactly.
//! All safe wrappers live in `fullmag-runner::native_fem`.

#![allow(non_camel_case_types)]

pub mod lagrange_p2;
pub mod node_map;
pub mod cuda_trace;
pub mod mtj_interfaces;
pub mod mtj_eigen;
pub mod mtj_transport;
pub mod tier2_spin_transport;

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullmagAbiPrefixV1 {
    pub abi_version: u32,
    pub struct_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u32,
    pub required_features: u64,
    pub reserved0: u64,
}

pub const FULLMAG_MTJ_ABI_V1: u32 = 1;
pub const FULLMAG_MTJ_STRUCT_VERSION_V1: u32 = 1;
pub const FULLMAG_MTJ_PREFIX_V1_MIN_SIZE: u32 = 32;

pub const FULLMAG_MTJ_FEAT_STRICT_RESIDENCY: u64 = 1 << 0;
pub const FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE: u64 = 1 << 1;
pub const FULLMAG_MTJ_FEAT_EXCHANGE_BIAS: u64 = 1 << 2;
pub const FULLMAG_MTJ_FEAT_IPMA_VCMA: u64 = 1 << 3;
pub const FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN: u64 = 1 << 4;
pub const FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT: u64 = 1 << 5;
pub const FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE: u64 = 1 << 6;
pub const FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER: u64 = 1 << 7;
pub const FULLMAG_MTJ_FEAT_VORONOI_GRANULAR: u64 = 1 << 8;
pub const FULLMAG_MTJ_FEAT_CHECKPOINT_V1: u64 = 1 << 9;
pub const FULLMAG_MTJ_KNOWN_FEATURES_V1: u64 = (1 << 10) - 1;
pub const FULLMAG_MTJ_FEAT_VOLUMETRIC_BARRIER_2B: u64 = 1 << 10;
pub const FULLMAG_MTJ_KNOWN_FEATURES_V2: u64 = (1 << 11) - 1;

impl FullmagAbiPrefixV1 {
    pub const fn new(struct_size: usize, required_features: u64) -> Self {
        Self {
            abi_version: FULLMAG_MTJ_ABI_V1,
            struct_version: FULLMAG_MTJ_STRUCT_VERSION_V1,
            struct_size: struct_size as u32,
            reserved_flags: 0,
            required_features,
            reserved0: 0,
        }
    }
}

impl Default for FullmagAbiPrefixV1 {
    fn default() -> Self {
        Self::new(FULLMAG_MTJ_PREFIX_V1_MIN_SIZE as usize, 0)
    }
}

const _: () = {
    assert!(std::mem::size_of::<FullmagAbiPrefixV1>() == 32);
};

use std::ffi::c_void;
use std::os::raw::c_char;

pub const FULLMAG_FEM_OK: i32 = 0;
pub const FULLMAG_FEM_ERR_INVALID: i32 = -1;
pub const FULLMAG_FEM_ERR_UNAVAILABLE: i32 = -2;
pub const FULLMAG_FEM_ERR_INTERNAL: i32 = -3;
pub const FULLMAG_FEM_ERR_INTERRUPTED: i32 = -4;
pub const FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION: u32 = 4;
/// At most this many HOST_EXPRESSION drives per backend on the GPU lane.
pub const FULLMAG_FEM_MAX_HOST_EXPRESSION_DRIVES: u32 = 8;
pub const FULLMAG_FEM_STAGE_OERSTED_CALLBACK_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_STAGE_TRANSPORT_CALLBACK_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_STAGE_TRANSPORT_CALLBACK_ERROR_CAPACITY: usize = 256;
pub const FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_STEADY_TRANSPORT_M2_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_CHARGE_TRANSPORT_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_STEADY_TRANSPORT_RT0_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_STEADY_TRANSPORT_RT0_CHARGE_SNAPSHOT_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_CLOSED_LOOP_SOURCE_SNAPSHOT_ABI_VERSION: u32 = 2;
pub const FULLMAG_FEM_CLOSED_LOOP_SOURCE_SNAPSHOT_MAX_CELLS: usize = 1048576;
pub const FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_DIRECT_OERSTED_SNAPSHOT_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_DIRECT_OERSTED_SNAPSHOT_MAX_TARGETS: u64 = 1_000_000;
pub const FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_VECTOR_POTENTIAL_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_STEADY_TRANSPORT_RT0_CLOSURE_CLOSED_GEOMETRY: u32 = 1;
pub const FULLMAG_FEM_STEADY_TRANSPORT_RT0_CLOSURE_EXTERNAL_LEAD: u32 = 2;
pub const FULLMAG_FEM_STEADY_TRANSPORT_RT0_BOUNDARY_INSULATING_OUTER: u32 = 1;
pub const FULLMAG_FEM_STEADY_TRANSPORT_RT0_BOUNDARY_SOURCE_CUT: u32 = 2;
pub const FULLMAG_FEM_STEADY_TRANSPORT_RT0_BOUNDARY_CLOSURE_INTERFACE: u32 = 3;
pub const FULLMAG_FEM_SOT_FORMULA_NONE: u32 = 0;
pub const FULLMAG_FEM_SOT_FORMULA_PRESCRIBED_V1: u32 = 1;
pub const FULLMAG_FEM_SOT_ENVELOPE_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_FROZEN_SPINS_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_SUPERVISOR_MAX_RING_SLOTS: u32 = 5;
pub const FULLMAG_FEM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE: u32 = 1 << 0;
pub const FULLMAG_FEM_SUPERVISOR_PERTURB_LOW_K_PERIODIC: u32 = 1 << 1;
pub const FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1: u32 = 1;
pub const FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1: u32 = 1;
pub const FULLMAG_CUDA_WAIT_MODE_REQUEST_DEFAULT: u32 = 0;
pub const FULLMAG_CUDA_WAIT_MODE_REQUEST_SPIN: u32 = 1;
pub const FULLMAG_CUDA_WAIT_MODE_REQUEST_YIELD: u32 = 2;
pub const FULLMAG_CUDA_WAIT_MODE_REQUEST_BLOCKING: u32 = 3;
pub const FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT: u32 = 0;
pub const FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED: u32 = 1;
pub const FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_AUTO: u32 = 0;
pub const FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_SPIN: u32 = 1;
pub const FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_YIELD: u32 = 2;
pub const FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_BLOCKING: u32 = 4;
pub const FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_UNKNOWN: u32 = u32::MAX;
pub const FULLMAG_FEM_DEMAG_FEM_BEM_PROVENANCE_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_GPU_PERFORMANCE_SNAPSHOT_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_GPU_OPERATOR_EXCHANGE: u64 = 1 << 0;
pub const FULLMAG_FEM_GPU_OPERATOR_DEMAG_RHS: u64 = 1 << 1;
pub const FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE: u64 = 1 << 2;
pub const FULLMAG_FEM_GPU_OPERATOR_DEMAG_RECOVERY: u64 = 1 << 3;
pub const FULLMAG_FEM_GPU_OPERATOR_LOCAL_FIELDS: u64 = 1 << 4;
pub const FULLMAG_FEM_GPU_OPERATOR_DIRECT_TORQUES: u64 = 1 << 5;
pub const FULLMAG_FEM_GPU_OPERATOR_LLG_RHS: u64 = 1 << 6;
pub const FULLMAG_FEM_GPU_OPERATOR_RK_STEPPER: u64 = 1 << 7;
pub const FULLMAG_FEM_GPU_OPERATOR_REDUCTIONS: u64 = 1 << 8;
pub const FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER: u64 = 1 << 9;
pub const FULLMAG_FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB: u64 = 1 << 10;
pub const FULLMAG_FEM_GPU_OPERATOR_NONLINEAR_CG: u64 = 1 << 11;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_cuda_wait_mode_provenance_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub requested_mode: u32,
    pub resolution: u32,
    pub effective_mode: u32,
    pub effective_schedule_flags: u32,
}
/// The linear solve applied a sparse direct factorization; no Krylov iteration
/// and no preconditioner ran. Excludes `FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER`.
pub const FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE: u64 = 1 << 12;
/// Append-only coupled mechanics GPU operator bits (13..16).
pub const FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION: u64 = 1 << 13;
pub const FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE: u64 = 1 << 14;
pub const FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG: u64 = 1 << 15;
pub const FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG: u64 = 1 << 16;
pub const FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE: u64 = 1 << 17;
pub const FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION: u32 = 1;
/// `fullmag_fem_gpu_demag_linear_solver_v1` values.
pub const FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_UNAVAILABLE: u32 = 0;
pub const FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_HYPRE_KRYLOV: u32 = 1;
pub const FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_DIRECT: u32 = 2;
pub const FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_FP32_REFINED: u32 = 3;
/// `fullmag_fem_gpu_demag_solver_strategy_v1` values.
pub const FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO: u32 = 0;
pub const FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG: u32 = 1;
pub const FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS: u32 = 2;
pub const FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32: u32 = 3;
/// `fullmag_fem_gpu_demag_fallback_reason_v1` values.
pub const FULLMAG_FEM_GPU_DEMAG_FALLBACK_NONE: u32 = 0;
pub const FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_UNAVAILABLE: u32 = 1;
pub const FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_FACTOR_EXCEEDS_VRAM_BUDGET: u32 = 2;
pub const FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_MEMORY_ESTIMATE_UNAVAILABLE: u32 = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_precision {
    FULLMAG_FEM_PRECISION_SINGLE = 1,
    FULLMAG_FEM_PRECISION_DOUBLE = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_integrator {
    FULLMAG_FEM_INTEGRATOR_HEUN = 1,
    FULLMAG_FEM_INTEGRATOR_RK4 = 2,
    FULLMAG_FEM_INTEGRATOR_RK23_BS = 3,
    FULLMAG_FEM_INTEGRATOR_RK45_DP54 = 4,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_relax_algorithm {
    FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB = 1,
    FULLMAG_FEM_RELAX_NONLINEAR_CG = 2,
    FULLMAG_FEM_RELAX_TANGENT_PLANE_IMPLICIT = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_adaptive_config {
    pub atol: f64,
    pub rtol: f64,
    pub dt_initial: f64,
    pub dt_min: f64,
    pub dt_max: f64,
    pub safety: f64,
    pub growth_limit: f64,
    pub shrink_limit: f64,
    pub max_reject: u32,
}

pub const FULLMAG_FEM_ADAPTIVE_CONFIG_V2_ABI_VERSION: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fullmag_fem_adaptive_config_v2 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub base: fullmag_fem_adaptive_config,
    pub has_max_spin_rotation: i32,
    pub max_spin_rotation: f64,
    pub has_norm_tolerance: i32,
    pub norm_tolerance: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_observable {
    FULLMAG_FEM_OBSERVABLE_M = 1,
    FULLMAG_FEM_OBSERVABLE_H_EX = 2,
    FULLMAG_FEM_OBSERVABLE_H_DEMAG = 3,
    FULLMAG_FEM_OBSERVABLE_H_EXT = 4,
    FULLMAG_FEM_OBSERVABLE_H_EFF = 5,
    FULLMAG_FEM_OBSERVABLE_H_ANI = 6,
    FULLMAG_FEM_OBSERVABLE_H_DMI = 7,
    FULLMAG_FEM_OBSERVABLE_H_MEL = 8,
    // FND-010 fix: added F-12 observables to match native/include/fullmag_fem.h
    FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC = 9,
    FULLMAG_FEM_OBSERVABLE_H_DMI_BULK = 10,
    FULLMAG_FEM_OBSERVABLE_H_OE = 11,
    FULLMAG_FEM_OBSERVABLE_H_THERM = 12,
    FULLMAG_FEM_OBSERVABLE_TORQUE = 13,
    FULLMAG_FEM_OBSERVABLE_DEMAG_PHI = 14,
    FULLMAG_FEM_OBSERVABLE_H_DRIVE = 15,
    FULLMAG_FEM_OBSERVABLE_TORQUE_STT = 16,
    FULLMAG_FEM_OBSERVABLE_TORQUE_SOT = 17,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_time_dependence_kind {
    FULLMAG_FEM_TIME_CONSTANT = 0,
    FULLMAG_FEM_TIME_SINUSOIDAL = 1,
    FULLMAG_FEM_TIME_PULSE = 2,
    FULLMAG_FEM_TIME_PIECEWISE_LINEAR = 3,
    FULLMAG_FEM_TIME_SINC_PULSE = 4,
    /// The multiplier is the value of the descriptor's `time_program`
    /// (`fullmag_time_expr.v1`), evaluated on the host once per field build.
    FULLMAG_FEM_TIME_HOST_EXPRESSION = 5,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_time_origin {
    FULLMAG_FEM_TIME_STAGE_LOCAL = 0,
    FULLMAG_FEM_TIME_ABSOLUTE = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_time_point {
    pub time_s: f64,
    pub value: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union fullmag_fem_time_dependence_parameters {
    pub sinusoidal: fullmag_fem_sinusoidal_time_desc,
    pub pulse: fullmag_fem_pulse_time_desc,
    pub sinc_pulse: fullmag_fem_sinc_pulse_time_desc,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_sinusoidal_time_desc {
    pub frequency_hz: f64,
    pub phase_rad: f64,
    pub offset: f64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_pulse_time_desc {
    pub t_on_s: f64,
    pub t_off_s: f64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_sinc_pulse_time_desc {
    pub cutoff_hz: f64,
    pub t0_s: f64,
    pub amplitude: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct fullmag_fem_time_dependence_desc {
    pub abi_version: u32,
    pub struct_size: u32,
    pub kind: u32,
    pub parameters: fullmag_fem_time_dependence_parameters,
    pub points: *const fullmag_fem_time_point,
    pub point_count: u64,
    /// HOST_EXPRESSION only: `fullmag_time_expr.v1` words; null and 0 otherwise.
    pub time_program: *const f64,
    pub time_program_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_sot_envelope_desc {
    pub abi_version: u32,
    pub struct_size: u32,
    pub kind: u32,
    pub time_origin: u32,
    pub amplitude: f64,
    pub frequency_hz: f64,
    pub phase_rad: f64,
    pub offset: f64,
    pub t_on_s: f64,
    pub t_off_s: f64,
    pub center_s: f64,
    pub bandwidth_hz: f64,
    pub points: *const fullmag_fem_time_point,
    pub point_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_field_target_desc {
    pub abi_version: u32,
    pub struct_size: u32,
    pub kind: u32,
    pub element_markers: *const u32,
    pub element_marker_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_geometry_mask_node {
    pub kind: u32,
    pub child_a: u32,
    pub child_b: u32,
    pub center_m: [f64; 3],
    pub size_m: [f64; 3],
    pub axis: [f64; 3],
    pub radius_m: f64,
    pub height_m: f64,
    pub translation_m: [f64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_geometry_mask_desc {
    pub abi_version: u32,
    pub struct_size: u32,
    pub nodes: *const fullmag_fem_geometry_mask_node,
    pub node_count: u64,
    pub root_index: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_spatial_profile_desc {
    pub abi_version: u32,
    pub struct_size: u32,
    pub kind: u32,
    pub sinc_axis: [f64; 3],
    pub sinc_period_m: f64,
    pub sinc_center_m: f64,
    pub sinc_width_m: f64,
    pub sinc_window: u32,
    pub geometry_mask: *const fullmag_fem_geometry_mask_desc,
    pub gaussian_center_x_m: f64,
    pub gaussian_center_y_m: f64,
    pub gaussian_carrier_origin_x_m: f64,
    pub gaussian_sigma_x_m: f64,
    pub gaussian_sigma_y_m: f64,
    pub gaussian_wavelength_m: f64,
    pub gaussian_carrier_phase_rad: f64,
    pub preprojected_h_xyz_a_per_m: *const f64,
    pub preprojected_h_value_count: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct fullmag_fem_regional_field_drive_desc {
    pub abi_version: u32,
    pub struct_size: u32,
    pub stable_id_hash: u64,
    pub target: fullmag_fem_field_target_desc,
    pub spatial_profile: fullmag_fem_spatial_profile_desc,
    pub amplitude_b_t: f64,
    pub direction: [f64; 3],
    pub waveform: fullmag_fem_time_dependence_desc,
    pub time_origin: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_regional_field_drive_abi_layout {
    pub abi_version: u32,
    pub struct_size: u32,
    pub time_dependence_desc_size: u64,
    pub field_target_desc_size: u64,
    pub spatial_profile_desc_size: u64,
    pub regional_field_drive_desc_size: u64,
    pub plan_desc_size: u64,
    pub plan_regional_field_drives_offset: u64,
    pub plan_regional_field_drive_count_offset: u64,
    pub plan_stage_start_time_s_offset: u64,
    pub step_stats_size: u64,
    pub step_stats_drive_energy_joules_offset: u64,
    pub step_stats_rk_transaction_capture_host_wall_time_ns_offset: u64,
    pub step_stats_demag_hypre_timed_solve_count_offset: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_linear_solver {
    FULLMAG_FEM_LINEAR_SOLVER_CG = 1,
    FULLMAG_FEM_LINEAR_SOLVER_GMRES = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_preconditioner {
    FULLMAG_FEM_PRECONDITIONER_NONE = 0,
    FULLMAG_FEM_PRECONDITIONER_JACOBI = 1,
    FULLMAG_FEM_PRECONDITIONER_AMG = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_demag_realization {
    FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET = 1,
    FULLMAG_FEM_DEMAG_AIRBOX_ROBIN = 2,
    FULLMAG_FEM_DEMAG_FREDKIN_KOEHLER = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_stage_stop_reason {
    FULLMAG_FEM_STAGE_STOP_REASON_TORQUE = 1,
    FULLMAG_FEM_STAGE_STOP_REASON_ENERGY = 2,
    FULLMAG_FEM_STAGE_STOP_REASON_MAX_STEPS = 3,
    FULLMAG_FEM_STAGE_STOP_REASON_MAX_PSEUDOTIME = 4,
    FULLMAG_FEM_STAGE_STOP_REASON_MAX_PHYSICAL_TIME = 5,
    FULLMAG_FEM_STAGE_STOP_REASON_USER_CANCELLED = 6,
    FULLMAG_FEM_STAGE_STOP_REASON_BACKEND_ERROR = 7,
    FULLMAG_FEM_STAGE_STOP_REASON_GRADIENT = 8,
}

pub type fullmag_fem_interrupt_poll_fn = Option<unsafe extern "C" fn(*mut c_void) -> i32>;

pub type fullmag_fem_stage_oersted_evaluate_fn = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        m_xyz: *const f64,
        m_xyz_len: u64,
        evaluation_time_s: f64,
        stage_identity: u64,
        out_h_xyz_apm: *mut f64,
        out_h_xyz_len: u64,
        out_source_state_revision: *mut u64,
        error_message: *mut c_char,
        error_message_capacity: u64,
    ) -> i32,
>;

pub type fullmag_fem_stage_oersted_attempt_fn = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        target_step: u64,
        attempt_identity: u64,
        time_start_s: f64,
        dt_seconds: f64,
        error_message: *mut c_char,
        error_message_capacity: u64,
    ) -> i32,
>;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct fullmag_fem_stage_oersted_callback_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub user_data: *mut c_void,
    pub evaluate: fullmag_fem_stage_oersted_evaluate_fn,
    pub begin_attempt: fullmag_fem_stage_oersted_attempt_fn,
    pub commit_attempt: fullmag_fem_stage_oersted_attempt_fn,
    pub rollback_attempt: fullmag_fem_stage_oersted_attempt_fn,
}

pub type fullmag_fem_stage_transport_evaluate_fn = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        m_xyz: *const f64,
        m_xyz_len: u64,
        evaluation_time_s: f64,
        stage_identity: u64,
        out_torque_xyz_per_s: *mut f64,
        out_torque_xyz_len: u64,
        out_source_state_revision: *mut u64,
        error_message: *mut c_char,
        error_message_capacity: u64,
    ) -> i32,
>;

pub type fullmag_fem_stage_transport_attempt_fn = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        target_step: u64,
        attempt_identity: u64,
        time_start_s: f64,
        dt_seconds: f64,
        error_message: *mut c_char,
        error_message_capacity: u64,
    ) -> i32,
>;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct fullmag_fem_stage_transport_callback_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub user_data: *mut c_void,
    pub evaluate: fullmag_fem_stage_transport_evaluate_fn,
    pub begin_attempt: fullmag_fem_stage_transport_attempt_fn,
    pub commit_attempt: fullmag_fem_stage_transport_attempt_fn,
    pub rollback_attempt: fullmag_fem_stage_transport_attempt_fn,
}

pub const FULLMAG_FEM_MESH_DESC_ABI_VERSION: u32 = 3;
pub const FULLMAG_FEM_MESH_DESC_ABI_LAYOUT_FINGERPRINT: &str =
    "fullmag:fem-mesh-desc:abi:v3:lp64:size264:typed-csr-quadratic-geometry";
pub const FULLMAG_FEM_MESH_SPACE_PREPARATION_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MESH_SPACE_PREPARATION_PRODUCER_ID: &str = "fullmag.mfem.mesh_space";
pub const FULLMAG_FEM_MESH_SPACE_PREPARATION_SCHEMA_VERSION: &str = "mfem_mesh_space_evidence.v1";
pub const FULLMAG_FEM_MESH_SPACE_PREPARATION_PRODUCER_VERSION: &str = "1";
pub const FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY: usize = 65;
pub const FULLMAG_FEM_FE_FAMILY_H1: u32 = 1;
pub const FULLMAG_FEM_MESH_ABI_LAYOUT_VERSION: u32 = 2;
pub const FULLMAG_FEM_MESH_ABI_FIELD_COUNT: usize = 34;
pub const FULLMAG_FEM_MESH_ABI_FINGERPRINT_CAPACITY: usize = 96;
pub const FULLMAG_FEM_CELL_TET4: u32 = 1;
pub const FULLMAG_FEM_CELL_PRISM6: u32 = 2;
pub const FULLMAG_FEM_CELL_PYRAMID5: u32 = 3;
pub const FULLMAG_FEM_CELL_HEX8: u32 = 4;
pub const FULLMAG_FEM_FACET_TRI3: u32 = 1;
pub const FULLMAG_FEM_FACET_QUAD4: u32 = 2;
pub const FULLMAG_FEM_FACET_ROLE_EXTERIOR: u32 = 1;
pub const FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE: u32 = 2;
pub const FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM: u32 = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mesh_desc {
    pub abi_version: u32,
    pub struct_size: u32,
    pub nodes_xyz: *const f64,
    pub nodes_xyz_len: u64,
    pub cell_types: *const u32,
    pub cell_types_len: u64,
    pub cell_offsets: *const u32,
    pub cell_offsets_len: u64,
    pub cell_nodes: *const u32,
    pub cell_nodes_len: u64,
    pub cell_global_ordinals: *const u64,
    pub cell_global_ordinals_len: u64,
    pub cell_markers: *const u32,
    pub cell_markers_len: u64,
    pub facet_types: *const u32,
    pub facet_types_len: u64,
    pub facet_roles: *const u32,
    pub facet_roles_len: u64,
    pub facet_offsets: *const u32,
    pub facet_offsets_len: u64,
    pub facet_nodes: *const u32,
    pub facet_nodes_len: u64,
    pub facet_global_ordinals: *const u64,
    pub facet_global_ordinals_len: u64,
    pub facet_markers: *const u32,
    pub facet_markers_len: u64,
    pub periodic_node_pairs: *const u32,
    pub periodic_node_pairs_len: u64,
    /// MFEM boundary attribute markers for periodic seam face pairs:
    /// flat `[marker_a, marker_b] × count`.  Null/0 when not applicable.
    pub periodic_boundary_pair_markers: *const u32,
    pub periodic_boundary_pair_markers_len: u64,
    /// Optional Tet4 geometry, separate from field DOFs. Sorted vertex pairs
    /// and matching physical Lagrange points in metres. Scalar lengths 2E, 3E.
    pub geometry_edges: *const u32,
    pub geometry_edges_len: u64,
    pub geometry_points_m: *const f64,
    pub geometry_points_m_len: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fullmag_fem_mesh_space_preparation_request_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mesh: *const fullmag_fem_mesh_desc,
    pub fe_order: u32,
    pub reserved_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fullmag_fem_mesh_space_preparation_evidence_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mesh_dimension: u32,
    pub fe_family: u32,
    pub fe_order: u32,
    pub mesh_matches_canonical_input: u32,
    pub node_count: u64,
    pub cell_count: u64,
    pub boundary_element_count: u64,
    pub local_dof_count: u64,
    pub true_dof_count: u64,
    pub quality_sample_count: u64,
    pub invalid_cell_count: u64,
    pub min_jacobian_determinant: f64,
    pub max_jacobian_determinant: f64,
    pub topology_fingerprint: [c_char; FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY],
    pub marker_map_fingerprint: [c_char; FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY],
    pub quality_fingerprint: [c_char; FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY],
    pub space_fingerprint: [c_char; FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct fullmag_fem_mesh_abi_layout {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mesh_desc_abi_version: u32,
    pub mesh_desc_struct_size: u32,
    pub field_count: u32,
    pub reserved: u32,
    pub field_offsets: [u64; FULLMAG_FEM_MESH_ABI_FIELD_COUNT],
    pub layout_fingerprint: [c_char; FULLMAG_FEM_MESH_ABI_FINGERPRINT_CAPACITY],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct fullmag_fem_mesh_abi_record {
    pub magic: [c_char; 40],
    pub record_version: u32,
    pub record_size: u32,
    pub endian_tag: u32,
    pub reserved: u32,
    pub layout: fullmag_fem_mesh_abi_layout,
}

const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_mesh_desc>() == 264);
    assert!(std::mem::align_of::<fullmag_fem_mesh_desc>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, abi_version) == 0);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, struct_size) == 4);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, nodes_xyz) == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, nodes_xyz_len) == 16);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_types) == 24);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_types_len) == 32);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_offsets) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_offsets_len) == 48);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_nodes) == 56);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_nodes_len) == 64);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_global_ordinals) == 72);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_global_ordinals_len) == 80);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_markers) == 88);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_markers_len) == 96);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_types) == 104);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_types_len) == 112);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_roles) == 120);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_roles_len) == 128);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_offsets) == 136);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_offsets_len) == 144);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_nodes) == 152);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_nodes_len) == 160);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_global_ordinals) == 168);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_global_ordinals_len) == 176);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_markers) == 184);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, facet_markers_len) == 192);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, periodic_node_pairs) == 200);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, periodic_node_pairs_len) == 208);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, periodic_boundary_pair_markers) == 216);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, periodic_boundary_pair_markers_len) == 224);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, geometry_edges) == 232);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, geometry_edges_len) == 240);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, geometry_points_m) == 248);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_desc, geometry_points_m_len) == 256);
    assert!(std::mem::size_of::<fullmag_fem_mesh_space_preparation_request_v1>() == 24);
    assert!(std::mem::align_of::<fullmag_fem_mesh_space_preparation_request_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_space_preparation_request_v1, mesh) == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_space_preparation_request_v1, fe_order) == 16);
    assert!(std::mem::size_of::<fullmag_fem_mesh_space_preparation_evidence_v1>() == 360);
    assert!(std::mem::align_of::<fullmag_fem_mesh_space_preparation_evidence_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_space_preparation_evidence_v1, node_count) == 24);
    assert!(
        std::mem::offset_of!(
            fullmag_fem_mesh_space_preparation_evidence_v1,
            min_jacobian_determinant
        ) == 80
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_mesh_space_preparation_evidence_v1,
            topology_fingerprint
        ) == 96
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_mesh_space_preparation_evidence_v1,
            marker_map_fingerprint
        ) == 161
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_mesh_space_preparation_evidence_v1,
            quality_fingerprint
        ) == 226
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_mesh_space_preparation_evidence_v1,
            space_fingerprint
        ) == 291
    );
    assert!(std::mem::size_of::<fullmag_fem_mesh_abi_layout>() == 392);
    assert!(std::mem::align_of::<fullmag_fem_mesh_abi_layout>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_layout, abi_version) == 0);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_layout, struct_size) == 4);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_layout, mesh_desc_abi_version) == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_layout, mesh_desc_struct_size) == 12);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_layout, field_count) == 16);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_layout, reserved) == 20);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_layout, field_offsets) == 24);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_layout, layout_fingerprint) == 296);
    assert!(std::mem::size_of::<fullmag_fem_mesh_abi_record>() == 448);
    assert!(std::mem::align_of::<fullmag_fem_mesh_abi_record>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_record, magic) == 0);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_record, record_version) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_record, record_size) == 44);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_record, endian_tag) == 48);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_record, reserved) == 52);
    assert!(std::mem::offset_of!(fullmag_fem_mesh_abi_record, layout) == 56);
};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_material_desc {
    pub saturation_magnetisation: f64,
    pub exchange_stiffness: f64,
    pub damping: f64,
    pub gyromagnetic_ratio: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_solver_config {
    pub solver: fullmag_fem_linear_solver,
    pub preconditioner: fullmag_fem_preconditioner,
    pub relative_tolerance: f64,
    pub has_absolute_tolerance: i32,
    pub absolute_tolerance: f64,
    pub max_iterations: u32,
    pub print_level: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_field_refresh_policy {
    pub has_demag_interval_s: i32,
    pub demag_interval_s: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_relax_stop {
    pub has_torque_tolerance_apm: i32,
    pub torque_tolerance_apm: f64,
    pub has_energy_tolerance_j: i32,
    pub energy_tolerance_j: f64,
    pub has_max_steps: i32,
    pub max_steps: u64,
    pub has_max_pseudotime_s: i32,
    pub max_pseudotime_s: f64,
    pub has_max_physical_time_s: i32,
    pub max_physical_time_s: f64,
}

pub const FULLMAG_FEM_ACCEPTED_CONTROL_MAX_BYTES_V1: usize = 1024;
pub const FULLMAG_FEM_HYSTERESIS_STAGE_CONFIG_V1_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_hysteresis_stage_config_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub has_external_field: i32,
    pub precession_enabled: i32,
    pub adaptive_enabled: i32,
    pub reserved0: i32,
    pub external_field_am: [f64; 3],
    pub stage_start_time_s: f64,
    pub waveform_origin_time_s: f64,
    pub dt_seconds: f64,
    pub relax_stop: fullmag_fem_relax_stop,
    pub adaptive_config: *const fullmag_fem_adaptive_config,
    pub adaptive_config_v2: *const fullmag_fem_adaptive_config_v2,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::align_of::<fullmag_fem_hysteresis_stage_config_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, abi_version) == 0);
    assert!(std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, struct_size) == 4);
    assert!(std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, has_external_field) == 8);
    assert!(std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, precession_enabled) == 12);
    assert!(std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, adaptive_enabled) == 16);
    assert!(std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, reserved0) == 20);
    assert!(std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, external_field_am) == 24);
    assert!(
        std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, stage_start_time_s) == 48
    );
    assert!(
        std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, waveform_origin_time_s)
            == 56
    );
    assert!(std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, dt_seconds) == 64);
    assert!(std::mem::offset_of!(fullmag_fem_hysteresis_stage_config_v1, relax_stop) == 72);
};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_stage_completion {
    pub has_reason: i32,
    // Raw integer by design: C publishes 0 while has_reason == 0, which is
    // not a valid fullmag_fem_stage_stop_reason discriminant.
    pub reason: i32,
    pub has_metric_name: i32,
    pub metric_name: [std::os::raw::c_char; 64],
    pub metric_value: f64,
    pub threshold: f64,
    pub relaxation_controller_policy_version: u32,
    pub torque_confirmation_samples_required: u32,
    pub torque_confirmation_samples_current: u32,
    pub energy_rejected_attempts: u64,
    pub controller_tightening_count: u64,
    pub controller_at_floor: i32,
    pub energy_increase_relative_tolerance: f64,
    pub energy_increase_absolute_tolerance_j: f64,
    pub controller_tightening_factor: f64,
    pub max_error_floor: f64,
}

impl Default for fullmag_fem_stage_completion {
    fn default() -> Self {
        Self {
            has_reason: 0,
            reason: fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_TORQUE as i32,
            has_metric_name: 0,
            metric_name: [0; 64],
            metric_value: 0.0,
            threshold: 0.0,
            relaxation_controller_policy_version: 0,
            torque_confirmation_samples_required: 0,
            torque_confirmation_samples_current: 0,
            energy_rejected_attempts: 0,
            controller_tightening_count: 0,
            controller_at_floor: 0,
            energy_increase_relative_tolerance: 0.0,
            energy_increase_absolute_tolerance_j: 0.0,
            controller_tightening_factor: 0.0,
            max_error_floor: 0.0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_plan_desc {
    pub mesh: fullmag_fem_mesh_desc,
    pub material: fullmag_fem_material_desc,
    pub fe_order: u32,
    pub hmax: f64,
    pub precision: fullmag_fem_precision,
    pub integrator: fullmag_fem_integrator,
    pub enable_exchange: i32,
    pub enable_demag: i32,
    pub has_external_field: i32,
    pub external_field_am: [f64; 3],
    pub demag_solver: fullmag_fem_solver_config,
    pub air_box_factor: f64,
    pub demag_realization: fullmag_fem_demag_realization,
    pub poisson_boundary_marker: i32,
    pub robin_beta_mode: i32,
    pub robin_beta_factor: f64,
    pub initial_magnetization_xyz: *const f64,
    pub initial_magnetization_len: u64,
    pub dt_seconds: f64,
    pub adaptive_config: *const fullmag_fem_adaptive_config,
    pub field_refresh: fullmag_fem_field_refresh_policy,
    pub relax_stop: fullmag_fem_relax_stop,
    pub has_uniaxial_anisotropy: i32,
    pub uniaxial_anisotropy_constant: f64,
    pub uniaxial_anisotropy_k2: f64,
    pub anisotropy_axis: [f64; 3],
    pub has_interfacial_dmi: i32,
    pub dmi_constant: f64,
    pub dmi_interface_normal: [f64; 3], // FND-009
    pub has_bulk_dmi: i32,
    pub bulk_dmi_constant: f64,
    pub has_cubic_anisotropy: i32,
    pub cubic_kc1: f64,
    pub cubic_kc2: f64,
    pub cubic_kc3: f64,
    pub cubic_axis1: [f64; 3],
    pub cubic_axis2: [f64; 3],
    // Per-node spatially varying fields (null + 0 = uniform)
    pub ms_field: *const f64,
    pub ms_field_len: u64,
    pub a_field: *const f64,
    pub a_field_len: u64,
    pub alpha_field: *const f64,
    pub alpha_field_len: u64,
    pub ku_field: *const f64,
    pub ku_field_len: u64,
    pub ku2_field: *const f64,
    pub ku2_field_len: u64,
    pub anisotropy_axis_x_field: *const f64,
    pub anisotropy_axis_x_field_len: u64,
    pub anisotropy_axis_y_field: *const f64,
    pub anisotropy_axis_y_field_len: u64,
    pub anisotropy_axis_z_field: *const f64,
    pub anisotropy_axis_z_field_len: u64,
    pub dind_field: *const f64,
    pub dind_field_len: u64,
    pub dbulk_field: *const f64,
    pub dbulk_field_len: u64,
    pub kc1_field: *const f64,
    pub kc1_field_len: u64,
    pub kc2_field: *const f64,
    pub kc2_field_len: u64,
    pub kc3_field: *const f64,
    pub kc3_field_len: u64,
    pub ms_element_field: *const f64,
    pub ms_element_field_len: u64,
    pub a_element_field: *const f64,
    pub a_element_field_len: u64,
    // Spin-transfer torque
    pub has_zhang_li_stt: i32,
    pub has_slonczewski_stt: i32,
    pub stt_current_density_am2: [f64; 3],
    pub stt_degree: f64,
    pub stt_beta: f64,
    pub stt_spin_polarization: [f64; 3],
    pub stt_lambda: f64,
    pub stt_epsilon_prime: f64,
    pub stt_free_layer_thickness: f64,
    pub stt_current_sign: f64,
    // Oersted field (cylindrical conductor)
    pub has_oersted_cylinder: i32,
    pub oersted_current: f64,
    pub oersted_radius: f64,
    pub oersted_center: [f64; 3],
    pub oersted_axis: [f64; 3],
    pub oersted_field_xyz: *const f64,
    pub oersted_field_len: u64,
    pub oersted_time_dep_kind: u32,
    pub oersted_time_dep_freq: f64,
    pub oersted_time_dep_phase: f64,
    pub oersted_time_dep_offset: f64,
    pub oersted_time_dep_t_on: f64,
    pub oersted_time_dep_t_off: f64,
    // Thermal noise
    pub temperature: f64,
    // Magnetoelastic coupling (prescribed-strain)
    pub has_magnetoelastic: i32,
    pub mel_b1: f64,
    pub mel_b2: f64,
    pub mel_uniform_strain: i32,
    pub mel_strain_voigt: *const f64,
    pub mel_strain_len: u64,
    // FEM-029/030 fix: explicit GPU device and MFEM device selection.
    // -1 means "use default / env fallback".
    pub gpu_device_index: i32,
    /// Thermal seed for reproducibility. 0 = use random device.
    pub thermal_seed: u64,
    /// FEM-030: explicit MFEM device string. null = use env / compiled default.
    pub mfem_device_string: *const std::ffi::c_char,
    /// Strict FEM GPU demag policy. 0 = runner/default policy.
    pub gpu_demag_mode: i32,
    /// FND-013: use consistent (full) mass matrix for exchange. 0 = lumped, 1 = consistent.
    pub use_consistent_mass: i32,
    /// Compute initial effective field during backend creation. 0 = lazy, 1 = eager.
    pub eager_initial_effective_field: i32,
    /// Whether precession mode is explicitly set. 0 = default precessional mode.
    pub has_precession_enabled: i32,
    /// 1 = full Gilbert LLG, 0 = pure damping relaxation.
    pub precession_enabled: i32,
    pub regional_field_drives: *const fullmag_fem_regional_field_drive_desc,
    pub regional_field_drive_count: u64,
    pub stage_start_time_s: f64,
    // Append-only versioned STT extension. Keep after the established plan prefix.
    pub stt_formula_version: u32,
    pub stt_realization_version: u32,
    pub stt_operator_version: u32,
    pub stt_stack_normal: [f64; 3],
    pub stt_lande_g: f64,
    pub stt_active_node_mask: *const u8,
    pub stt_active_node_mask_len: u64,
    pub stt_active_element_mask: *const u8,
    pub stt_active_element_mask_len: u64,
    pub has_prescribed_sot: i32,
    pub sot_formula_version: u32,
    pub sot_current_density_am2: f64,
    pub sot_xi_dl: f64,
    pub sot_xi_fl: f64,
    pub sot_thickness: f64,
    pub sot_envelope_value: f64,
    pub sot_sigma: [f64; 3],
    pub sot_active_node_mask: *const u8,
    pub sot_active_node_mask_len: u64,
    pub sot_envelope: fullmag_fem_sot_envelope_desc,
    /// Append-only frozen-spins mask/reference descriptor.
    pub frozen_mask: *const u8,
    pub frozen_mask_len: u64,
    pub frozen_reference_xyz: *const f64,
    pub frozen_reference_len: u64,
}

pub const FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION: u32 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_plan_desc_v2 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub base: fullmag_fem_plan_desc,
    pub has_rotated_interfacial_dmi: i32,
    pub rotated_interfacial_dmi_constant: f64,
}

pub const FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION: u32 = 2;
pub const FULLMAG_FEM_MIXED_BODY_CONTACT_SEPARATED: u32 = 1;
pub const FULLMAG_FEM_MIXED_BODY_CONTACT_TOUCHING_SPLIT_INTERFACE: u32 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mixed_body_certificate_v2 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub body_count: u64,
    pub body_markers: *const u32,
    pub body_node_offsets: *const u64,
    pub body_node_offsets_len: u64,
    pub body_node_indices: *const u32,
    pub body_node_index_count: u64,
    pub pair_count: u64,
    pub pair_body_a: *const u32,
    pub pair_body_b: *const u32,
    pub pair_min_gap_m: *const f64,
    pub pair_contact_state: *const u32,
}

pub const FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION: u32 = 3;
pub const FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION: u32 = 4;
pub const FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION: u32 = 5;
pub const FULLMAG_FEM_PLAN_DESC_V6_ABI_VERSION: u32 = 6;
pub const FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_plan_desc_v3 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub base: fullmag_fem_plan_desc_v2,
    pub mixed_body_certificate_v2: *const fullmag_fem_mixed_body_certificate_v2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_plan_desc_v4 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub base: fullmag_fem_plan_desc_v3,
    pub poisson_boundary_marker: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_plan_desc_v5 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub gpu_demag_solver_strategy: u32,
    pub reserved: u32,
    pub base: fullmag_fem_plan_desc_v4,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_vdw_thermo_llb_ext_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub has_exchange_stiffness_perp: i32,
    pub has_exchange_normal: i32,
    pub exchange_stiffness_perp: f64,
    pub exchange_normal: [f64; 3],
    pub a_perp_field: *const f64,
    pub a_perp_field_len: u64,
    pub exchange_normal_x_field: *const f64,
    pub exchange_normal_x_field_len: u64,
    pub exchange_normal_y_field: *const f64,
    pub exchange_normal_y_field_len: u64,
    pub exchange_normal_z_field: *const f64,
    pub exchange_normal_z_field_len: u64,
    pub allow_zero_ms: i32,
    pub enable_llb: i32,
    pub llb_temperature_k: f64,
    pub llb_spin_s: f64,
    pub llb_lambda_damp: f64,
    pub llb_mu_at_j_per_t: f64,
    pub llb_curie_temperature_k: f64,
    pub llb_m_reg: f64,
    pub llb_enable_thermal_noise: i32,
    pub reserved0: u32,
    pub llb_thermal_seed: u64,
    pub tc_field: *const f64,
    pub tc_field_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_plan_desc_v6 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub vdw_thermo_llb_ext: *const fullmag_fem_vdw_thermo_llb_ext_v1,
    pub base: fullmag_fem_plan_desc_v5,
}

const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_vdw_thermo_llb_ext_v1>() == 200);
    assert!(std::mem::align_of::<fullmag_fem_vdw_thermo_llb_ext_v1>() == 8);
    assert!(std::mem::size_of::<fullmag_fem_plan_desc_v6>() == 1736);
    assert!(std::mem::align_of::<fullmag_fem_plan_desc_v6>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_plan_desc_v6, vdw_thermo_llb_ext) == 8);
    assert!(std::mem::offset_of!(fullmag_fem_plan_desc_v6, base) == 16);
};

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct fullmag_fem_gpu_demag_linear_solver_provenance_v1 {
    pub requested_strategy: u32,
    pub resolved_linear_solver: u32,
    pub fallback_reason: u32,
    pub reserved: u32,
    pub estimated_device_peak_bytes: u64,
    pub device_budget_bytes: u64,
    pub factor_nnz: u64,
    pub factor_device_bytes: u64,
}

pub const FULLMAG_FEM_GPU_BB_PRECONDITIONER_STATUS_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_gpu_bb_preconditioner_status {
    pub abi_version: u32,
    pub struct_size: u32,
    pub requested_policy: u32,
    pub resolved_enabled: u32,
    pub last_iterations: u64,
    pub last_relative_residual: f64,
    pub solver_kind: *const c_char,
    pub preconditioner_kind: *const c_char,
    pub fallback_reason: *const c_char,
}

const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_gpu_bb_preconditioner_status>() == 56);
    assert!(std::mem::align_of::<fullmag_fem_gpu_bb_preconditioner_status>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_gpu_bb_preconditioner_status, abi_version) == 0);
    assert!(std::mem::offset_of!(fullmag_fem_gpu_bb_preconditioner_status, struct_size) == 4);
    assert!(
        std::mem::offset_of!(fullmag_fem_gpu_bb_preconditioner_status, requested_policy) == 8
    );
    assert!(
        std::mem::offset_of!(fullmag_fem_gpu_bb_preconditioner_status, resolved_enabled) == 12
    );
    assert!(
        std::mem::offset_of!(fullmag_fem_gpu_bb_preconditioner_status, last_iterations) == 16
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_gpu_bb_preconditioner_status,
            last_relative_residual
        ) == 24
    );
    assert!(std::mem::offset_of!(fullmag_fem_gpu_bb_preconditioner_status, solver_kind) == 32);
    assert!(
        std::mem::offset_of!(
            fullmag_fem_gpu_bb_preconditioner_status,
            preconditioner_kind
        ) == 40
    );
    assert!(
        std::mem::offset_of!(fullmag_fem_gpu_bb_preconditioner_status, fallback_reason) == 48
    );
};

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_host_thread_policy_reason {
    FULLMAG_FEM_HOST_THREAD_POLICY_NONE = 0,
    FULLMAG_FEM_HOST_THREAD_POLICY_EXTERNAL_AUTO_RESOLVED = 1,
    FULLMAG_FEM_HOST_THREAD_POLICY_SMALL_MESH = 2,
    FULLMAG_FEM_HOST_THREAD_POLICY_MEDIUM_MESH = 3,
    FULLMAG_FEM_HOST_THREAD_POLICY_GPU_DEFAULT_ONE = 4,
    FULLMAG_FEM_HOST_THREAD_POLICY_AUTO_UNCAPPED = 5,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_steady_transport_execution_lane {
    FULLMAG_FEM_STEADY_TRANSPORT_CPU_DOUBLE = 1,
    FULLMAG_FEM_STEADY_TRANSPORT_GPU_DOUBLE = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_steady_transport_interface_model {
    FULLMAG_FEM_STEADY_TRANSPORT_TRANSPARENT_CONFORMING_H1 = 1,
    FULLMAG_FEM_STEADY_TRANSPORT_MIXING_BROKEN_H1 = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_steady_transport_charge_gauge {
    FULLMAG_FEM_STEADY_TRANSPORT_BOUNDARY_REFERENCE = 1,
    FULLMAG_FEM_STEADY_TRANSPORT_ZERO_MEAN_POTENTIAL = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub execution_lane: fullmag_fem_steady_transport_execution_lane,
    pub interface_model: fullmag_fem_steady_transport_interface_model,
    pub charge_gauge: fullmag_fem_steady_transport_charge_gauge,
    pub constitutive_version: *const c_char,
    pub operator_version: *const c_char,
    pub physical_residual_version: *const c_char,
    pub mesh: fullmag_fem_mesh_desc,
    pub charge_conductivity_spm_per_element: *const f64,
    pub charge_conductivity_spm_per_element_len: u64,
    pub magnetization_xyz: *const f64,
    pub magnetization_xyz_len: u64,
    pub sigma_s_spm: f64,
    pub polarization_p: f64,
    pub theta_sh: f64,
    pub lambda_sf_m: f64,
    pub has_lambda_j: i32,
    pub lambda_j_m: f64,
    pub has_lambda_phi: i32,
    pub lambda_phi_m: f64,
    pub gamma_e_per_ts: f64,
    pub saturation_magnetization_apm: f64,
    pub relative_tolerance: f64,
    pub absolute_tolerance: f64,
    pub maximum_iterations: u32,
    pub charge_dirichlet_boundary_attributes: *const u32,
    pub charge_dirichlet_values_v: *const f64,
    pub charge_dirichlet_count: u64,
    pub spin_dirichlet_boundary_attributes: *const u32,
    pub spin_dirichlet_values_v: *const f64,
    pub spin_dirichlet_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_m2_request_v1 {
    pub base: fullmag_fem_steady_transport_request_v1,
    pub sigma_parallel_spm: f64,
    pub sigma_perpendicular_spm: f64,
    pub sigma_ahe_spm: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_source_cut_face_pair_v1 {
    pub minus_face_vertex_ids: [u64; 3],
    pub plus_face_vertex_ids: [u64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_source_cut_v1 {
    pub id: *const c_char,
    pub translation_m: [f64; 3],
    pub potential_drop_v: f64,
    pub face_pairs: *const fullmag_fem_steady_transport_rt0_source_cut_face_pair_v1,
    pub face_pair_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_boundary_face_v1 {
    pub face_vertex_ids: [u64; 3],
    pub role: u32,
    pub circuit_id: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1 {
    pub version: *const c_char,
    pub local_to_stable_vertex_ids: *const u64,
    pub local_to_stable_vertex_ids_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_identity_v1 {
    pub source_module_id: *const c_char,
    pub source_state_revision: *const c_char,
    pub source_field_digest: *const c_char,
    pub conductivity_digest: *const c_char,
    pub mesh_revision: *const c_char,
    pub topology_revision: *const c_char,
    pub geometry_digest: *const c_char,
    pub envelope_revision: *const c_char,
    pub envelope_digest: *const c_char,
    pub evaluated_envelope_multiplier: f64,
    pub evaluation_time_s: f64,
    pub stage_identity: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_closed_geometry_closure_v1 {
    pub operator_version: *const c_char,
    pub revision: *const c_char,
    pub digest: *const c_char,
    pub source_cuts: *const fullmag_fem_steady_transport_rt0_source_cut_v1,
    pub source_cut_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_interface_pair_v1 {
    pub transport_face_vertex_ids: [u64; 3],
    pub lead_face_vertex_ids: [u64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_external_lead_closure_v1 {
    pub operator_version: *const c_char,
    pub revision: *const c_char,
    pub digest: *const c_char,
    pub drive_id: *const c_char,
    pub outer_electrode_potential_drop_v: f64,
    pub lead_mesh: fullmag_fem_mesh_desc,
    pub lead_conductivity_spm_per_element: *const f64,
    pub lead_conductivity_spm_per_element_len: u64,
    pub lead_stable_vertex_identities: fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1,
    pub interface_pairs: *const fullmag_fem_steady_transport_rt0_interface_pair_v1,
    pub interface_pair_count: u64,
    pub minus_outer_electrode_face_vertex_ids: *const u64,
    pub minus_outer_electrode_face_count: u64,
    pub plus_outer_electrode_face_vertex_ids: *const u64,
    pub plus_outer_electrode_face_count: u64,
    pub lead_conductivity_digest: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub base: fullmag_fem_steady_transport_request_v1,
    pub closure_kind: u32,
    pub reserved_closure: u32,
    pub identity: fullmag_fem_steady_transport_rt0_identity_v1,
    pub pins: fullmag_fem_steady_transport_rt0_identity_v1,
    pub stable_vertex_identities: fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1,
    pub boundary_faces: *const fullmag_fem_steady_transport_rt0_boundary_face_v1,
    pub boundary_face_count: u64,
    pub closed_geometry: *const fullmag_fem_steady_transport_rt0_closed_geometry_closure_v1,
    pub external_lead: *const fullmag_fem_steady_transport_rt0_external_lead_closure_v1,
    pub algebraic_relative_tolerance: f64,
    pub physical_relative_gate: f64,
    pub physical_absolute_gate_a: f64,
    pub reference_mpi_gather_broadcast: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_face_flux_record_v1 {
    pub face_vertex_ids: [u64; 3],
    pub flux_a: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub rt0_dof_values: *mut f64,
    pub rt0_dof_values_capacity: u64,
    pub rt0_dof_values_len: u64,
    pub canonical_face_records: *mut fullmag_fem_steady_transport_rt0_face_flux_record_v1,
    pub canonical_face_records_capacity: u64,
    pub canonical_face_records_len: u64,
    pub converged: i32,
    pub max_element_divergence_a: f64,
    pub max_internal_face_jump_a: f64,
    pub net_outer_flux_a: f64,
    pub electrode_balance_relative: f64,
    pub max_closure_interface_mismatch_a: f64,
    pub scaled_kkt_residual: f64,
    pub correction_norm_mw: f64,
    pub operator_version: [c_char; 96],
    pub fe_space: [c_char; 32],
    pub flux_unit: [c_char; 16],
    pub canonical_face_digest: [c_char; 65],
    pub balance_certificate_digest: [c_char; 65],
    pub view_identity_digest: [c_char; 65],
    pub error_message: [c_char; 256],
    pub diagnostics_json: [c_char; 1024],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub electric_potential_v: *mut f64,
    pub electric_potential_v_capacity: u64,
    pub electric_potential_v_len: u64,
    pub stable_vertex_ids: *mut u64,
    pub stable_vertex_ids_capacity: u64,
    pub stable_vertex_ids_len: u64,
    pub vertex_xyz_m: *mut f64,
    pub vertex_xyz_m_capacity: u64,
    pub vertex_xyz_m_len: u64,
    pub stable_vertex_id_version: [c_char; 96],
    pub source_view_identity_digest: [c_char; 65],
    pub error_message: [c_char; 256],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_paired_charge_weak_reaction_v2 {
    pub minus_vertex_id: u64,
    pub plus_vertex_id: u64,
    pub minus_reaction_a: f64,
    pub plus_reaction_a: f64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_closed_loop_current_cell_v2 {
    pub source_element_index: u64,
    pub vertex_ids: [u64; 4],
    pub vertex_xyz_m: [f64; 12],
    pub center_xyz_m: [f64; 3],
    pub vertex_current_xyz_apm2: [f64; 12],
    pub center_current_xyz_apm2: [f64; 3],
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_closed_loop_source_snapshot_result_v2 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub cells: *mut fullmag_fem_closed_loop_current_cell_v2,
    pub cells_capacity: u64,
    pub cells_len: u64,
    pub source_current_a: f64,
    pub source_absolute_flux_a: f64,
    pub charge_relative_residual: f64,
    pub potential_jump_v: f64,
    pub gauge_mean_v: f64,
    pub max_paired_weak_flux_mismatch_a: f64,
    pub source_view_identity_digest: [c_char; 65],
    pub periodic_operator_version: [c_char; 96],
    pub closure_operator_version: [c_char; 96],
    pub error_message: [c_char; 256],
    pub paired_weak_reactions: *mut fullmag_fem_paired_charge_weak_reaction_v2,
    pub paired_weak_reactions_capacity: u64,
    pub paired_weak_reactions_len: u64,
    pub weak_reaction_ledger_version: [c_char; 96],
}
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_paired_charge_weak_reaction_v2>() == 32);
    assert!(std::mem::size_of::<fullmag_fem_closed_loop_current_cell_v2>() == 280);
    assert!(std::mem::size_of::<fullmag_fem_closed_loop_source_snapshot_result_v2>() == 728);
};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_oersted_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub rt0: fullmag_fem_steady_transport_rt0_request_v1,
    pub target_points_xyz: *const f64,
    pub target_points_xyz_len: u64,
    pub base_quadrature_order: i32,
    pub maximum_subdivision_depth: i32,
    pub absolute_tolerance_apm: f64,
    pub relative_tolerance: f64,
    pub maximum_source_target_pairs: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_oersted_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub rt0: fullmag_fem_steady_transport_rt0_result_v1,
    pub h_xyz_apm: *mut f64,
    pub h_xyz_apm_capacity: u64,
    pub h_xyz_apm_len: u64,
    pub source_target_pairs: u64,
    pub refined_pairs: u64,
    pub unconverged_pair_count: u64,
    pub maximum_pair_error_apm: f64,
    pub operator_version: [c_char; 96],
    pub source_view_identity_digest: [c_char; 65],
    pub error_message: [c_char; 256],
    pub diagnostics_json: [c_char; 1024],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_direct_oersted_target_record_v1 {
    pub target_xyz_m: [f64; 3],
    pub h_xyz_apm: [f64; 3],
    pub estimated_error_apm: f64,
    pub tolerance_apm: f64,
    pub roundoff_indicator_apm: f64,
    pub final_leaf_count: u64,
    pub kernel_evaluations: u64,
    pub ledger_leaf_visits: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_direct_oersted_snapshot_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub target_records: *mut fullmag_fem_direct_oersted_target_record_v1,
    pub target_records_capacity: u64,
    pub target_records_len: u64,
    pub source_target_pairs: u64,
    pub refined_pairs: u64,
    pub unconverged_pair_count: u64,
    pub maximum_pair_error_apm: f64,
    pub kernel_evaluations: u64,
    pub ledger_leaf_visits: u64,
    pub base_quadrature_order: i32,
    pub maximum_subdivision_depth: i32,
    pub absolute_tolerance_apm: f64,
    pub relative_tolerance: f64,
    pub relative_scale_floor_apm: f64,
    pub maximum_source_target_pairs: u64,
    pub maximum_final_leaves_per_target: u64,
    pub maximum_kernel_evaluations: u64,
    pub maximum_ledger_leaf_visits: u64,
    pub schema_version: [c_char; 96],
    pub operator_version: [c_char; 96],
    pub quadrature_scope: [c_char; 32],
    pub estimated_error_policy: [c_char; 96],
    pub roundoff_indicator_policy: [c_char; 96],
    pub source_view_identity_digest: [c_char; 65],
    pub error_message: [c_char; 256],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub rt0: fullmag_fem_steady_transport_rt0_request_v1,
    pub mu0_si: f64,
    pub relative_tolerance: f64,
    pub maximum_nd_dofs: i32,
    pub maximum_h1_dofs: i32,
    pub boundary_gauge_variant: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub rt0: fullmag_fem_steady_transport_rt0_result_v1,
    pub a_dofs_t_m: *mut f64,
    pub a_dofs_t_m_capacity: u64,
    pub a_dofs_t_m_len: u64,
    pub gauge_dofs_apm: *mut f64,
    pub gauge_dofs_apm_capacity: u64,
    pub gauge_dofs_apm_len: u64,
    pub compatible_b_dofs_t: *mut f64,
    pub compatible_b_dofs_t_capacity: u64,
    pub compatible_b_dofs_t_len: u64,
    pub compatible_h_dofs_apm: *mut f64,
    pub compatible_h_dofs_apm_capacity: u64,
    pub compatible_h_dofs_apm_len: u64,
    pub converged: i32,
    pub harmonic_count: i32,
    pub essential_nd_dof_count: i32,
    pub essential_h1_dof_count: i32,
    pub first_block_residual: f64,
    pub constraint_residual: f64,
    pub weak_ampere_residual: f64,
    pub compatible_divergence_residual: f64,
    pub source_pairing_norm: f64,
    pub operator_version: [c_char; 96],
    pub source_view_identity_digest: [c_char; 65],
    pub boundary_gauge_variant: [c_char; 64],
    pub error_message: [c_char; 256],
    pub diagnostics_json: [c_char; 1024],
    pub nodal_h_xyz_apm: *mut f64,
    pub nodal_h_xyz_apm_capacity: u64,
    pub nodal_h_xyz_apm_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_steady_transport_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub electric_potential_v: *mut f64,
    pub electric_potential_v_len: u64,
    pub charge_current_density_xyz_apm2: *mut f64,
    pub charge_current_density_xyz_apm2_len: u64,
    pub spin_potential_xyz_v: *mut f64,
    pub spin_potential_xyz_v_len: u64,
    pub spin_current_tensor_row_major_qia_apm2: *mut f64,
    pub spin_current_tensor_row_major_qia_apm2_len: u64,
    pub torque_xyz_per_s: *mut f64,
    pub torque_xyz_len: u64,
    pub charge_converged: i32,
    pub charge_iterations: u32,
    pub charge_relative_residual: f64,
    pub net_boundary_current_a: f64,
    pub current_density_volume_average_apm2: [f64; 3],
    pub spin_converged: i32,
    pub spin_iterations: u32,
    pub spin_relative_residual: f64,
    pub boundary_spin_flux_a: [f64; 3],
    pub reaction_integral_a: [f64; 3],
    pub angular_momentum_balance_apm2: [f64; 3],
    pub torque_volume_average_per_s: [f64; 3],
    pub torque_l2_per_s: f64,
    pub error_message: [c_char; 256],
    pub diagnostics_json: [c_char; 1024],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_charge_transport_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub execution_lane: fullmag_fem_steady_transport_execution_lane,
    pub charge_gauge: fullmag_fem_steady_transport_charge_gauge,
    pub constitutive_version: *const c_char,
    pub operator_version: *const c_char,
    pub physical_residual_version: *const c_char,
    pub mesh: fullmag_fem_mesh_desc,
    pub charge_conductivity_spm_per_element: *const f64,
    pub charge_conductivity_spm_per_element_len: u64,
    pub relative_tolerance: f64,
    pub absolute_tolerance: f64,
    pub maximum_iterations: u32,
    pub dirichlet_boundary_attributes: *const u32,
    pub dirichlet_boundary_values_v: *const f64,
    pub dirichlet_boundary_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_charge_transport_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub electric_potential_v: *mut f64,
    pub electric_potential_v_capacity: u64,
    pub electric_potential_v_len: u64,
    pub charge_current_density_xyz_apm2: *mut f64,
    pub charge_current_density_xyz_apm2_capacity: u64,
    pub charge_current_density_xyz_apm2_len: u64,
    pub charge_converged: i32,
    pub charge_iterations: u32,
    pub charge_relative_residual: f64,
    pub net_boundary_current_a: f64,
    pub current_density_volume_average_apm2: [f64; 3],
    pub error_message: [c_char; 256],
    pub diagnostics_json: [c_char; 1024],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_charge_transport_result_v2 {
    pub base: fullmag_fem_charge_transport_result_v1,
    pub dirichlet_boundary_currents_a: *mut f64,
    pub dirichlet_boundary_currents_a_capacity: u64,
    pub dirichlet_boundary_currents_a_len: u64,
}

pub const FULLMAG_FEM_CHARGE_TERMINAL_CURRENT_ABI_VERSION: u32 = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_charge_transport_request_v3 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub base: fullmag_fem_charge_transport_request_v1,
    pub terminal_attribute_offsets: *const u64,
    pub terminal_attribute_offsets_len: u64,
    pub terminal_boundary_attributes: *const u32,
    pub terminal_boundary_attributes_len: u64,
    pub requested_outward_currents_a: *const f64,
    pub terminal_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_charge_transport_result_v3 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub base: fullmag_fem_charge_transport_result_v1,
    pub terminal_voltages_v: *mut f64,
    pub terminal_voltages_v_capacity: u64,
    pub terminal_voltages_v_len: u64,
    pub measured_outward_currents_a: *mut f64,
    pub measured_outward_currents_a_capacity: u64,
    pub measured_outward_currents_a_len: u64,
    pub gauge_terminal_indices: *mut u32,
    pub gauge_terminal_indices_capacity: u64,
    pub gauge_terminal_indices_len: u64,
}

pub const FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY: usize = 96;
pub const FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_BOUNDARY_INSULATING: u32 = 1;
pub const FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_BOUNDARY_OUTER_ELECTRODE: u32 = 2;
pub const FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_BOUNDARY_DEVICE_INTERFACE: u32 = 3;
pub const FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_MAX_PAYLOAD_BYTES: usize = 128 << 20;
pub const FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_LAYOUT_FINGERPRINT: &str =
    "fullmag:fem-accepted-external-lead:abi:v1:canonical-owned-bundle";

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_accepted_external_lead_boundary_v1 {
    pub vertex_ids: [u64; 3],
    pub role: u32,
    pub reserved: u32,
    pub circuit_id: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_accepted_external_lead_branch_v1 {
    pub id: *const c_char,
    pub interface_pair_ids: *const *const c_char,
    pub interface_pair_count: u64,
    pub requested_device_outward_current_a: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_accepted_external_lead_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub charge: fullmag_fem_accepted_terminal_charge_request_v1,
    pub closure_revision: *const c_char,
    pub device_vertex_ids: *const u64,
    pub device_vertex_count: u64,
    pub lead_vertex_ids: *const u64,
    pub lead_vertex_count: u64,
    pub boundary_faces: *const fullmag_fem_accepted_external_lead_boundary_v1,
    pub boundary_face_count: u64,
    pub branches: *const fullmag_fem_accepted_external_lead_branch_v1,
    pub branch_count: u64,
    pub target_xyz_m: *const f64,
    pub target_count: u64,
    pub base_quadrature_order: i32,
    pub maximum_subdivision_depth: i32,
    pub absolute_tolerance_apm: f64,
    pub relative_tolerance: f64,
    pub maximum_source_target_pairs: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_accepted_external_lead_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub canonical_payload: *mut u8,
    pub canonical_payload_capacity: u64,
    pub canonical_payload_len: u64,
    pub digest_schema: [c_char; FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY],
    pub operator_version: [c_char; FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY],
    pub layout_fingerprint: [c_char; FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY],
    pub content_sha256: [c_char; 65],
    pub error_message: [c_char; 256],
}

pub const FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_DISPLAY_ABI_VERSION: u32 = 2;
pub const FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_DISPLAY_LAYOUT_FINGERPRINT: &str =
    "fullmag:fem-accepted-external-lead:abi:v2:owned-current-display";

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_accepted_external_lead_result_v2 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub canonical_payload: *mut u8,
    pub canonical_payload_capacity: u64,
    pub canonical_payload_len: u64,
    pub digest_schema: [c_char; FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY],
    pub operator_version: [c_char; FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY],
    pub layout_fingerprint: [c_char; FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY],
    pub content_sha256: [c_char; 65],
    pub error_message: [c_char; 256],
    pub current_display_payload: *mut u8,
    pub current_display_payload_capacity: u64,
    pub current_display_payload_len: u64,
    pub current_display_digest_schema: [c_char; FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY],
    pub current_display_operator_version: [c_char; FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY],
    pub current_display_content_sha256: [c_char; 65],
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_accepted_external_lead_boundary_v1>() == 40);
    assert!(std::mem::size_of::<fullmag_fem_accepted_external_lead_branch_v1>() == 32);
    assert!(std::mem::size_of::<fullmag_fem_accepted_external_lead_request_v1>() == 528);
    assert!(std::mem::align_of::<fullmag_fem_accepted_external_lead_request_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_request_v1, charge) == 16);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_request_v1, closure_revision) == 408);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_request_v1, target_xyz_m) == 480);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_request_v1, maximum_source_target_pairs) == 520);
    assert!(std::mem::size_of::<fullmag_fem_accepted_external_lead_result_v1>() == 656);
    assert!(std::mem::align_of::<fullmag_fem_accepted_external_lead_result_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v1, canonical_payload) == 16);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v1, content_sha256) == 328);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v1, error_message) == 393);
    assert!(std::mem::size_of::<fullmag_fem_accepted_external_lead_result_v2>() == 944);
    assert!(std::mem::align_of::<fullmag_fem_accepted_external_lead_result_v2>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v2, canonical_payload) == 16);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v2, content_sha256) == 328);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v2, error_message) == 393);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v2, current_display_payload) == 656);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v2, current_display_payload_capacity) == 664);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v2, current_display_payload_len) == 672);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v2, current_display_digest_schema) == 680);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v2, current_display_operator_version) == 776);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_external_lead_result_v2, current_display_content_sha256) == 872);
};

pub const FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_TEXT_CAPACITY: usize = 96;
pub const FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_MAX_PAYLOAD_BYTES: usize = 128 << 20;
pub const FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_LAYOUT_FINGERPRINT: &str =
    "fullmag:fem-accepted-terminal-charge:abi:v1:canonical-owned-record";

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_accepted_terminal_charge_terminal_v1 {
    pub id: *const c_char,
    pub boundary_face_vertex_ids: *const u64,
    pub face_count: u64,
    pub requested_outward_current_a: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_accepted_terminal_charge_interface_v1 {
    pub id: *const c_char,
    pub first_face_vertex_ids: [u64; 3],
    pub second_face_vertex_ids: [u64; 3],
    pub vertex_pairs: [[u64; 2]; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_accepted_terminal_charge_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub execution_lane: fullmag_fem_steady_transport_execution_lane,
    pub reserved_execution: u32,
    pub mesh: fullmag_fem_mesh_desc,
    pub stable_vertex_identities: fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1,
    pub conductivity_spm_per_element: *const f64,
    pub conductivity_spm_per_element_len: u64,
    pub terminals: *const fullmag_fem_accepted_terminal_charge_terminal_v1,
    pub terminal_count: u64,
    pub interfaces: *const fullmag_fem_accepted_terminal_charge_interface_v1,
    pub interface_count: u64,
    pub absolute_jump_tolerance_v: f64,
    pub relative_jump_tolerance: f64,
    pub algebraic_relative_tolerance: f64,
    pub maximum_iterations: u32,
    pub reserved_solver: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_accepted_terminal_charge_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub canonical_payload: *mut u8,
    pub canonical_payload_capacity: u64,
    pub canonical_payload_len: u64,
    pub digest_schema: [c_char; FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_TEXT_CAPACITY],
    pub operator_version: [c_char; FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_TEXT_CAPACITY],
    pub layout_fingerprint: [c_char; FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_TEXT_CAPACITY],
    pub content_sha256: [c_char; 65],
    pub error_message: [c_char; 256],
}

// Production builds enforce the new ABI independently of unit-test compilation.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_accepted_terminal_charge_terminal_v1>() == 32);
    assert!(std::mem::size_of::<fullmag_fem_accepted_terminal_charge_interface_v1>() == 104);
    assert!(std::mem::size_of::<fullmag_fem_accepted_terminal_charge_request_v1>() == 392);
    assert!(std::mem::align_of::<fullmag_fem_accepted_terminal_charge_request_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_terminal_charge_request_v1, mesh) == 24);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_terminal_charge_request_v1, stable_vertex_identities) == 288);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_terminal_charge_request_v1, maximum_iterations) == 384);
    assert!(std::mem::size_of::<fullmag_fem_accepted_terminal_charge_result_v1>() == 656);
    assert!(std::mem::align_of::<fullmag_fem_accepted_terminal_charge_result_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_terminal_charge_result_v1, canonical_payload) == 16);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_terminal_charge_result_v1, content_sha256) == 328);
    assert!(std::mem::offset_of!(fullmag_fem_accepted_terminal_charge_result_v1, error_message) == 393);
};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
#[allow(non_snake_case)]
pub struct fullmag_fem_step_stats {
    pub step: u64,
    pub time_seconds: f64,
    pub dt_seconds: f64,
    pub mx: f64,
    pub my: f64,
    pub mz: f64,
    pub exchange_energy_joules: f64,
    pub demag_energy_joules: f64,
    pub external_energy_joules: f64,
    pub drive_energy_joules: f64,
    pub anisotropy_energy_joules: f64,
    pub dmi_energy_joules: f64,
    pub total_energy_joules: f64,
    pub magnetoelastic_energy_joules: f64,
    pub max_effective_field_amplitude: f64,
    pub max_demag_field_amplitude: f64,
    pub max_rhs_amplitude: f64,
    pub max_torque_Apm: f64,
    pub demag_solve_count: u32,
    pub demag_linear_iterations: u32,
    pub demag_linear_residual: f64,
    pub wall_time_ns: u64,
    pub exchange_wall_time_ns: u64,
    pub demag_wall_time_ns: u64,
    pub demag_assemble_wall_time_ns: u64,
    pub demag_solve_wall_time_ns: u64,
    pub demag_solver_setup_wall_time_ns: u64,
    pub demag_solver_apply_wall_time_ns: u64,
    pub demag_solver_setup_reused: i32,
    pub demag_recover_wall_time_ns: u64,
    pub demag_energy_wall_time_ns: u64,
    pub rhs_wall_time_ns: u64,
    pub extra_energy_wall_time_ns: u64,
    pub snapshot_wall_time_ns: u64,
    pub relaxation_preconditioner_wall_time_ns: u64,
    pub relaxation_state_copy_wall_time_ns: u64,
    pub relaxation_state_upload_wall_time_ns: u64,
    pub relaxation_retraction_wall_time_ns: u64,
    pub relaxation_gradient_wall_time_ns: u64,
    pub relaxation_metric_wall_time_ns: u64,
    pub relaxation_line_search_wall_time_ns: u64,
    pub relaxation_update_wall_time_ns: u64,
    pub relaxation_preconditioner_cache_hits: u32,
    pub relaxation_preconditioner_cache_misses: u32,
    pub error_estimate: f64,
    pub rejected_attempts: u32,
    pub dt_suggested: f64,
    pub rhs_evaluations: u32,
    pub fsal_reused: i32,
    /// Requested OMP thread count (from env / config).
    pub requested_omp_threads: i32,
    /// Effective OMP thread count (after auto-capping).
    pub effective_omp_threads: i32,
    /// Native FEM CPU thread cap reason enum.
    pub cpu_thread_cap_reason: i32,
    /// Effective native BoomerAMG relaxation type; zero when AMG is inactive.
    pub demag_amg_relax_type: i32,
    pub demag_amg_coarsening: i32,
    pub demag_amg_interpolation: i32,
    pub demag_amg_aggressive_coarsening: i32,
    pub demag_amg_strength_threshold: f64,
    pub demag_amg_strength_threshold_is_set: i32,
    pub demag_amg_max_levels: i32,
    pub demag_amg_max_levels_is_set: i32,
    pub rk_transaction_capture_host_wall_time_ns: u64,
    pub rk_transaction_capture_device_elapsed_time_ns: u64,
    pub rk_transaction_capture_bytes: u64,
    pub rk_transaction_restore_host_wall_time_ns: u64,
    pub rk_transaction_restore_device_elapsed_time_ns: u64,
    pub rk_transaction_restore_bytes: u64,
    pub rk_transaction_rollback_count: u64,
    pub rk_transaction_commit_count: u64,
    pub demag_hypre_wait_in_enqueue_wall_time_ns: u64,
    pub demag_hypre_host_api_wall_time_ns: u64,
    pub demag_hypre_device_elapsed_time_ns: u64,
    pub demag_hypre_wait_out_enqueue_wall_time_ns: u64,
    pub demag_hypre_event_wait_count: u64,
    pub demag_hypre_timed_solve_count: u64,
    pub demag_potential_order: i32,
    pub demag_potential_true_dof_count: u64,
    pub demag_variational_energy_joules: f64,
    pub demag_recovered_field_energy_joules: f64,
    pub rk_transaction_cpu_snapshot_allocation_count: u64,
    pub rk_transaction_peak_rss_bytes: u64,
}

pub const FULLMAG_FEM_ACCEPTED_ENERGY_PROOF_V1_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_accepted_energy_proof_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub accepted_energy_proof_available: i32,
    pub accepted_energy_delta_j: f64,
    pub accepted_energy_roundoff_bound_j: f64,
    pub accepted_energy_delta_upper_j: f64,
    pub armijo_increment_rhs_j: f64,
}

pub const FULLMAG_FEM_SOLVER_ATTEMPT_RECORD_V1_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_solver_attempt_record_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub attempt: u64,
    pub target_step: u64,
    pub time_seconds: f64,
    pub dt_attempt_seconds: f64,
    pub eta: f64,
    pub max_norm_defect: f64,
    pub max_spin_rotation: f64,
    pub decision: u32,
    pub reason: u32,
    pub dt_next_seconds: f64,
    pub demag_solve_count: u32,
    pub demag_linear_iterations: u32,
    pub demag_linear_residual: f64,
    pub rhs_evaluations: u32,
    pub estimator_order: i32,
}

pub const FULLMAG_FEM_SOLVER_ATTEMPT_RECORD_V2_ABI_VERSION: u32 = 2;
pub const FULLMAG_FEM_SOLVER_ERROR_NORM_NONE: u32 = 0;
pub const FULLMAG_FEM_SOLVER_ERROR_NORM_MAX: u32 = 1;
pub const FULLMAG_FEM_SOLVER_ERROR_NORM_MASS_WEIGHTED_RMS: u32 = 2;

pub const FULLMAG_FEM_ENDPOINT_CACHE_TELEMETRY_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_ENDPOINT_REFRESH_NOT_EVALUATED: u32 = 0;
pub const FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_HIT: u32 = 1;
pub const FULLMAG_FEM_ENDPOINT_REFRESH_NON_FSAL_TABLEAU: u32 = 2;
pub const FULLMAG_FEM_ENDPOINT_REFRESH_CANDIDATE_STATE_MISMATCH: u32 = 3;
pub const FULLMAG_FEM_ENDPOINT_REFRESH_ENDPOINT_TIME_MISMATCH: u32 = 4;
pub const FULLMAG_FEM_ENDPOINT_REFRESH_DYNAMIC_SOURCE_CHANGED: u32 = 5;
pub const FULLMAG_FEM_ENDPOINT_REFRESH_TRANSPORT_SOURCE_CHANGED: u32 = 6;
pub const FULLMAG_FEM_ENDPOINT_REFRESH_PROJECTION_MISMATCH: u32 = 7;
pub const FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_UNAVAILABLE: u32 = 8;

pub const FULLMAG_FEM_REPRESENTATION_RECEIPT_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_REPRESENTATION_SPACE_LOCAL_NODE_AOS: u32 = 1;
pub const FULLMAG_FEM_MATERIAL_LOCATION_SCALAR: u32 = 1;
pub const FULLMAG_FEM_MATERIAL_LOCATION_NODAL_P1: u32 = 2;
pub const FULLMAG_FEM_MATERIAL_LOCATION_ELEMENT_DG0: u32 = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_solver_attempt_record_v2 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub attempt: u64,
    pub target_step: u64,
    pub time_seconds: f64,
    pub dt_attempt_seconds: f64,
    pub eta: f64,
    pub max_norm_defect: f64,
    pub max_spin_rotation: f64,
    pub decision: u32,
    pub reason: u32,
    pub dt_next_seconds: f64,
    pub demag_solve_count: u32,
    pub demag_linear_iterations: u32,
    pub demag_linear_residual: f64,
    pub rhs_evaluations: u32,
    pub estimator_order: i32,
    pub error_norm_type: u32,
    pub active_node_count: u64,
    pub active_measure: f64,
    pub normalization_denominator: f64,
    pub max_scaled_error: f64,
    pub weighted_rms_error: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_endpoint_cache_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub final_rhs_evaluations: u64,
    pub extra_poisson_solves: u64,
    pub endpoint_cache_hits: u64,
    pub endpoint_refreshes: u64,
    pub accepted_step_wall_time_ns: u64,
    pub available: u32,
    pub final_refresh_reason: u32,
    pub cache_state_valid: u32,
    pub cache_time_valid: u32,
    pub cache_dynamic_sources_valid: u32,
    pub cache_transport_valid: u32,
    pub cache_projection_valid: u32,
}

pub const FULLMAG_FEM_CPU_FIXED_COUPLING_V1_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct fullmag_fem_cpu_transfer_diagnostics_v1 {
    pub state: u32,
    pub reason: [c_char; 256],
    pub build_count: u64,
    pub reuse_count: u64,
    pub nnz: u64,
    pub persistent_bytes: u64,
    pub setup_wall_time_ns: u64,
    pub setup_rss_baseline_bytes: u64,
    pub setup_observed_peak_rss_bytes: u64,
    pub setup_observed_peak_delta_bytes: u64,
    pub setup_estimated_peak_delta_bytes: u64,
}

impl Default for fullmag_fem_cpu_transfer_diagnostics_v1 {
    fn default() -> Self {
        Self {
            state: 0,
            reason: [0; 256],
            build_count: 0,
            reuse_count: 0,
            nnz: 0,
            persistent_bytes: 0,
            setup_wall_time_ns: 0,
            setup_rss_baseline_bytes: 0,
            setup_observed_peak_rss_bytes: 0,
            setup_observed_peak_delta_bytes: 0,
            setup_estimated_peak_delta_bytes: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_cpu_fixed_coupling_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub available: u32,
    pub rhs: fullmag_fem_cpu_transfer_diagnostics_v1,
    pub recovery: fullmag_fem_cpu_transfer_diagnostics_v1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_representation_receipt_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub state_space: u32,
    pub ms_location: u32,
    pub a_location: u32,
    pub reserved0: u32,
    pub local_node_count: u64,
    pub true_node_count: u64,
    pub periodic_map_revision: u64,
    pub representation_copy_count: u64,
    pub gather_scatter_bytes: u64,
    pub invalid_space_assertion_count: u64,
    pub hot_loop_representation_copy_count: u64,
    pub hot_loop_gather_scatter_bytes: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_device_info {
    pub name: [c_char; 128],
    pub is_gpu_enabled: i32,
    pub compute_capability_major: i32,
    pub compute_capability_minor: i32,
    pub driver_version: i32,
    pub runtime_version: i32,
    pub gpu_memory_free_bytes: u64,
    pub gpu_memory_total_bytes: u64,
}

pub const FULLMAG_FEM_RUNTIME_BUILD_INFO_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY: usize = 32;
pub const FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY: usize = 32;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_runtime_build_info {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mfem_version: [c_char; FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY],
}

pub const FULLMAG_FEM_RUNTIME_BUILD_INFO_V2_ABI_VERSION: u32 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_runtime_build_info_v2 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mfem_version: [c_char; FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY],
    pub hypre_version: [c_char; FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_availability_info {
    pub available: i32,
    pub built_with_mfem_stack: i32,
    pub built_with_cuda_runtime: i32,
    pub built_with_ceed: i32,
    pub native_fem_cpu_available: i32,
    pub native_fem_gpu_available: i32,
    pub native_fem_gpu_full_demag_available: i32,
    pub mfem_cuda_available: i32,
    pub hypre_gpu_available: i32,
    pub libceed_used_hot_path: i32,
    pub visible_cuda_device_count: i32,
    pub requested_gpu_index: i32,
    pub resolved_gpu_index: i32,
    pub gpu_memory_free_bytes: u64,
    pub gpu_memory_total_bytes: u64,
    pub reason: [c_char; 256],
    pub available_any: i32,
    pub available_cpu: i32,
    pub available_gpu: i32,
    pub reason_cpu: [c_char; 256],
    pub reason_gpu: [c_char; 256],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_frequency_domain_status {
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE = 1,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR = 2,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR = 3,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_SOLVE_ERROR = 4,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_ARTIFACT_ERROR = 5,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_INTERRUPTED = 6,
}

pub type fullmag_fem_frequency_domain_apply_callback = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        in_: *const f64,
        out: *mut f64,
        error_message: *mut c_char,
    ) -> fullmag_fem_frequency_domain_status,
>;

pub type fullmag_fem_frequency_domain_complex_apply_callback = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        in_real: *const f64,
        in_imag: *const f64,
        out_real: *mut f64,
        out_imag: *mut f64,
        error_message: *mut c_char,
    ) -> fullmag_fem_frequency_domain_status,
>;

pub type fullmag_fem_frequency_domain_apply_with_potential_callback = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        in_: *const f64,
        out: *mut f64,
        out_phi: *mut f64,
        out_phi_len: u64,
        error_message: *mut c_char,
    ) -> fullmag_fem_frequency_domain_status,
>;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_frequency_domain_study_kind {
    FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_RESPONSE = 1,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_EIGENMODES = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_frequency_domain_execution_lane {
    FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_VALIDATION = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU = 1,
    FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_GPU = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_frequency_domain_phase_convention {
    FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_modal_execution_target {
    FULLMAG_FEM_MODAL_EXECUTION_AUTO = 0,
    FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_CPU = 1,
    FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU = 2,
    FULLMAG_FEM_MODAL_EXECUTION_VALIDATION = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_modal_scalar_representation {
    FULLMAG_FEM_MODAL_SCALAR_REAL_SPLIT = 0,
    FULLMAG_FEM_MODAL_SCALAR_COMPLEX_DOUBLE = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_modal_result_field_representation {
    FULLMAG_FEM_MODAL_RESULT_TANGENT_Q = 0,
    FULLMAG_FEM_MODAL_RESULT_CARTESIAN_DELTA_M = 1,
    FULLMAG_FEM_MODAL_RESULT_TANGENT_Q_AND_CARTESIAN_DELTA_M = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_modal_spectral_transform_kind {
    FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_AUTO = 0,
    FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_SHIFT_INVERT = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_frequency_domain_drive_kind {
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_UNSPECIFIED = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_DYNAMIC_FIELD_PHASOR_A_PER_M = 1,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_TANGENT_RHS = 2,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_CARTESIAN_TORQUE_PHASOR = 3,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_STT_CURRENT_PHASOR = 4,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_COUPLED_EXTERNAL_PROVIDER = 5,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_availability_request {
    pub study_kind: fullmag_fem_frequency_domain_study_kind,
    pub requires_driven_solver: i32,
    pub requires_modal_solver: i32,
    pub requires_static_periodic_boundary: i32,
    pub requires_floquet_boundary: i32,
    pub requires_nonzero_k_dynamic_demag: i32,
    pub requires_gpu: i32,
    pub strict_device: i32,
    pub has_floquet_k_vector: i32,
    pub floquet_k_vector_rad_per_m: [f64; 3],
    pub phase_convention: fullmag_fem_frequency_domain_phase_convention,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_availability_info {
    pub status: fullmag_fem_frequency_domain_status,
    pub driven_response_available: i32,
    pub modal_solver_available: i32,
    pub static_periodic_response_available: i32,
    pub floquet_modal_available: i32,
    pub floquet_response_available: i32,
    pub dynamic_demag_k_available: i32,
    pub gpu_available: i32,
    pub status_name: [c_char; 64],
    pub study_kind_name: [c_char; 64],
    pub reason: [c_char; 256],
    pub diagnostics_json: [c_char; 512],
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_frequency_domain_dependency_info {
    pub petsc_available: i32,
    pub slepc_available: i32,
    pub modal_eigen_native_cpu_slepc_available: i32,
    pub petsc_version: [c_char; 64],
    pub slepc_version: [c_char; 64],
    pub petsc_pkgconfig_dir: [c_char; 256],
    pub slepc_pkgconfig_dir: [c_char; 256],
    pub petsc_find_module_file: [c_char; 256],
    pub slepc_find_module_file: [c_char; 256],
    pub petsc_library_path: [c_char; 256],
    pub slepc_library_path: [c_char; 256],
    pub reason: [c_char; 256],
    pub diagnostics_json: [c_char; 1024],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_sweep_progress {
    pub total_frequency_points: u64,
    pub completed_frequency_points: u64,
    pub written_frequency_point_artifacts: u64,
    pub current_frequency_hz: f64,
    pub partial_artifacts_available: i32,
    pub latest_artifact_manifest_path: [c_char; 256],
    pub progress_json: [c_char; 512],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_progress {
    pub frequency_index: u64,
    pub completed_frequency_count: u64,
    pub total_frequency_count: u64,
    pub iteration_count: u64,
    pub frequency_hz: f64,
    pub residual_l2_norm: f64,
    pub relative_residual_l2_norm: f64,
    pub converged: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_exchange_edge {
    pub node_i: u64,
    pub node_j: u64,
    pub stiffness: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_periodic_node_pair {
    pub node_a: u64,
    pub node_b: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_floquet_periodic_pair {
    pub pair_id: *const c_char,
    pub node_a: u64,
    pub node_b: u64,
    pub has_translation: i32,
    pub translation_m: [f64; 3],
    pub has_phase: i32,
    pub phase_rad: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_frequency_domain_dmi_kind {
    FULLMAG_FEM_FREQUENCY_DOMAIN_DMI_INTERFACIAL = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DMI_BULK = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_dmi_element {
    pub kind: fullmag_fem_frequency_domain_dmi_kind,
    pub node_indices: [u32; 4],
    pub shape: [f64; 4],
    pub grad_shape: [f64; 12],
    pub weight: f64,
    pub d: f64,
    pub normal: [f64; 3],
}

pub const FULLMAG_FEM_FREQUENCY_DOMAIN_ARTIFACT_IDENTITY_V1: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemFrequencyDomainArtifactIdentityV1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub session_id: *const c_char,
    pub run_id: *const c_char,
    pub stage_id: *const c_char,
    pub runtime_id: *const c_char,
}

const _: () = {
    assert!(std::mem::size_of::<FullmagFemFrequencyDomainArtifactIdentityV1>() == 40);
    assert!(std::mem::align_of::<FullmagFemFrequencyDomainArtifactIdentityV1>() == 8);
    assert!(std::mem::offset_of!(FullmagFemFrequencyDomainArtifactIdentityV1, abi_version) == 0);
    assert!(std::mem::offset_of!(FullmagFemFrequencyDomainArtifactIdentityV1, struct_size) == 4);
    assert!(std::mem::offset_of!(FullmagFemFrequencyDomainArtifactIdentityV1, session_id) == 8);
    assert!(std::mem::offset_of!(FullmagFemFrequencyDomainArtifactIdentityV1, run_id) == 16);
    assert!(std::mem::offset_of!(FullmagFemFrequencyDomainArtifactIdentityV1, stage_id) == 24);
    assert!(std::mem::offset_of!(FullmagFemFrequencyDomainArtifactIdentityV1, runtime_id) == 32);
};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_sparse_csr_f64_view {
    pub num_rows: u64,
    pub num_cols: u64,
    pub nnz: u64,
    pub row_ptr: *const u32,
    pub col_indices: *const u32,
    pub values: *const f64,
}

pub const FULLMAG_FEM_DEMAG_POISSON_SPARSE_BLOCKS_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_demag_poisson_sparse_blocks {
    pub abi_version: u32,
    pub struct_size: u32,
    pub is_periodic_reduced: u32,
    pub reserved: u32,
    pub full_node_count: u64,
    pub phi_dof_count: u64,
    pub magnetic_node_count: u64,
    pub ess_tdof_count: u64,
    pub poisson_matrix: fullmag_fem_sparse_csr_f64_view,
    pub rhs_x: fullmag_fem_sparse_csr_f64_view,
    pub rhs_y: fullmag_fem_sparse_csr_f64_view,
    pub rhs_z: fullmag_fem_sparse_csr_f64_view,
    pub recovery_x: fullmag_fem_sparse_csr_f64_view,
    pub recovery_y: fullmag_fem_sparse_csr_f64_view,
    pub recovery_z: fullmag_fem_sparse_csr_f64_view,
    pub magnetic_node_indices: *const u32,
    pub ess_tdofs: *const u32,
    pub periodic_reduced_node: *const u32,
    pub owner_state: *mut c_void,
}

pub const FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_AUTO: u32 = 0;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_DISABLED: u32 = 1;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_REQUIRED: u32 = 2;

pub const FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_OPTIONS_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_LINEARIZATION_PHYSICS_V1_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_gpu_direct_options {
    pub abi_version: u32,
    pub struct_size: u32,
    pub gpu_direct_policy: u32,
    pub reserved: u32,
    pub demag_sparse_blocks: *const fullmag_fem_demag_poisson_sparse_blocks,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_linearization_physics_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub flags: u32,
    pub reserved: u32,
    pub exchange_inv_mu0_ms_volume: *const f64,
    pub exchange_inv_mu0_ms_volume_len: u64,
    pub static_h_eff_parallel_a_per_m: *const f64,
    pub static_h_eff_parallel_a_per_m_len: u64,
    pub h_drive_tangent_real: *const f64,
    pub h_drive_tangent_real_len: u64,
    pub h_drive_tangent_imag: *const f64,
    pub h_drive_tangent_imag_len: u64,
    pub observable_node_volumes_m3: *const f64,
    pub observable_node_volumes_m3_len: u64,
    pub excitation_kind: *const c_char,
}

const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_sparse_csr_f64_view>() == 48);
    assert!(std::mem::align_of::<fullmag_fem_sparse_csr_f64_view>() == 8);
    assert!(std::mem::size_of::<fullmag_fem_demag_poisson_sparse_blocks>() == 416);
    assert!(std::mem::align_of::<fullmag_fem_demag_poisson_sparse_blocks>() == 8);
    assert!(
        std::mem::offset_of!(fullmag_fem_demag_poisson_sparse_blocks, poisson_matrix) == 48
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_demag_poisson_sparse_blocks,
            magnetic_node_indices
        ) == 384
    );
    assert!(std::mem::offset_of!(fullmag_fem_demag_poisson_sparse_blocks, owner_state) == 408);
    assert!(std::mem::size_of::<fullmag_fem_frequency_domain_gpu_direct_options>() == 24);
    assert!(std::mem::align_of::<fullmag_fem_frequency_domain_gpu_direct_options>() == 8);
    assert!(
        std::mem::offset_of!(
            fullmag_fem_frequency_domain_gpu_direct_options,
            gpu_direct_policy
        ) == 8
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_frequency_domain_gpu_direct_options,
            demag_sparse_blocks
        ) == 16
    );
    assert!(
        std::mem::size_of::<fullmag_fem_frequency_domain_linearization_physics_v1>() == 104
    );
    assert!(
        std::mem::align_of::<fullmag_fem_frequency_domain_linearization_physics_v1>() == 8
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_frequency_domain_linearization_physics_v1,
            exchange_inv_mu0_ms_volume
        ) == 16
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_frequency_domain_linearization_physics_v1,
            excitation_kind
        ) == 96
    );
};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_driven_response_request {
    pub node_count: u64,
    pub tangent_dof_count: u64,
    pub alpha: f64,
    pub gamma0: f64,
    pub requested_execution_lane: fullmag_fem_frequency_domain_execution_lane,
    pub frequencies_hz: *const f64,
    pub frequency_count: u64,
    pub output_directory: *const c_char,
    pub write_response_fields: i32,
    pub write_partial_artifacts: i32,
    pub operator_diagnostics_json: *const c_char,
    pub cancel_requested: Option<unsafe extern "C" fn(user_data: *mut c_void) -> i32>,
    pub cancel_user_data: *mut c_void,
    pub progress_callback: Option<
        unsafe extern "C" fn(
            user_data: *mut c_void,
            progress: *const fullmag_fem_frequency_domain_progress,
        ),
    >,
    pub progress_user_data: *mut c_void,
    pub tiny_validation_enabled: i32,
    pub tiny_validation_tangent_dof_count: u64,
    pub tiny_validation_stiffness_matrix_row_major: *const f64,
    pub tiny_validation_mass_matrix_row_major: *const f64,
    pub tiny_validation_stiffness_diagonal: *const f64,
    pub tiny_validation_mass_diagonal: *const f64,
    pub tiny_validation_drive_real: *const f64,
    pub mfem_operator_enabled: i32,
    pub mfem_include_zeeman: i32,
    pub mfem_equilibrium_m: *const f64,
    pub mfem_h_ext_a_per_m: *const f64,
    pub mfem_uniaxial_anisotropy_axis: *const f64,
    pub mfem_uniaxial_anisotropy_field_a_per_m: f64,
    pub mfem_alpha_per_node: *const f64,
    pub mfem_drive_real: *const f64,
    pub mfem_exchange_edges: *const fullmag_fem_frequency_domain_exchange_edge,
    pub mfem_exchange_edge_count: u64,
    pub mfem_dmi_elements: *const fullmag_fem_frequency_domain_dmi_element,
    pub mfem_dmi_element_count: u64,
    pub mfem_dmi_lumped_mass: *const f64,
    pub mfem_dmi_ms_field: *const f64,
    pub mfem_dmi_uniform_ms: f64,
    pub tiny_validation_drive_imag: *const f64,
    pub mfem_drive_imag: *const f64,
    pub mfem_static_periodic_node_pairs: *const fullmag_fem_frequency_domain_periodic_node_pair,
    pub mfem_static_periodic_node_pair_count: u64,
    pub has_floquet_k_vector: i32,
    pub floquet_k_vector_rad_per_m: [f64; 3],
    pub phase_convention: fullmag_fem_frequency_domain_phase_convention,
    pub drive_kind: fullmag_fem_frequency_domain_drive_kind,
    pub require_nonzero_rhs: i32,
    pub mfem_floquet_periodic_pairs: *const fullmag_fem_frequency_domain_floquet_periodic_pair,
    pub mfem_floquet_periodic_pair_count: u64,
    pub requires_periodic_airbox_dynamic_demag: i32,
    pub requires_floquet_airbox_dynamic_demag: i32,
    pub magnetic_periodic_constraint_set_count: u64,
    pub magnetostatic_periodic_constraint_set_count: u64,
    pub periodic_airbox_delta_m_tangent_dof_count: u64,
    pub periodic_airbox_delta_phi_dof_count: u64,
    pub periodic_airbox_magnetostatic_periodic_node_pairs:
        *const fullmag_fem_frequency_domain_periodic_node_pair,
    pub periodic_airbox_magnetostatic_periodic_node_pair_count: u64,
    pub periodic_airbox_coupled_block_enabled: i32,
    pub periodic_airbox_coupled_block_delta_m_tangent_dof_count: u64,
    pub periodic_airbox_coupled_block_delta_phi_dof_count: u64,
    pub periodic_airbox_coupled_block_stiffness_matrix_row_major: *const f64,
    pub periodic_airbox_coupled_block_mass_matrix_row_major: *const f64,
    pub periodic_airbox_coupled_block_apply_stiffness: fullmag_fem_frequency_domain_apply_callback,
    pub periodic_airbox_coupled_block_apply_mass: fullmag_fem_frequency_domain_apply_callback,
    pub periodic_airbox_coupled_block_apply_complex_stiffness:
        fullmag_fem_frequency_domain_complex_apply_callback,
    pub periodic_airbox_coupled_block_apply_complex_mass:
        fullmag_fem_frequency_domain_complex_apply_callback,
    pub periodic_airbox_coupled_block_operator_user_data: *mut c_void,
    pub periodic_airbox_coupled_block_drive_real: *const f64,
    pub periodic_airbox_coupled_block_drive_imag: *const f64,
    pub mfem_apply_demag_tangent: fullmag_fem_frequency_domain_apply_callback,
    pub mfem_demag_tangent_user_data: *mut c_void,
    pub mfem_demag_tangent_matrix_row_major: *const f64,
    pub mfem_observable_ms_field: *const f64,
    pub mfem_observable_ms_field_len: u64,
    pub mfem_observable_uniform_ms: f64,
    pub abi_version: u32,
    pub reserved_contract_flags: u32,
    pub struct_size: u64,
    pub solver_relative_tolerance: f64,
    pub solver_absolute_tolerance: f64,
    pub solver_max_iterations: u64,
    pub solver_restart_iterations: u64,
    pub solver_progress_interval_iterations: u64,
    pub tiny_validation_stiffness_matrix_value_count: u64,
    pub tiny_validation_mass_matrix_value_count: u64,
    pub tiny_validation_stiffness_diagonal_value_count: u64,
    pub tiny_validation_mass_diagonal_value_count: u64,
    pub tiny_validation_drive_real_value_count: u64,
    pub tiny_validation_drive_imag_value_count: u64,
    pub mfem_equilibrium_m_value_count: u64,
    pub mfem_h_ext_value_count: u64,
    pub mfem_uniaxial_anisotropy_axis_value_count: u64,
    pub mfem_alpha_value_count: u64,
    pub mfem_drive_real_value_count: u64,
    pub mfem_drive_imag_value_count: u64,
    pub mfem_dmi_lumped_mass_value_count: u64,
    pub mfem_dmi_ms_field_value_count: u64,
    pub mfem_demag_tangent_matrix_value_count: u64,
    pub periodic_airbox_coupled_block_stiffness_matrix_value_count: u64,
    pub periodic_airbox_coupled_block_mass_matrix_value_count: u64,
    pub periodic_airbox_coupled_block_drive_real_value_count: u64,
    pub periodic_airbox_coupled_block_drive_imag_value_count: u64,
}

/// Backward-compatible bitfield encodings inside
/// `fullmag_fem_frequency_domain_driven_response_request.reserved_contract_flags`
/// (`0` = unspecified / use runtime default or environment fallback).
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK: u32 = 0x0000_000F;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT: u32 = 0;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_UNSPECIFIED: u32 = 0;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_AUTO: u32 = 1;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_GRAPH_DEMAG_COARSE: u32 = 2;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_DEMAG_COARSE: u32 = 3;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BLOCK_JACOBI: u32 = 4;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_NONE: u32 = 5;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_TWO_LEVEL: u32 = 6;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON: u32 = 7;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_RAS: u32 = 8;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_FP32: u32 = 9;

pub const FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK: u32 = 0x0000_00F0;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_SHIFT: u32 = 4;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_UNSPECIFIED: u32 = 0;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_DEVICE: u32 = 1;
pub const FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON: u32 = 2;

pub const fn pack_driven_response_contract_flags(
    preconditioner_variant: u32,
    gpu_demag_mode: u32,
) -> u32 {
    ((preconditioner_variant << FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT)
        & FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK)
        | ((gpu_demag_mode << FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_SHIFT)
            & FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK)
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_solve_result {
    pub status: fullmag_fem_frequency_domain_status,
    pub total_frequency_count: u64,
    pub completed_frequency_count: u64,
    pub written_frequency_point_artifacts: u64,
    pub error_message: *mut c_char,
    pub diagnostics_json: *mut c_char,
    pub result_json: *mut c_char,
    pub artifact_manifest_path: *mut c_char,
}

pub const FULLMAG_FEM_FREQUENCY_DOMAIN_LEGACY_ABI_VERSION: u32 = 12;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_PRIOR_ABI_VERSION: u32 = 13;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_PREVIOUS_ABI_VERSION: u32 = 14;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_V15_ABI_VERSION: u32 = 15;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION: u32 = 16;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION: u32 = 17;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_V18_ABI_VERSION: u32 = 18;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION: u32 = 19;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_ABI_VERSION: u32 = 18;
pub const FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION: u32 = 20;
pub const FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MODAL_GPU_MEASUREMENT_UNSPECIFIED: u32 = 0;
pub const FULLMAG_FEM_MODAL_GPU_MEASUREMENT_MEASURED: u32 = 1;
pub const FULLMAG_FEM_MODAL_GPU_MEASUREMENT_UNAVAILABLE: u32 = 2;
pub const FULLMAG_FEM_MODAL_GPU_MEASUREMENT_FAILED: u32 = 3;
pub const FULLMAG_FEM_MODAL_GPU_COVERAGE_SETUP: u64 = 1;
pub const FULLMAG_FEM_MODAL_GPU_COVERAGE_FULLMAG_HOT_LOOP: u64 = 2;
pub const FULLMAG_FEM_MODAL_GPU_COVERAGE_OBJECT_GRAPH: u64 = 4;
pub const FULLMAG_FEM_MODAL_GPU_COVERAGE_SCALAR_TELEMETRY: u64 = 8;
pub const FULLMAG_FEM_MODAL_GPU_COVERAGE_EXPORT: u64 = 16;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_SCHEMA: &[u8] =
    b"modal_exchange_material_view.v1\0";
pub const FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX: u32 = 1;
pub const FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_COUNT: usize = 7;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE: u32 = 1 << 0;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD: u32 = 1 << 1;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY: u32 = 1 << 2;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI: u32 = 1 << 3;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG: u32 = 1 << 4;
// Bits 5..8 are reserved by `crate::mtj_eigen::FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS`.
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_SURFACE_ANISOTROPY: u32 = 1 << 9;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_IEC: u32 = 1 << 10;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DAMPING: u32 = 1 << 11;
pub const FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_SCHEMA: &[u8] =
    b"modal_interactions_extension.v1\0";
pub const FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LOCAL_ROBIN: u32 = 1 << 0;
pub const FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_HAS_ROBIN_ORIGIN: u32 = 1 << 1;
pub const FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_DAMPING_PERTURBATIVE_FIRST_ORDER: u32 = 1 << 2;
pub const FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_ENFORCE_STATIC_DEMAG_P1_TORQUE: u32 = 1 << 3;
pub const FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE: u32 = 1 << 4;
pub const FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_DTN_ROBIN_STATIC_PURE_NEUMANN: u32 = 1 << 5;
pub const FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2: u32 = 1 << 6;
pub const FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P1: u32 = 1 << 7;
pub const FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG: u32 = 1 << 8;
pub const FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNSPECIFIED: u32 = 0;
pub const FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED: u32 = 1;
pub const FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNVERIFIABLE: u32 = 2;
pub const FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID: u32 = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullmagFemFrequencyDomainStatus {
    FULLMAG_FEM_FD_OK = 0,
    FULLMAG_FEM_FD_UNAVAILABLE = 1,
    FULLMAG_FEM_FD_VALIDATION_ERROR = 2,
    FULLMAG_FEM_FD_OPERATOR_ERROR = 3,
    FULLMAG_FEM_FD_SOLVE_ERROR = 4,
    FULLMAG_FEM_FD_ARTIFACT_ERROR = 5,
    FULLMAG_FEM_FD_INTERRUPTED = 6,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
#[allow(non_snake_case)]
pub struct FullmagFemLinearizedOperatorRequest {
    pub abi_version: u32,
    pub mesh_asset_id: *const c_char,
    pub equilibrium_source_kind: *const c_char,
    pub gamma_rad_s_T: f64,
    pub mu0_T_m_A: f64,
    pub alpha: f64,
    pub include_exchange: i32,
    pub include_demag: i32,
    pub demag_realization: *const c_char,
    pub damping_policy: *const c_char,
    pub spin_wave_bc_kind: *const c_char,
    pub k_vector_rad_m: *const f64,
    pub k_vector_len: i32,
    pub operator_diagnostics_json: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemCsrMatrixView {
    pub row_count: u64,
    pub column_count: u64,
    pub row_offsets: *const u32,
    pub row_offsets_len: u64,
    pub column_indices: *const u32,
    pub column_indices_len: u64,
    pub values: *const f64,
    pub values_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalCertificateV6Relation {
    pub source_node: u64,
    pub destination_node: u64,
    pub axis_mask: u32,
    pub kind: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalCertificateV6RegionRole {
    pub region_id: u32,
    pub part_role: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalCertificateV6ClassDigest {
    pub canonical_class_id: u64,
    pub member_count: u64,
    pub sha256: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalCertificateV6View {
    pub view_kind: u32,
    pub part_role: u32,
    pub part_identity: *const c_char,
    pub topology_fingerprint: *const c_char,
    pub node_count: u64,
    pub region_ids: *const u32,
    pub boundary_axis_masks: *const u32,
    pub region_roles: *const FullmagFemModalCertificateV6RegionRole,
    pub region_role_count: u64,
    pub generator_relations: *const FullmagFemModalCertificateV6Relation,
    pub generator_relation_count: u64,
    pub closure_relations: *const FullmagFemModalCertificateV6Relation,
    pub closure_relation_count: u64,
    pub require_complete_closure: u8,
    pub expected_class_ids: *const u64,
    pub expected_class_id_count: u64,
    pub expected_class_digests: *const FullmagFemModalCertificateV6ClassDigest,
    pub expected_class_digest_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalCertificateV6BindingRequest {
    pub schema_version: *const c_char,
    pub mesh_magnetic: FullmagFemModalCertificateV6View,
    pub payload_magnetic: FullmagFemModalCertificateV6View,
    pub mesh_scalar: FullmagFemModalCertificateV6View,
    pub payload_scalar: FullmagFemModalCertificateV6View,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalLinearizationDescriptor {
    pub abi_version: u32,
    pub reserved0: u32,
    pub struct_size: u64,
    pub schema_version: *const c_char,
    pub node_count: u64,
    pub tangent_dof_count: u64,
    pub coordinate_unit: *const c_char,
    pub magnetisation_unit: *const c_char,
    pub time_unit: *const c_char,
    pub frequency_unit: *const c_char,
    pub angular_frequency_unit: *const c_char,
    pub linearization_state_digest: *const c_char,
    pub equilibrium_digest: *const c_char,
    pub exchange_term_digest: *const c_char,
    pub field_term_digest: *const c_char,
    pub anisotropy_term_digest: *const c_char,
    pub dmi_term_digest: *const c_char,
    pub demag_term_digest: *const c_char,
    pub operator_input_digest: *const c_char,
    pub demag_provider_signature: *const c_char,
    pub term_presence_mask: u32,
    pub reserved_contract_flags: u32,
    pub tangent_frame_xyz: *const f64,
    pub tangent_frame_xyz_count: u64,
    pub equilibrium_m0_xyz: *const f64,
    pub equilibrium_m0_xyz_count: u64,
    pub effective_field_h_eff0_xyz: *const f64,
    pub effective_field_h_eff0_xyz_count: u64,
    pub external_field_h_ext0_xyz: *const f64,
    pub external_field_h_ext0_xyz_count: u64,
    pub alpha_per_node: *const f64,
    pub alpha_per_node_count: u64,
    pub uniaxial_axis_xyz: *const f64,
    pub uniaxial_axis_xyz_count: u64,
    pub uniaxial_anisotropy_field_a_per_m: *const f64,
    pub uniaxial_anisotropy_field_count: u64,
    pub saturation_magnetisation_a_per_m: *const f64,
    pub saturation_magnetisation_count: u64,
    pub uniform_saturation_magnetisation_a_per_m: f64,
    pub exchange_edges: *const fullmag_fem_frequency_domain_exchange_edge,
    pub exchange_edge_count: u64,
    pub dmi_elements: *const fullmag_fem_frequency_domain_dmi_element,
    pub dmi_element_count: u64,
    pub dmi_lumped_mass: *const f64,
    pub dmi_lumped_mass_count: u64,
    pub dmi_ms_field: *const f64,
    pub dmi_ms_field_count: u64,
    pub dmi_uniform_ms: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalExchangeMaterialView {
    pub abi_version: u32,
    pub reserved0: u32,
    pub struct_size: u64,
    pub schema_version: *const c_char,
    pub material_kind: u32,
    pub reserved1: u32,
    pub exchange_stiffness_j_per_m: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalSharedDomainPayload {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mesh: *const fullmag_fem_mesh_desc,
    pub equilibrium_m0_xyz: *const f64,
    pub equilibrium_m0_xyz_count: u64,
    pub saturation_magnetisation_a_per_m: *const f64,
    pub saturation_magnetisation_count: u64,
    pub uniform_saturation_magnetisation_a_per_m: f64,
    pub gamma0_m_per_a_s: f64,
    pub magnetic_a_qq_csr: FullmagFemCsrMatrixView,
    pub scalar_reduced_node: *const u32,
    pub scalar_reduced_node_count: u64,
    pub magnetic_reduced_node: *const u32,
    pub magnetic_reduced_node_count: u64,
    pub magnetic_pair_count: u64,
    pub airbox_pair_count: u64,
    pub boundary_kind: *const c_char,
    pub robin_beta: f64,
    pub boundary_marker: u32,
    pub equilibrium_digest: *const c_char,
    pub mesh_certificate_digest: *const c_char,
    pub mesh_certificate_schema: *const c_char,
    pub linearization_state_digest: *const c_char,
    pub linearization_m0_xyz: *const f64,
    pub linearization_m0_xyz_count: u64,
    pub linearization_h_eff0_xyz: *const f64,
    pub linearization_h_eff0_xyz_count: u64,
    pub linearization_h_demag0_xyz: *const f64,
    pub linearization_h_demag0_xyz_count: u64,
    pub linearization_phi0: *const f64,
    pub linearization_phi0_count: u64,
    pub equilibrium_id: *const c_char,
    pub mesh_snapshot_id: *const c_char,
    pub material_snapshot_id: *const c_char,
    pub physics_snapshot_id: *const c_char,
    pub boundary_snapshot_id: *const c_char,
    pub producer_run_id: *const c_char,
    pub equilibrium_content_sha256: *const c_char,
    pub demag_model: *const c_char,
    pub m0_norm_tolerance: f64,
    pub equilibrium_torque_relative_tolerance: f64,
    pub mesh_certificate_map_binding_digest: *const c_char,
    pub boundary_gauge_digest: *const c_char,
    pub bias_field_sample_index: u64,
    pub bias_field_sample_id: *const c_char,
    pub bias_field_sample_signature: *const c_char,
    pub magnetic_part_identity: *const c_char,
    pub airbox_part_identity: *const c_char,
    pub mesh_generation_identity: *const c_char,
    pub canonical_preimage: *const c_char,
    pub canonical_preimage_len: u64,
    pub canonical_preimage_sha256: *const c_char,
    pub magnetic_class_digest_sha256: *const c_char,
    pub scalar_class_digest_sha256: *const c_char,
    pub certificate_binding_status: u32,
    pub certificate_binding_reason: *const c_char,
    pub certificate_binding_v6: *const FullmagFemModalCertificateV6BindingRequest,
    pub linearization_descriptor: *const FullmagFemModalLinearizationDescriptor,
    pub exchange_material_view: *const FullmagFemModalExchangeMaterialView,
    pub acceptance_criterion: *const c_char,
    pub acceptance_metric_kind: *const c_char,
    pub acceptance_unit: *const c_char,
    pub acceptance_metric_value: f64,
    pub acceptance_threshold: f64,
    pub acceptance_certificate_sha256: *const c_char,
    pub interactions_extension: *const FullmagFemModalInteractionsExtensionV1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalIecPair {
    pub node_a: u32,
    pub node_b: u32,
    pub area_m2: f64,
    pub j1_j_per_m2: f64,
    pub j2_j_per_m2: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalInteractionsExtensionV1 {
    pub abi_version: u32,
    pub flags: u32,
    pub struct_size: u64,
    pub schema_version: *const c_char,
    pub exchange_stiffness_per_node_j_per_m: *const f64,
    pub exchange_stiffness_per_node_count: u64,
    pub uniform_ku1_j_per_m3: f64,
    pub uniform_ku2_j_per_m3: f64,
    pub ku1_per_node_j_per_m3: *const f64,
    pub ku1_per_node_count: u64,
    pub ku2_per_node_j_per_m3: *const f64,
    pub ku2_per_node_count: u64,
    pub uniform_uniaxial_axis_xyz: [f64; 3],
    pub uniaxial_axis_per_node_xyz: *const f64,
    pub uniaxial_axis_per_node_xyz_count: u64,
    pub uniform_kc1_j_per_m3: f64,
    pub uniform_kc2_j_per_m3: f64,
    pub uniform_kc3_j_per_m3: f64,
    pub kc1_per_node_j_per_m3: *const f64,
    pub kc1_per_node_count: u64,
    pub kc2_per_node_j_per_m3: *const f64,
    pub kc2_per_node_count: u64,
    pub kc3_per_node_j_per_m3: *const f64,
    pub kc3_per_node_count: u64,
    pub cubic_axis1_xyz: [f64; 3],
    pub cubic_axis2_xyz: [f64; 3],
    pub uniform_interfacial_dmi_j_per_m2: f64,
    pub uniform_bulk_dmi_j_per_m2: f64,
    pub uniform_rotated_interfacial_dmi_j_per_m2: f64,
    pub dmi_interface_normal_xyz: [f64; 3],
    pub interfacial_dmi_per_node_j_per_m2: *const f64,
    pub interfacial_dmi_per_node_count: u64,
    pub bulk_dmi_per_node_j_per_m2: *const f64,
    pub bulk_dmi_per_node_count: u64,
    pub surface_anisotropy_ks_j_per_m2: f64,
    pub surface_anisotropy_axis_xyz: [f64; 3],
    pub surface_anisotropy_boundary_marker: u32,
    pub reserved0: u32,
    pub iec_pairs: *const FullmagFemModalIecPair,
    pub iec_pair_count: u64,
    pub robin_origin_xyz: [f64; 3],
    pub static_demag_p1_transverse_torque_tolerance_a_per_m: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalEigenRequest {
    pub abi_version: u32,
    pub operator_request: FullmagFemLinearizedOperatorRequest,
    pub requested_mode_count: i32,
    pub target_kind: *const c_char,
    pub target_frequency_hz: f64,
    pub frequency_min_hz: f64,
    pub frequency_max_hz: f64,
    pub residual_tolerance: f64,
    pub max_outer_iterations: i32,
    pub max_linear_iterations: i32,
    pub output_directory: *const c_char,
    pub write_partial_artifacts: i32,
    pub completeness_policy: i32,
    pub eigensolver_family: i32,
    pub spectral_transform_kind: fullmag_fem_modal_spectral_transform_kind,
    pub cancel_user_data: *mut c_void,
    pub cancel_requested: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    pub progress_user_data: *mut c_void,
    pub progress_callback: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
    pub tiny_validation_enabled: i32,
    pub tiny_validation_tangent_dof_count: u64,
    pub tiny_validation_stiffness_matrix_row_major: *const f64,
    pub tiny_validation_mass_matrix_row_major: *const f64,
    pub tiny_validation_stiffness_diagonal: *const f64,
    pub tiny_validation_mass_diagonal: *const f64,
    pub mfem_operator_enabled: i32,
    pub mfem_tangent_dof_count: u64,
    pub mfem_stiffness_matrix_row_major: *const f64,
    pub mfem_gyrotropic_matrix_row_major: *const f64,
    pub mfem_mass_matrix_row_major: *const f64,
    pub mfem_linearized_pencil_dependency_digest: *const c_char,
    pub mfem_linearized_pencil_gamma0_m_per_a_s: f64,
    pub mfem_sparse_operator_enabled: i32,
    pub mfem_sparse_stiffness_csr: FullmagFemCsrMatrixView,
    pub mfem_sparse_gyrotropic_csr: FullmagFemCsrMatrixView,
    pub mfem_sparse_mass_csr: FullmagFemCsrMatrixView,
    pub has_floquet_k_vector: i32,
    pub floquet_k_vector_rad_per_m: [f64; 3],
    pub phase_convention: fullmag_fem_frequency_domain_phase_convention,
    pub mfem_floquet_periodic_pairs: *const fullmag_fem_frequency_domain_floquet_periodic_pair,
    pub mfem_floquet_periodic_pair_count: u64,
    pub poisson_airbox_block_enabled: i32,
    pub poisson_airbox_q_dof_count: u64,
    pub poisson_airbox_phi_dof_count: u64,
    pub poisson_airbox_a_qq_csr: FullmagFemCsrMatrixView,
    pub poisson_airbox_a_qphi_csr: FullmagFemCsrMatrixView,
    pub poisson_airbox_a_phiq_csr: FullmagFemCsrMatrixView,
    pub poisson_airbox_a_phiphi_csr: FullmagFemCsrMatrixView,
    pub poisson_airbox_b_qq_csr: FullmagFemCsrMatrixView,
    pub poisson_airbox_phi_mean_weights: *const f64,
    pub poisson_airbox_phi_mean_weights_count: u64,
    pub poisson_airbox_target_frequency_hz: f64,
    pub poisson_airbox_expected_reference_frequency_hz: f64,
    pub poisson_airbox_periodic_mesh_certificate_schema: *const c_char,
    pub poisson_airbox_magnetic_pair_count: u64,
    pub poisson_airbox_airbox_pair_count: u64,
    pub poisson_airbox_shift_invert_action_enabled: i32,
    pub poisson_airbox_shift_invert_action_device: i32,
    pub poisson_airbox_shift_sigma_real: f64,
    pub poisson_airbox_shift_sigma_imag: f64,
    pub poisson_airbox_shift_action_vector_real: *const f64,
    pub poisson_airbox_shift_action_vector_imag: *const f64,
    pub poisson_airbox_shift_action_vector_count: u64,
    pub poisson_airbox_outer_boundary_kind: *const c_char,
    pub poisson_airbox_robin_beta: f64,
    pub poisson_airbox_gauge_policy: *const c_char,
    pub poisson_airbox_gauge_reason: *const c_char,
    pub poisson_airbox_assembly_kind: *const c_char,
    pub dynamic_demag_k_tangent_matrix_row_major: *const f64,
    pub dynamic_demag_k_tangent_matrix_value_count: u64,
    pub struct_size: u64,
    pub execution_target: fullmag_fem_modal_execution_target,
    pub scalar_representation: fullmag_fem_modal_scalar_representation,
    pub result_field_representation: fullmag_fem_modal_result_field_representation,
    pub reserved_modal_contract_flags: u32,
    pub shared_domain_payload: *const FullmagFemModalSharedDomainPayload,
    pub mesh_generation_identity: *const c_char,
    pub canonical_preimage_sha256: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
#[allow(non_snake_case)]
pub struct FullmagFemDrivenResponseRequest {
    pub abi_version: u32,
    pub operator_request: FullmagFemLinearizedOperatorRequest,
    pub frequencies_hz: *const f64,
    pub frequency_count: i32,
    pub excitation_field_A_m: *const f64,
    pub excitation_field_len: i32,
    pub excitation_phase_rad: f64,
    pub residual_tolerance: f64,
    pub max_linear_iterations: i32,
    pub output_directory: *const c_char,
    pub write_partial_artifacts: i32,
    pub cancel_user_data: *mut c_void,
    pub cancel_requested: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    pub progress_user_data: *mut c_void,
    pub progress_callback: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemComplex64 {
    pub real: f64,
    pub imag: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemFrequencyDomainResult {
    pub abi_version: u32,
    pub status: FullmagFemFrequencyDomainStatus,
    pub error_message: *mut c_char,
    pub diagnostics_json: *mut c_char,
    pub result_json: *mut c_char,
    pub artifact_manifest_path: *mut c_char,
    pub mode_count: u64,
    pub q_dof_count: u64,
    pub phi_dof_count: u64,
    pub mode_lambda_count: u64,
    pub mode_q_complex_count: u64,
    pub mode_phi_complex_count: u64,
    pub mode_delta_m_xyz_complex_count: u64,
    pub mode_residual_count: u64,
    pub mode_cluster_id_count: u64,
    pub mode_lambda: *mut FullmagFemComplex64,
    pub mode_q_complex: *mut FullmagFemComplex64,
    pub mode_phi_complex: *mut FullmagFemComplex64,
    pub mode_delta_m_xyz_complex: *mut FullmagFemComplex64,
    pub mode_residuals: *mut f64,
    pub mode_cluster_ids: *mut u64,
    pub resolved_execution_target: fullmag_fem_modal_execution_target,
    pub resolved_scalar_representation: fullmag_fem_modal_scalar_representation,
    pub resolved_spectral_transform_kind: fullmag_fem_modal_spectral_transform_kind,
    pub result_flags: u32,
    pub struct_size: u64,
    pub resolved_fallback_state: u32,
    pub resolved_engine_id: *mut c_char,
    pub resolved_fallback_reason: *mut c_char,
    pub resolved_canonical_preimage_sha256: *mut c_char,
    pub resolved_certificate_binding_status: u32,
    pub resolved_certificate_binding_reason: *mut c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalGpuAttestationV1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub measurement_state: u32,
    pub fallback_state: u32,
    pub measurement_coverage_flags: u64,
    pub device_residency_verified: u32,
    pub production_shared_domain: u32,
    pub validation_only: u32,
    pub operator_kind: u32,
    pub hypre_memory_location: u32,
    pub hypre_execution_policy: u32,
    pub compute_capability_major: u32,
    pub compute_capability_minor: u32,
    pub cuda_driver_version: u32,
    pub cuda_runtime_version: u32,
    pub device_name: *mut c_char,
    pub mfem_version: *mut c_char,
    pub hypre_version: *mut c_char,
    pub petsc_version: *mut c_char,
    pub slepc_version: *mut c_char,
    pub petsc_vec_type: *mut c_char,
    pub petsc_matrix_type: *mut c_char,
    pub matshell_vec_type: *mut c_char,
    pub slepc_bv_type: *mut c_char,
    pub eps_type: *mut c_char,
    pub st_type: *mut c_char,
    pub ksp_type: *mut c_char,
    pub poisson_pc_type: *mut c_char,
    pub shift_pc_type: *mut c_char,
    pub last_invalidation_reason: *mut c_char,
    pub device_uuid: [u8; 16],
    pub object_graph_sha256: [u8; 32],
    pub native_trace_sha256: [u8; 32],
    pub source_snapshot_sha256: [u8; 32],
    pub runtime_manifest_sha256: [u8; 32],
    pub mesh_identity_sha256: [u8; 32],
    pub equilibrium_sha256: [u8; 32],
    pub certificate_sha256: [u8; 32],
    pub linearization_sha256: [u8; 32],
    pub material_sha256: [u8; 32],
    pub physics_sha256: [u8; 32],
    pub boundary_sha256: [u8; 32],
    pub gauge_sha256: [u8; 32],
    pub operator_terms_sha256: [u8; 32],
    pub solver_policy_sha256: [u8; 32],
    pub operator_key_sha256: [u8; 32],
    pub target_key_sha256: [u8; 32],
    pub session_context_sha256: [u8; 32],
    pub setup_h2d_count: u64,
    pub setup_h2d_bytes: u64,
    pub hot_loop_computational_h2d_count: u64,
    pub hot_loop_computational_h2d_bytes: u64,
    pub hot_loop_computational_d2h_count: u64,
    pub hot_loop_computational_d2h_bytes: u64,
    pub hot_loop_scalar_telemetry_d2h_count: u64,
    pub hot_loop_scalar_telemetry_d2h_bytes: u64,
    pub hot_loop_full_vector_crossings: u64,
    pub hot_loop_computational_host_syncs: u64,
    pub hot_loop_scalar_telemetry_syncs: u64,
    pub hot_loop_allocations: u64,
    pub export_d2h_count: u64,
    pub export_d2h_bytes: u64,
    pub device_memory_baseline_bytes: u64,
    pub device_memory_peak_bytes: u64,
    pub device_memory_final_bytes: u64,
    pub operator_dimension: u64,
    pub operator_apply_count: u64,
    pub poisson_solve_count: u64,
    pub poisson_iteration_count: u64,
    pub eps_iteration_count: u64,
    pub eps_restart_count: u64,
    pub eps_converged_reason: i64,
    pub operator_state_generation: u64,
    pub target_state_generation: u64,
    pub operator_reuse_count: u64,
    pub target_rebuild_count: u64,
    pub invalidation_flags: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemFrequencyDomainResultV20 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub scientific_result_v18: FullmagFemFrequencyDomainResult,
    pub gpu_attestation: *mut FullmagFemModalGpuAttestationV1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_frequency_domain_abi_layout {
    pub availability_request_size: u64,
    pub availability_request_phase_convention_offset: u64,
    pub availability_info_size: u64,
    pub availability_info_diagnostics_json_offset: u64,
    pub dependency_info_size: u64,
    pub dependency_info_modal_eigen_native_cpu_slepc_available_offset: u64,
    pub dependency_info_diagnostics_json_offset: u64,
    pub sweep_progress_size: u64,
    pub sweep_progress_progress_json_offset: u64,
    pub progress_size: u64,
    pub progress_converged_offset: u64,
    pub exchange_edge_size: u64,
    pub exchange_edge_stiffness_offset: u64,
    pub periodic_node_pair_size: u64,
    pub periodic_node_pair_node_b_offset: u64,
    pub floquet_periodic_pair_size: u64,
    pub floquet_periodic_pair_phase_rad_offset: u64,
    pub dmi_element_size: u64,
    pub dmi_element_normal_offset: u64,
    pub driven_response_request_size: u64,
    pub driven_response_request_abi_version_offset: u64,
    pub driven_response_request_struct_size_offset: u64,
    pub driven_response_request_requested_execution_lane_offset: u64,
    pub driven_response_request_progress_callback_offset: u64,
    pub driven_response_request_tiny_validation_drive_imag_offset: u64,
    pub driven_response_request_phase_convention_offset: u64,
    pub driven_response_request_drive_kind_offset: u64,
    pub driven_response_request_require_nonzero_rhs_offset: u64,
    pub driven_response_request_mfem_floquet_periodic_pair_count_offset: u64,
    pub driven_response_request_periodic_airbox_magnetostatic_periodic_node_pairs_offset: u64,
    pub driven_response_request_periodic_airbox_coupled_block_enabled_offset: u64,
    pub driven_response_request_periodic_airbox_coupled_block_apply_stiffness_offset: u64,
    pub driven_response_request_periodic_airbox_coupled_block_apply_complex_stiffness_offset: u64,
    pub driven_response_request_periodic_airbox_coupled_block_operator_user_data_offset: u64,
    pub driven_response_request_mfem_apply_demag_tangent_offset: u64,
    pub driven_response_request_mfem_demag_tangent_user_data_offset: u64,
    pub driven_response_request_mfem_demag_tangent_matrix_row_major_offset: u64,
    pub driven_response_request_solver_relative_tolerance_offset: u64,
    pub driven_response_request_solver_absolute_tolerance_offset: u64,
    pub driven_response_request_solver_max_iterations_offset: u64,
    pub driven_response_request_solver_restart_iterations_offset: u64,
    pub driven_response_request_solver_progress_interval_iterations_offset: u64,
    pub driven_response_request_tiny_validation_drive_real_value_count_offset: u64,
    pub driven_response_request_mfem_equilibrium_m_value_count_offset: u64,
    pub driven_response_request_mfem_drive_real_value_count_offset: u64,
    pub driven_response_request_periodic_airbox_coupled_block_drive_real_value_count_offset: u64,
    pub solve_result_size: u64,
    pub solve_result_artifact_manifest_path_offset: u64,
    pub modal_abi_schema: u64,
    pub modal_abi_version: u64,
    pub modal_eigen_request_size: u64,
    pub modal_eigen_request_struct_size_offset: u64,
    pub modal_eigen_request_shared_domain_payload_offset: u64,
    pub modal_shared_domain_payload_size: u64,
    pub modal_shared_domain_payload_struct_size_offset: u64,
    pub modal_shared_domain_payload_mesh_certificate_digest_offset: u64,
    pub modal_shared_domain_payload_map_binding_digest_offset: u64,
    pub modal_shared_domain_payload_bias_field_sample_id_offset: u64,
    pub modal_frequency_domain_result_size: u64,
    pub modal_frequency_domain_result_struct_size_offset: u64,
    pub modal_frequency_domain_result_resolved_engine_id_offset: u64,
    pub modal_csr_matrix_view_size: u64,
    pub modal_csr_matrix_view_values_len_offset: u64,
    pub modal_eigen_request_abi_version_offset: u64,
    pub modal_eigen_request_operator_request_offset: u64,
    pub modal_eigen_request_spectral_transform_kind_offset: u64,
    pub modal_eigen_request_execution_target_offset: u64,
    pub modal_eigen_request_scalar_representation_offset: u64,
    pub modal_eigen_request_result_field_representation_offset: u64,
    pub modal_shared_domain_payload_abi_version_offset: u64,
    pub modal_shared_domain_payload_mesh_offset: u64,
    pub modal_shared_domain_payload_magnetic_a_qq_csr_offset: u64,
    pub modal_shared_domain_payload_scalar_reduced_node_offset: u64,
    pub modal_shared_domain_payload_magnetic_reduced_node_offset: u64,
    pub modal_shared_domain_payload_magnetic_pair_count_offset: u64,
    pub modal_shared_domain_payload_airbox_pair_count_offset: u64,
    pub modal_shared_domain_payload_boundary_marker_offset: u64,
    pub modal_shared_domain_payload_mesh_certificate_schema_offset: u64,
    pub modal_shared_domain_payload_equilibrium_digest_offset: u64,
    pub modal_shared_domain_payload_linearization_state_digest_offset: u64,
    pub modal_shared_domain_payload_boundary_gauge_digest_offset: u64,
    pub modal_shared_domain_payload_bias_field_sample_index_offset: u64,
    pub modal_shared_domain_payload_bias_field_sample_signature_offset: u64,
    pub modal_shared_domain_payload_magnetic_part_identity_offset: u64,
    pub modal_shared_domain_payload_airbox_part_identity_offset: u64,
    pub modal_frequency_domain_result_abi_version_offset: u64,
    pub modal_frequency_domain_result_status_offset: u64,
    pub modal_frequency_domain_result_error_message_offset: u64,
    pub modal_frequency_domain_result_mode_lambda_offset: u64,
    pub modal_frequency_domain_result_resolved_execution_target_offset: u64,
    pub modal_frequency_domain_result_resolved_scalar_representation_offset: u64,
    pub modal_frequency_domain_result_resolved_spectral_transform_kind_offset: u64,
    pub modal_frequency_domain_result_resolved_fallback_state_offset: u64,
    pub modal_frequency_domain_result_resolved_fallback_reason_offset: u64,
    pub modal_csr_matrix_view_row_count_offset: u64,
    pub modal_csr_matrix_view_column_count_offset: u64,
    pub modal_csr_matrix_view_row_offsets_offset: u64,
    pub modal_csr_matrix_view_row_offsets_len_offset: u64,
    pub modal_csr_matrix_view_column_indices_offset: u64,
    pub modal_csr_matrix_view_column_indices_len_offset: u64,
    pub modal_csr_matrix_view_values_offset: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_modal_abi_layout_v2 {
    pub abi_version: u32,
    pub reserved0: u32,
    pub struct_size: u64,
    pub modal_abi_schema: u64,
    pub modal_eigen_request_size: u64,
    pub modal_linearized_operator_request_size: u64,
    pub modal_shared_domain_payload_size: u64,
    pub modal_frequency_domain_result_size: u64,
    pub modal_csr_matrix_view_size: u64,
    pub modal_eigen_request_field_count: u64,
    pub modal_eigen_request_field_offsets: [u64; 128],
    pub modal_linearized_operator_request_field_count: u64,
    pub modal_linearized_operator_request_field_offsets: [u64; 32],
    pub modal_shared_domain_payload_field_count: u64,
    pub modal_shared_domain_payload_field_offsets: [u64; 128],
    pub modal_frequency_domain_result_field_count: u64,
    pub modal_frequency_domain_result_field_offsets: [u64; 64],
    pub modal_csr_matrix_view_field_count: u64,
    pub modal_csr_matrix_view_field_offsets: [u64; 8],
    pub modal_certificate_v6_relation_size: u64,
    pub modal_certificate_v6_relation_field_count: u64,
    pub modal_certificate_v6_relation_field_offsets: [u64; 8],
    pub modal_certificate_v6_region_role_size: u64,
    pub modal_certificate_v6_region_role_field_count: u64,
    pub modal_certificate_v6_region_role_field_offsets: [u64; 4],
    pub modal_certificate_v6_class_digest_size: u64,
    pub modal_certificate_v6_class_digest_field_count: u64,
    pub modal_certificate_v6_class_digest_field_offsets: [u64; 8],
    pub modal_certificate_v6_view_size: u64,
    pub modal_certificate_v6_view_field_count: u64,
    pub modal_certificate_v6_view_field_offsets: [u64; 32],
    pub modal_certificate_v6_binding_request_size: u64,
    pub modal_certificate_v6_binding_request_field_count: u64,
    pub modal_certificate_v6_binding_request_field_offsets: [u64; 8],
}

impl Default for fullmag_fem_frequency_domain_modal_abi_layout_v2 {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

pub const FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V3: u32 = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_modal_abi_layout_v3 {
    pub v2: fullmag_fem_frequency_domain_modal_abi_layout_v2,
    pub modal_linearization_descriptor_size: u64,
    pub modal_linearization_descriptor_field_count: u64,
    pub modal_linearization_descriptor_field_offsets: [u64; 128],
    pub modal_exchange_material_view_size: u64,
    pub modal_exchange_material_view_field_count: u64,
    pub modal_exchange_material_view_field_offsets: [u64; 16],
}

impl Default for fullmag_fem_frequency_domain_modal_abi_layout_v3 {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

pub const FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V4: u32 = 4;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_modal_abi_layout_v4 {
    pub v3: fullmag_fem_frequency_domain_modal_abi_layout_v3,
    pub modal_acceptance_certificate_field_count: u64,
    pub modal_acceptance_certificate_field_offsets: [u64; 8],
}

impl Default for fullmag_fem_frequency_domain_modal_abi_layout_v4 {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

pub const FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V5: u32 = 5;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_modal_abi_layout_v5 {
    pub v4: fullmag_fem_frequency_domain_modal_abi_layout_v4,
    pub modal_frequency_domain_result_v20_size: u64,
    pub modal_frequency_domain_result_v20_align: u64,
    pub modal_frequency_domain_result_v20_field_count: u64,
    pub modal_frequency_domain_result_v20_field_offsets: [u64; 4],
    pub modal_gpu_attestation_v1_size: u64,
    pub modal_gpu_attestation_v1_align: u64,
    pub modal_gpu_attestation_v1_field_count: u64,
    pub modal_gpu_attestation_v1_field_offsets: [u64; 128],
}

impl Default for fullmag_fem_frequency_domain_modal_abi_layout_v5 {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

pub const FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V6: u32 = 6;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frequency_domain_modal_abi_layout_v6 {
    pub v5: fullmag_fem_frequency_domain_modal_abi_layout_v5,
    pub modal_shared_domain_payload_full_size: u64,
    pub modal_shared_domain_payload_interactions_extension_offset: u64,
    pub modal_iec_pair_size: u64,
    pub modal_iec_pair_align: u64,
    pub modal_iec_pair_field_count: u64,
    pub modal_iec_pair_field_offsets: [u64; 8],
    pub modal_interactions_extension_v1_size: u64,
    pub modal_interactions_extension_v1_align: u64,
    pub modal_interactions_extension_v1_field_count: u64,
    pub modal_interactions_extension_v1_field_offsets: [u64; 64],
}

impl Default for fullmag_fem_frequency_domain_modal_abi_layout_v6 {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_transfer_audit {
    pub h2d_bytes: u64,
    pub d2h_bytes: u64,
    pub host_read_count: u64,
    pub host_write_count: u64,
    pub host_read_write_count: u64,
    pub hot_loop_h2d_bytes: u64,
    pub hot_loop_d2h_bytes: u64,
    pub hot_loop_host_read_count: u64,
    pub hot_loop_host_write_count: u64,
    pub hot_loop_host_read_write_count: u64,
    pub hot_loop_host_sync_count: u64,
    pub hot_loop_exchange_h2d_bytes: u64,
    pub hot_loop_exchange_d2h_bytes: u64,
    pub hot_loop_exchange_host_sync_count: u64,
    pub hot_loop_compute_h2d_bytes: u64,
    pub hot_loop_compute_d2h_bytes: u64,
    pub hot_loop_compute_host_sync_count: u64,
    pub hot_loop_control_scalar_d2h_bytes: u64,
    pub hot_loop_control_scalar_host_sync_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_data_residency {
    FULLMAG_FEM_RESIDENCY_HOST_SOURCE_OF_TRUTH = 0,
    FULLMAG_FEM_RESIDENCY_MIXED = 1,
    FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_gpu_demag_mode {
    FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED = 0,
    FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON = 1,
    FULLMAG_FEM_GPU_DEMAG_HYBRID_CPU_POISSON = 2,
    FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_gpu_execution_request_v1 {
    FULLMAG_FEM_GPU_EXECUTION_REQUEST_COMPATIBILITY = 0,
    FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct fullmag_fem_gpu_state_info {
    pub allocated: i32,
    pub node_count: u64,
    pub dof_len: u64,
    pub stage_count: u32,
    pub device_bytes: u64,
    pub reduction_workspace_bytes: u64,
    pub source_of_truth: fullmag_fem_data_residency,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_gpu_rk_plan_info {
    pub exchange_only_enabled: i32,
    pub stage_count: u32,
    pub uses_cuda_kernels: i32,
    pub allows_exchange_host_sync: i32,
    pub stage_exchange_device_resident: i32,
    pub uses_gpu_poisson: i32,
    pub exchange_operator_mode: [c_char; 64],
    pub demag_operator_mode: [c_char; 64],
    pub hypre_execution_policy: [c_char; 32],
    pub demag_residency: [c_char; 32],
    pub reason: [c_char; 256],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_gpu_execution_class_v1 {
    FULLMAG_FEM_GPU_EXECUTION_UNKNOWN = 0,
    FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT = 1,
    FULLMAG_FEM_GPU_EXECUTION_GPU_OPERATOR_HOST_SOLVER = 2,
    FULLMAG_FEM_GPU_EXECUTION_HYBRID_CPU_POISSON = 3,
    FULLMAG_FEM_GPU_EXECUTION_CPU = 4,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_gpu_execution_receipt_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub execution_class: u32,
    pub precision: u32,
    pub integrator: u32,
    pub device_ordinal: i32,
    pub required_operator_mask: u64,
    pub resolved_device_operator_mask: u64,
    pub resolved_host_operator_mask: u64,
    pub resolved_unknown_operator_mask: u64,
    pub executed_device_operator_mask: u64,
    pub executed_host_operator_mask: u64,
    pub executed_unknown_operator_mask: u64,
    pub fallback_count: u64,
    pub accepted_step_count: u64,
    pub rejected_attempt_count: u64,
    pub failed_attempt_count: u64,
    pub hot_loop_compute_h2d_bytes: u64,
    pub hot_loop_compute_d2h_bytes: u64,
    pub hot_loop_compute_host_sync_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_demag_fem_bem_provenance_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub available: u32,
    pub reserved: u32,
    pub operator_mode: [c_char; 64],
    pub operator_fingerprint: [c_char; 256],
    pub boundary_node_count: u64,
    pub boundary_triangle_count: u64,
    pub near_block_count: u64,
    pub far_block_count: u64,
    pub near_entry_count: u64,
    pub far_row_count: u64,
    pub max_rank: u32,
    pub reserved2: u32,
    pub relative_error_estimate: f64,
    pub resident_bytes: u64,
    pub device_bytes: u64,
    pub operator_build_count: u64,
    pub operator_upload_count: u64,
    pub apply_count: u64,
}

impl Default for fullmag_fem_demag_fem_bem_provenance_v1 {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_gpu_performance_snapshot_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub available: u32,
    pub execution_class: u32,
    pub precision: u32,
    pub integrator: u32,
    pub device_ordinal: i32,
    pub completed_step: u64,
    pub completed_execution_id: u64,
    pub completed_operator_id: u64,
    pub completed_attempt_count: u64,
    pub rejected_attempt_count: u64,
    pub failed_attempt_count: u64,
    pub physical_rhs_evaluations: u64,
    pub physical_exchange_applies: u64,
    pub physical_exchange_launches: u64,
    pub physical_exchange_nnz_visited: u64,
    pub physical_demag_solves: u64,
    pub physical_demag_iterations: u64,
    pub physical_demag_rhs_norm_evaluations: u64,
    pub physical_demag_stage_energy_evaluations: u64,
    pub physical_normalization_launches: u64,
    pub physical_normalization_readbacks: u64,
    pub physical_adaptive_readbacks: u64,
    pub physical_control_fences: u64,
    pub physical_endpoint_cache_hits: u64,
    pub physical_endpoint_cache_misses: u64,
    pub physical_endpoint_cache_invalidations: u64,
    pub physical_device_to_device_bytes: u64,
    pub physical_control_d2h_bytes: u64,
    pub physical_bulk_d2h_bytes: u64,
    pub physical_demag_rhs_norm_sum: f64,
    pub physical_demag_stage_energy_sum_joules: f64,
    pub accepted_rhs_evaluations: u64,
    pub accepted_exchange_applies: u64,
    pub accepted_exchange_launches: u64,
    pub accepted_exchange_nnz_visited: u64,
    pub accepted_demag_solves: u64,
    pub accepted_demag_iterations: u64,
    pub accepted_demag_rhs_norm_evaluations: u64,
    pub accepted_demag_stage_energy_evaluations: u64,
    pub accepted_normalization_launches: u64,
    pub accepted_normalization_readbacks: u64,
    pub accepted_adaptive_readbacks: u64,
    pub accepted_control_fences: u64,
    pub accepted_endpoint_cache_hits: u64,
    pub accepted_endpoint_cache_misses: u64,
    pub accepted_endpoint_cache_invalidations: u64,
    pub accepted_device_to_device_bytes: u64,
    pub accepted_control_d2h_bytes: u64,
    pub accepted_bulk_d2h_bytes: u64,
    pub accepted_demag_rhs_norm_sum: f64,
    pub accepted_demag_stage_energy_sum_joules: f64,
    pub physical_exchange_elapsed_ns: u64,
    pub physical_demag_assemble_elapsed_ns: u64,
    pub physical_demag_recover_elapsed_ns: u64,
    pub physical_demag_energy_elapsed_ns: u64,
    pub physical_rhs_elapsed_ns: u64,
    pub accepted_exchange_elapsed_ns: u64,
    pub accepted_demag_assemble_elapsed_ns: u64,
    pub accepted_demag_recover_elapsed_ns: u64,
    pub accepted_demag_energy_elapsed_ns: u64,
    pub accepted_rhs_elapsed_ns: u64,
}

include!(concat!(
    env!("OUT_DIR"),
    "/gpu_execution_receipt_abi_assertions.rs"
));

#[repr(C)]
pub struct fullmag_fem_backend {
    _private: [u8; 0],
}

#[repr(C)]
pub struct fullmag_fem_field_snapshot {
    _private: [u8; 0],
}

#[repr(C)]
pub struct fullmag_fem_preview_snapshot {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fem_snapshot_scalar_type {
    FULLMAG_FEM_SNAPSHOT_SCALAR_F64 = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_snapshot_desc {
    pub node_count: u64,
    pub component_count: u32,
    pub scalar_bytes: u32,
    pub scalar_type: fullmag_fem_snapshot_scalar_type,
}

extern "C" {
    pub static fullmag_fem_mesh_abi_record_v1: fullmag_fem_mesh_abi_record;
    pub fn fullmag_fem_is_available() -> i32;
    pub fn fullmag_fem_get_regional_field_drive_abi_layout(
        out_layout: *mut fullmag_fem_regional_field_drive_abi_layout,
    ) -> i32;
    /// Value of a `fullmag_time_expr.v1` program at `t_s`, by the interpreter
    /// the library uses for HOST_EXPRESSION drives.
    pub fn fullmag_fem_time_expression_eval_v1(code: *const f64, len: u64, t_s: f64) -> f64;
    /// Initialize abi_version and struct_size before calling.
    pub fn fullmag_fem_get_mesh_abi_layout(out_layout: *mut fullmag_fem_mesh_abi_layout) -> i32;
    pub fn fullmag_fem_prepare_mesh_space_v1(
        request: *const fullmag_fem_mesh_space_preparation_request_v1,
        out_evidence: *mut fullmag_fem_mesh_space_preparation_evidence_v1,
        error_message: *mut c_char,
        error_message_capacity: u64,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_v1(
        request: *const fullmag_fem_steady_transport_request_v1,
        result: *mut fullmag_fem_steady_transport_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_charge_transport_v1(
        request: *const fullmag_fem_charge_transport_request_v1,
        result: *mut fullmag_fem_charge_transport_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_charge_transport_v2(
        request: *const fullmag_fem_charge_transport_request_v1,
        result: *mut fullmag_fem_charge_transport_result_v2,
    ) -> i32;
    pub fn fullmag_fem_solve_charge_transport_v3(
        request: *const fullmag_fem_charge_transport_request_v3,
        result: *mut fullmag_fem_charge_transport_result_v3,
    ) -> i32;
    pub fn fullmag_fem_solve_accepted_external_lead_field_v1(
        request: *const fullmag_fem_accepted_external_lead_request_v1,
        result: *mut fullmag_fem_accepted_external_lead_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_accepted_external_lead_field_v2(
        request: *const fullmag_fem_accepted_external_lead_request_v1,
        result: *mut fullmag_fem_accepted_external_lead_result_v2,
    ) -> i32;
    pub fn fullmag_fem_solve_accepted_terminal_charge_v1(
        request: *const fullmag_fem_accepted_terminal_charge_request_v1,
        result: *mut fullmag_fem_accepted_terminal_charge_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_m2_v1(
        request: *const fullmag_fem_steady_transport_m2_request_v1,
        result: *mut fullmag_fem_steady_transport_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_rt0_v1(
        request: *const fullmag_fem_steady_transport_rt0_request_v1,
        result: *mut fullmag_fem_steady_transport_rt0_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_rt0_oersted_v1(
        request: *const fullmag_fem_steady_transport_rt0_oersted_request_v1,
        result: *mut fullmag_fem_steady_transport_rt0_oersted_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_rt0_oersted_vector_potential_v1(
        request: *const fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1,
        result: *mut fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_rt0_with_charge_snapshot_v1(
        request: *const fullmag_fem_steady_transport_rt0_request_v1,
        result: *mut fullmag_fem_steady_transport_rt0_result_v1,
        charge_snapshot: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_rt0_oersted_with_charge_snapshot_v1(
        request: *const fullmag_fem_steady_transport_rt0_oersted_request_v1,
        result: *mut fullmag_fem_steady_transport_rt0_oersted_result_v1,
        charge_snapshot: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_rt0_oersted_with_snapshots_v1(
        request: *const fullmag_fem_steady_transport_rt0_oersted_request_v1,
        result: *mut fullmag_fem_steady_transport_rt0_oersted_result_v1,
        charge_snapshot: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
        quadrature_snapshot: *mut fullmag_fem_direct_oersted_snapshot_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_rt0_with_source_snapshot_v2(
        request: *const fullmag_fem_steady_transport_rt0_request_v1,
        result: *mut fullmag_fem_steady_transport_rt0_result_v1,
        charge_snapshot: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
        source_snapshot: *mut fullmag_fem_closed_loop_source_snapshot_result_v2,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_rt0_oersted_with_source_snapshot_v2(
        request: *const fullmag_fem_steady_transport_rt0_oersted_request_v1,
        result: *mut fullmag_fem_steady_transport_rt0_oersted_result_v1,
        charge_snapshot: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
        quadrature_snapshot: *mut fullmag_fem_direct_oersted_snapshot_result_v1,
        source_snapshot: *mut fullmag_fem_closed_loop_source_snapshot_result_v2,
    ) -> i32;
    pub fn fullmag_fem_solve_steady_transport_rt0_oersted_vector_potential_with_charge_snapshot_v1(
        request: *const fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1,
        result: *mut fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
        charge_snapshot: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
    ) -> i32;
    pub fn fullmag_fem_get_availability_info(out_info: *mut fullmag_fem_availability_info) -> i32;
    pub fn fullmag_fem_get_frequency_domain_availability_info(
        request: *const fullmag_fem_frequency_domain_availability_request,
        out_info: *mut fullmag_fem_frequency_domain_availability_info,
    ) -> i32;
    pub fn fullmag_fem_get_frequency_domain_dependency_info(
        out_info: *mut fullmag_fem_frequency_domain_dependency_info,
    ) -> i32;
    pub fn fullmag_fem_get_frequency_domain_abi_layout(
        out_layout: *mut fullmag_fem_frequency_domain_abi_layout,
    ) -> i32;
    pub fn fullmag_fem_get_frequency_domain_modal_abi_layout_v2(
        out_layout: *mut fullmag_fem_frequency_domain_modal_abi_layout_v2,
    ) -> i32;
    pub fn fullmag_fem_get_frequency_domain_modal_abi_layout_v3(
        out_layout: *mut fullmag_fem_frequency_domain_modal_abi_layout_v3,
    ) -> i32;
    pub fn fullmag_fem_get_frequency_domain_modal_abi_layout_v4(
        out_layout: *mut fullmag_fem_frequency_domain_modal_abi_layout_v4,
    ) -> i32;
    pub fn fullmag_fem_get_frequency_domain_modal_abi_layout_v5(
        out_layout: *mut fullmag_fem_frequency_domain_modal_abi_layout_v5,
    ) -> i32;
    pub fn fullmag_fem_get_frequency_domain_modal_abi_layout_v6(
        out_layout: *mut fullmag_fem_frequency_domain_modal_abi_layout_v6,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_initial_sweep_progress(
        total_frequency_points: u64,
        out_progress: *mut fullmag_fem_frequency_domain_sweep_progress,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_interrupted_sweep_progress(
        total_frequency_points: u64,
        completed_frequency_points: u64,
        written_frequency_point_artifacts: u64,
        current_frequency_hz: f64,
        latest_artifact_manifest_path: *const c_char,
        out_progress: *mut fullmag_fem_frequency_domain_sweep_progress,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_cancelling_sweep_progress(
        total_frequency_points: u64,
        completed_frequency_points: u64,
        written_frequency_point_artifacts: u64,
        current_frequency_hz: f64,
        latest_artifact_manifest_path: *const c_char,
        out_progress: *mut fullmag_fem_frequency_domain_sweep_progress,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_completed_sweep_progress(
        total_frequency_points: u64,
        completed_frequency_points: u64,
        written_frequency_point_artifacts: u64,
        current_frequency_hz: f64,
        latest_artifact_manifest_path: *const c_char,
        out_progress: *mut fullmag_fem_frequency_domain_sweep_progress,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_solve_driven_response(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_solve_driven_response_v9(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        mfem_apply_demag_tangent_with_potential:
            fullmag_fem_frequency_domain_apply_with_potential_callback,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_solve_driven_response_with_identity_v1(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
        mfem_apply_demag_tangent_with_potential: fullmag_fem_frequency_domain_apply_with_potential_callback,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_solve_driven_response_v14(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
        mfem_apply_demag_tangent_with_potential: fullmag_fem_frequency_domain_apply_with_potential_callback,
        direct_options: *const fullmag_fem_frequency_domain_gpu_direct_options,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_solve_driven_response_v15(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
        mfem_apply_demag_tangent_with_potential: fullmag_fem_frequency_domain_apply_with_potential_callback,
        direct_options: *const fullmag_fem_frequency_domain_gpu_direct_options,
        linearization_physics: *const fullmag_fem_frequency_domain_linearization_physics_v1,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_solve_driven_response_v16(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
        mfem_apply_demag_tangent_with_potential: fullmag_fem_frequency_domain_apply_with_potential_callback,
        direct_options: *const fullmag_fem_frequency_domain_gpu_direct_options,
        linearization_physics: *const fullmag_fem_frequency_domain_linearization_physics_v1,
        applied_field_norm_sq_a2_m: f64,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_solve_driven_response_p1_cpu_v1(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
        mfem_apply_demag_tangent_with_potential: fullmag_fem_frequency_domain_apply_with_potential_callback,
        direct_options: *const fullmag_fem_frequency_domain_gpu_direct_options,
        exchange_row_scale: *const f64,
        internal_longitudinal_a_per_m: *const f64,
        row_count: u64,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;

    pub fn fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v2(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
        mfem_apply_demag_tangent_with_potential: fullmag_fem_frequency_domain_apply_with_potential_callback,
        direct_options: *const fullmag_fem_frequency_domain_gpu_direct_options,
        exchange_row_scale: *const f64,
        internal_longitudinal_a_per_m: *const f64,
        row_count: u64,
        field_norm_sq_a2_m: f64,
        excitation_phase_rad: f64,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v3(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
        mfem_apply_demag_tangent_with_potential: fullmag_fem_frequency_domain_apply_with_potential_callback,
        direct_options: *const fullmag_fem_frequency_domain_gpu_direct_options,
        exchange_row_scale: *const f64,
        internal_longitudinal_a_per_m: *const f64,
        node_volumes_m3: *const f64,
        node_moments_am2: *const f64,
        row_count: u64,
        field_norm_sq_a2_m: f64,
        excitation_phase_rad: f64,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;

    pub fn fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v4(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
        mfem_apply_demag_tangent_with_potential: fullmag_fem_frequency_domain_apply_with_potential_callback,
        direct_options: *const fullmag_fem_frequency_domain_gpu_direct_options,
        exchange_row_scale: *const f64,
        internal_longitudinal_a_per_m: *const f64,
        node_volumes_m3: *const f64,
        node_moments_am2: *const f64,
        row_count: u64,
        magnetic_order: u32,
        geometry_order: u32,
        active_vertex_count: u64,
        edge_vertices: *const u32,
        edge_vertices_len: u64,
        field_norm_sq_a2_m: f64,
        excitation_phase_rad: f64,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;

    pub fn fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v5(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
        mfem_apply_demag_tangent_with_potential: fullmag_fem_frequency_domain_apply_with_potential_callback,
        direct_options: *const fullmag_fem_frequency_domain_gpu_direct_options,
        exchange_row_scale: *const f64,
        internal_longitudinal_a_per_m: *const f64,
        node_volumes_m3: *const f64,
        node_moments_am2: *const f64,
        row_count: u64,
        magnetic_order: u32,
        geometry_order: u32,
        active_vertex_count: u64,
        edge_vertices: *const u32,
        edge_vertices_len: u64,
        poisson_backend: *mut fullmag_fem_backend,
        compact_to_full: *const u64,
        compact_to_full_len: u64,
        field_norm_sq_a2_m: f64,
        excitation_phase_rad: f64,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;

    pub fn fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v6(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
        mfem_apply_demag_tangent_with_potential: fullmag_fem_frequency_domain_apply_with_potential_callback,
        direct_options: *const fullmag_fem_frequency_domain_gpu_direct_options,
        exchange_row_scale: *const f64,
        internal_longitudinal_a_per_m: *const f64,
        node_volumes_m3: *const f64,
        node_moments_am2: *const f64,
        row_count: u64,
        magnetic_order: u32,
        geometry_order: u32,
        active_vertex_count: u64,
        edge_vertices: *const u32,
        edge_vertices_len: u64,
        poisson_backend: *mut fullmag_fem_backend,
        compact_to_full: *const u64,
        compact_to_full_len: u64,
        field_norm_sq_a2_m: f64,
        excitation_phase_rad: f64,
        preconditioner_workspace_bytes: u64,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;

    pub fn fullmag_fem_frequency_domain_validate_artifact_identity_v1(
        identity: *const FullmagFemFrequencyDomainArtifactIdentityV1,
    ) -> i32;

    pub fn fullmag_fem_frequency_domain_solve_driven_response_v10(
        request: *const fullmag_fem_frequency_domain_driven_response_request,
        mfem_apply_demag_tangent_with_potential:
            fullmag_fem_frequency_domain_apply_with_potential_callback,
        out_result: *mut fullmag_fem_frequency_domain_solve_result,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_solve_result_release(
        result: *mut fullmag_fem_frequency_domain_solve_result,
    );
    pub fn fullmag_fem_modal_eigen_solve(
        request: *const FullmagFemModalEigenRequest,
    ) -> FullmagFemFrequencyDomainResult;
    pub fn fullmag_fem_modal_eigen_solve_with_mtj_extension(
        request: *const FullmagFemModalEigenRequest,
        mtj_extension: *const crate::mtj_eigen::FullmagFemModalMtjExtensionV1,
    ) -> FullmagFemFrequencyDomainResult;
    pub fn fullmag_fem_modal_eigen_solve_v20(
        request: *const FullmagFemModalEigenRequest,
        out_result: *mut FullmagFemFrequencyDomainResultV20,
    ) -> i32;
    #[cfg(target_os = "linux")]
    pub fn fullmag_fem_modal_eigen_solve_v20_with_runtime_identity(
        request: *const FullmagFemModalEigenRequest,
        out_result: *mut FullmagFemFrequencyDomainResultV20,
        runtime_manifest_sha256: *const u8,
    ) -> i32;
    #[cfg(target_os = "linux")]
    pub fn fullmag_fem_modal_eigen_solve_v20_with_runtime_scope(
        request: *const FullmagFemModalEigenRequest,
        out_result: *mut FullmagFemFrequencyDomainResultV20,
        runtime_manifest_sha256: *const u8,
        stage_session_sha256: *const u8,
    ) -> i32;
    pub fn fullmag_fem_modal_eigen_solve_v20_with_mtj_extension_and_scope(
        request: *const FullmagFemModalEigenRequest,
        mtj_extension: *const crate::mtj_eigen::FullmagFemModalMtjExtensionV1,
        out_result: *mut FullmagFemFrequencyDomainResultV20,
        runtime_manifest_sha256: *const u8,
        stage_session_sha256: *const u8,
    ) -> i32;
    pub fn fullmag_fem_frequency_domain_result_v20_destroy(
        result: *mut FullmagFemFrequencyDomainResultV20,
    );
    pub fn fullmag_fem_bdmm_path_begin_v1() -> i32;
    pub fn fullmag_fem_bdmm_path_end_v1();
    pub fn fullmag_fem_modal_gpu_path_cache_begin_v1() -> i32;
    pub fn fullmag_fem_modal_gpu_path_cache_end_v1();
    pub fn fullmag_fem_modal_eigen_gpu_runtime_finalize() -> i32;
    pub fn fullmag_fem_process_runtime_finalize_v1() -> i32;
    pub fn fullmag_fem_curved_p1_cell_weights_v1(
        mesh: *const fullmag_fem_mesh_desc,
        entries_per_cell: u32,
        weights_m3: *mut f64,
        weights_len: u64,
        error_buffer: *mut std::ffi::c_char,
        error_buffer_len: usize,
    ) -> i32;
    pub fn fullmag_fem_bernstein_rf_rows_v1(
        mesh: *const fullmag_fem_mesh_desc,
        exchange_j_per_m: f64,
        compact_to_full: *const u64,
        compact_count: u64,
        full_count: u64,
        sink: unsafe extern "C" fn(
            *mut std::ffi::c_void, u64, *const f64, *const i32, *const i32, *const f64, u64,
        ) -> i32,
        user_data: *mut std::ffi::c_void,
        error_buffer: *mut std::ffi::c_char,
        error_buffer_len: usize,
    ) -> i32;
    pub fn fullmag_fem_bernstein_rf_rows_v2(
        mesh: *const fullmag_fem_mesh_desc,
        fe_order: u32,
        exchange_j_per_m: f64,
        compact_to_full: *const u64,
        compact_count: u64,
        full_count: u64,
        sink: unsafe extern "C" fn(
            *mut std::ffi::c_void, u64, *const f64, *const i32, *const i32, *const f64, u64,
        ) -> i32,
        user_data: *mut std::ffi::c_void,
        error_buffer: *mut std::ffi::c_char,
        error_buffer_len: usize,
    ) -> i32;
    pub fn fullmag_fem_bernstein_rf_rows_v3(
        mesh: *const fullmag_fem_mesh_desc,
        fe_order: u32,
        exchange_j_per_m: *const f64,
        exchange_count: u64,
        ms_a_per_m: *const f64,
        ms_count: u64,
        compact_to_full: *const u64,
        compact_count: u64,
        full_count: u64,
        sink: unsafe extern "C" fn(
            *mut std::ffi::c_void,
            u64,
            *const f64,
            *const f64,
            *const i32,
            *const i32,
            *const f64,
            u64,
        ) -> i32,
        user_data: *mut std::ffi::c_void,
        error_buffer: *mut std::ffi::c_char,
        error_buffer_len: usize,
    ) -> i32;
    pub fn fullmag_fem_compute_p2_tet4_edge_dofs(
        mesh: *const fullmag_fem_mesh_desc,
        out_edge_dofs: *mut u32,
        out_edge_dof_count: u64,
        out_phi_dof_count: *mut u64,
        error_buffer: *mut std::ffi::c_char,
        error_buffer_len: usize,
    ) -> i32;
    pub fn fullmag_fem_p2_volume_average_gradient_workspace_create_v1(
        mesh: *const fullmag_fem_mesh_desc,
        out_workspace: *mut *mut std::ffi::c_void,
        out_phi_dof_count: *mut u64,
        out_element_count: *mut u64,
        error_buffer: *mut std::ffi::c_char,
        error_buffer_len: usize,
    ) -> i32;
    pub fn fullmag_fem_p2_volume_average_gradient_workspace_evaluate_v1(
        workspace: *mut std::ffi::c_void,
        phi_re: *const f64,
        phi_im: *const f64,
        phi_dof_count: u64,
        out_element_field_re_im: *mut f64,
        out_element_field_re_im_count: u64,
        error_buffer: *mut std::ffi::c_char,
        error_buffer_len: usize,
    ) -> i32;
    pub fn fullmag_fem_p2_volume_average_gradient_workspace_periodic_dof_map_v1(
        workspace: *mut std::ffi::c_void,
        vertex_reduced_class: *const u32,
        vertex_class_count: u64,
        periodic_node_pairs: *const u32,
        periodic_node_pairs_len: u64,
        out_dof_reduced_class: *mut u32,
        out_dof_phase_vertex_pair: *mut u32,
        out_dof_count: u64,
        out_reduced_phi_dof_count: *mut u64,
        error_buffer: *mut std::ffi::c_char,
        error_buffer_len: usize,
    ) -> i32;
    pub fn fullmag_fem_p2_volume_average_gradient_workspace_destroy_v1(
        workspace: *mut std::ffi::c_void,
    );
    pub fn fullmag_fem_driven_response_solve(
        request: *const FullmagFemDrivenResponseRequest,
    ) -> FullmagFemFrequencyDomainResult;
    pub fn fullmag_fem_frequency_domain_result_destroy(
        result: *mut FullmagFemFrequencyDomainResult,
    );

    pub fn fullmag_fem_backend_create(
        plan: *const fullmag_fem_plan_desc,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_create_v2(
        plan: *const fullmag_fem_plan_desc,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_create_v3(
        plan: *const fullmag_fem_plan_desc_v2,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_create_v4(
        plan: *const fullmag_fem_plan_desc_v3,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_create_v5(
        plan: *const fullmag_fem_plan_desc_v4,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_create_v6(
        plan: *const fullmag_fem_plan_desc_v5,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_create_v7(
        plan: *const fullmag_fem_plan_desc_v6,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_begin_stage(
        handle: *mut fullmag_fem_backend,
        stage_start_time_s: f64,
    ) -> i32;
    pub fn fullmag_fem_backend_begin_stage_v2(
        handle: *mut fullmag_fem_backend,
        segment_start_time_s: f64,
        waveform_origin_time_s: f64,
    ) -> i32;
    pub fn fullmag_fem_backend_reconfigure_hysteresis_stage_v1(
        handle: *mut fullmag_fem_backend,
        config: *const fullmag_fem_hysteresis_stage_config_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_set_uniform_damping_v1(
        handle: *mut fullmag_fem_backend,
        alpha: f64,
    ) -> i32;
    pub fn fullmag_fem_backend_supervisor_alloc_ring_v1(
        handle: *mut fullmag_fem_backend,
        slot_count: u32,
    ) -> i32;
    pub fn fullmag_fem_backend_supervisor_save_slot_v1(
        handle: *mut fullmag_fem_backend,
        slot: u32,
    ) -> i32;
    pub fn fullmag_fem_backend_supervisor_restore_slot_v1(
        handle: *mut fullmag_fem_backend,
        slot: u32,
    ) -> i32;
    pub fn fullmag_fem_backend_supervisor_perturb_v1(
        handle: *mut fullmag_fem_backend,
        angle_rad: f64,
        mode_flags: u32,
        seed: u64,
    ) -> i32;
    pub fn fullmag_fem_backend_supervisor_prepare_thermal_v1(
        handle: *mut fullmag_fem_backend,
    ) -> i32;
    pub fn fullmag_fem_backend_set_thermal_interval_offset_v1(
        handle: *mut fullmag_fem_backend, interval_offset: u64,
    ) -> i32;
    pub fn fullmag_fem_backend_set_thermal_v1(
        handle: *mut fullmag_fem_backend,
        temperature_k: f64,
        thermal_seed: u64,
    ) -> i32;
    pub fn fullmag_fem_backend_set_integrator_v1(
        handle: *mut fullmag_fem_backend,
        integrator: fullmag_fem_integrator,
    ) -> i32;
    pub fn fullmag_fem_backend_set_gpu_bb_preconditioner(
        handle: *mut fullmag_fem_backend,
        policy: u32,
    ) -> i32;
    pub fn fullmag_fem_backend_get_gpu_bb_preconditioner_status(
        handle: *const fullmag_fem_backend,
        out_status: *mut fullmag_fem_gpu_bb_preconditioner_status,
    ) -> i32;
    pub fn fullmag_fem_backend_export_demag_poisson_sparse_blocks(
        handle: *mut fullmag_fem_backend,
        out_blocks: *mut fullmag_fem_demag_poisson_sparse_blocks,
    ) -> i32;
    pub fn fullmag_fem_demag_poisson_sparse_blocks_destroy(
        blocks: *mut fullmag_fem_demag_poisson_sparse_blocks,
    );
    pub fn fullmag_fem_backend_set_gpu_execution_request_v1(
        handle: *mut fullmag_fem_backend,
        request: fullmag_fem_gpu_execution_request_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_reconfigure_regional_field_drives(
        handle: *mut fullmag_fem_backend,
        drives: *const fullmag_fem_regional_field_drive_desc,
        drive_count: u64,
        stage_start_time_s: f64,
    ) -> i32;
    pub fn fullmag_fem_backend_invalidate_fsal(handle: *mut fullmag_fem_backend) -> i32;
    pub fn fullmag_fem_backend_set_dmi_normal_field_v1(
        handle: *mut fullmag_fem_backend,
        nx: *const f64,
        ny: *const f64,
        nz: *const f64,
        len: u64,
    ) -> i32;
    pub fn fullmag_fem_backend_set_stage_oersted_callback_v1(
        handle: *mut fullmag_fem_backend,
        callback: *const fullmag_fem_stage_oersted_callback_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_set_oersted_scaled_field_v1(
        handle: *mut fullmag_fem_backend,
        basis_h_xyz: *const f64,
        basis_h_len: u64,
        envelope: *const fullmag_fem_sot_envelope_desc,
    ) -> i32;
    pub fn fullmag_fem_backend_set_stage_transport_callback_v1(
        handle: *mut fullmag_fem_backend,
        callback: *const fullmag_fem_stage_transport_callback_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_step(
        handle: *mut fullmag_fem_backend,
        dt_seconds: f64,
        out_stats: *mut fullmag_fem_step_stats,
    ) -> i32;

    pub fn fullmag_fem_backend_step_bounded_rk45_stage_end(
        handle: *mut fullmag_fem_backend,
        dt_seconds: f64,
        out_stats: *mut fullmag_fem_step_stats,
    ) -> i32;

    pub fn fullmag_fem_backend_relax_step(
        handle: *mut fullmag_fem_backend,
        algorithm: fullmag_fem_relax_algorithm,
        out_stats: *mut fullmag_fem_step_stats,
    ) -> i32;

    pub fn fullmag_fem_backend_copy_mapped_dg0_measures_v1(
        handle: *mut fullmag_fem_backend,
        out_volumes_m3: *mut f64,
        out_moments_am2: *mut f64,
        count: u64,
    ) -> i32;

    pub fn fullmag_fem_backend_mapped_dg0_stationarity_v1(
        handle: *mut fullmag_fem_backend,
        out_max_torque_apm: *mut f64,
        out_upper_apm: *mut f64,
    ) -> i32;

    pub fn fullmag_fem_backend_set_interrupt_poll(
        handle: *mut fullmag_fem_backend,
        poll_fn: fullmag_fem_interrupt_poll_fn,
        user_data: *mut c_void,
    ) -> i32;

    pub fn fullmag_fem_backend_set_step_profile(
        handle: *mut fullmag_fem_backend,
        enabled: i32,
    ) -> i32;

    pub fn fullmag_fem_backend_copy_field_f64(
        handle: *mut fullmag_fem_backend,
        observable: fullmag_fem_observable,
        out_xyz: *mut f64,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fem_backend_copy_linearization_field_f64(
        handle: *mut fullmag_fem_backend,
        observable: fullmag_fem_observable,
        out_xyz: *mut f64,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fem_backend_average_m_for_nodes_f64(
        handle: *mut fullmag_fem_backend,
        node_indices: *const u32,
        node_count: u64,
        out_xyz: *mut f64,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fem_backend_average_m_for_elements_f64(
        handle: *mut fullmag_fem_backend,
        element_indices: *const u32,
        element_count: u64,
        out_xyz: *mut f64,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fem_backend_begin_field_snapshot(
        handle: *mut fullmag_fem_backend,
        observable: fullmag_fem_observable,
    ) -> *mut fullmag_fem_field_snapshot;

    pub fn fullmag_fem_backend_begin_preview_snapshot(
        handle: *mut fullmag_fem_backend,
        observable: fullmag_fem_observable,
    ) -> *mut fullmag_fem_preview_snapshot;

    pub fn fullmag_fem_field_snapshot_wait(
        snapshot: *mut fullmag_fem_field_snapshot,
        out_data: *mut *const c_void,
        out_len_bytes: *mut u64,
        out_desc: *mut fullmag_fem_snapshot_desc,
    ) -> i32;

    pub fn fullmag_fem_preview_snapshot_wait(
        snapshot: *mut fullmag_fem_preview_snapshot,
        out_data: *mut *const c_void,
        out_len_bytes: *mut u64,
        out_desc: *mut fullmag_fem_snapshot_desc,
    ) -> i32;

    pub fn fullmag_fem_preview_snapshot_ready(snapshot: *mut fullmag_fem_preview_snapshot) -> i32;

    pub fn fullmag_fem_field_snapshot_ready(snapshot: *mut fullmag_fem_field_snapshot) -> i32;

    pub fn fullmag_fem_field_snapshot_destroy(snapshot: *mut fullmag_fem_field_snapshot);

    pub fn fullmag_fem_preview_snapshot_destroy(snapshot: *mut fullmag_fem_preview_snapshot);

    pub fn fullmag_fem_solve_waveguide_orbit_v1(
        request: *const fullmag_fem_waveguide_orbit_request_v1,
        out_m_xyz: *mut f64,
        out_m_len: u64,
        certificate: *mut fullmag_fem_waveguide_orbit_certificate_v1,
        error_message: *mut std::ffi::c_char,
        error_capacity: u64,
    ) -> i32;

    pub fn fullmag_fem_backend_solve_conservative_orbit_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_conservative_orbit_request_v1,
        out_m_xyz: *mut f64,
        out_m_len: u64,
        certificate: *mut fullmag_fem_conservative_orbit_certificate_v1,
    ) -> i32;

    /// Strict FP64 CUDA path for a finite conservative periodic orbit. This
    /// separate symbol prevents callers from accidentally treating the CPU
    /// implementation behind the legacy v1 entry point as GPU execution.
    pub fn fullmag_fem_backend_solve_conservative_orbit_gpu_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_conservative_orbit_request_v1,
        out_m_xyz: *mut f64,
        out_m_len: u64,
        certificate: *mut fullmag_fem_conservative_orbit_certificate_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_trace_autonomous_orbit_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_autonomous_orbit_request_v1,
        on_accepted_point: fullmag_fem_autonomous_orbit_accepted_point_fn_v1,
        callback_user_data: *mut c_void,
        summary: *mut fullmag_fem_autonomous_orbit_summary_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_trace_autonomous_orbit_gpu_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_autonomous_orbit_request_v1,
        on_accepted_point: fullmag_fem_autonomous_orbit_accepted_point_fn_v1,
        callback_user_data: *mut c_void,
        summary: *mut fullmag_fem_autonomous_orbit_summary_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_trace_autonomous_orbit_gpu_v2(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_autonomous_orbit_request_v1,
        on_accepted_point: fullmag_fem_autonomous_orbit_accepted_point_fn_v1,
        callback_user_data: *mut c_void,
        summary: *mut fullmag_fem_autonomous_orbit_summary_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
        poisson: *mut fullmag_fem_nonlinear_gpu_poisson_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_trace_driven_orbit_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_driven_orbit_request_v1,
        on_accepted_point: fullmag_fem_driven_orbit_accepted_point_fn_v1,
        callback_user_data: *mut c_void,
        summary: *mut fullmag_fem_driven_orbit_summary_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_trace_driven_orbit_gpu_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_driven_orbit_request_v1,
        on_accepted_point: fullmag_fem_driven_orbit_accepted_point_fn_v1,
        callback_user_data: *mut c_void,
        summary: *mut fullmag_fem_driven_orbit_summary_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_trace_driven_orbit_gpu_v2(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_driven_orbit_request_v1,
        on_accepted_point: fullmag_fem_driven_orbit_accepted_point_fn_v1,
        callback_user_data: *mut c_void,
        summary: *mut fullmag_fem_driven_orbit_summary_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
        poisson: *mut fullmag_fem_nonlinear_gpu_poisson_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_upload_magnetization_f64(
        handle: *mut fullmag_fem_backend,
        m_xyz: *const f64,
        len: u64,
    ) -> i32;
    pub fn fullmag_fem_backend_restore_accepted_state_v1(
        handle: *mut fullmag_fem_backend,
        m_xyz: *const f64,
        len: u64,
        accepted_step: u64,
        accepted_time_s: f64,
        waveform_origin_time_s: f64,
    ) -> i32;

    pub fn fullmag_fem_backend_export_accepted_control_v1(
        handle: *mut fullmag_fem_backend,
        accepted_step: u64,
        accepted_time_s: f64,
        out: *mut u8,
        capacity: u64,
        written: *mut u64,
    ) -> i32;

    pub fn fullmag_fem_backend_restore_accepted_state_v2(
        handle: *mut fullmag_fem_backend,
        m_xyz: *const f64,
        len: u64,
        accepted_step: u64,
        accepted_time_s: f64,
        waveform_origin_time_s: f64,
        control: *const u8,
        control_len: u64,
    ) -> i32;

    pub fn fullmag_fem_backend_export_cpu_poisson_v1(
        handle: *mut fullmag_fem_backend,
        out: *mut u8,
        capacity: u64,
        written: *mut u64,
    ) -> i32;

    pub fn fullmag_fem_backend_restore_cpu_poisson_v1(
        handle: *mut fullmag_fem_backend,
        data: *const u8,
        len: u64,
    ) -> i32;

    pub fn fullmag_fem_backend_apply_demag_tangent_f64(
        handle: *mut fullmag_fem_backend,
        delta_m_xyz: *const f64,
        delta_m_len: u64,
        out_delta_h_demag_xyz: *mut f64,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fem_backend_apply_demag_tangent_with_potential_f64(
        handle: *mut fullmag_fem_backend,
        delta_m_xyz: *const f64,
        delta_m_len: u64,
        out_delta_h_demag_xyz: *mut f64,
        out_len: u64,
        out_delta_phi: *mut f64,
        out_phi_len: u64,
    ) -> i32;

    pub fn fullmag_fem_backend_current_time(
        handle: *const fullmag_fem_backend,
        out_time_seconds: *mut f64,
    ) -> i32;

    pub fn fullmag_fem_backend_snapshot_stats(
        handle: *mut fullmag_fem_backend,
        out_stats: *mut fullmag_fem_step_stats,
    ) -> i32;

    pub fn fullmag_fem_backend_snapshot_stats_with_sources_v1(
        handle: *mut fullmag_fem_backend,
        out_stats: *mut fullmag_fem_step_stats,
        transport: *const fullmag_fem_stage_transport_callback_v1,
        oersted: *const fullmag_fem_stage_oersted_callback_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_static_field_probe_v1(
        handle: *mut fullmag_fem_backend,
        out_stats: *mut fullmag_fem_step_stats,
    ) -> i32;

    pub fn fullmag_fem_backend_snapshot_endpoint_cache_telemetry_v1(
        handle: *mut fullmag_fem_backend,
        out_telemetry: *mut fullmag_fem_endpoint_cache_telemetry_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_snapshot_cpu_fixed_coupling_v1(
        handle: *mut fullmag_fem_backend,
        out_telemetry: *mut fullmag_fem_cpu_fixed_coupling_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_snapshot_representation_receipt_v1(
        handle: *mut fullmag_fem_backend,
        out_receipt: *mut fullmag_fem_representation_receipt_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_solver_attempt_count_v1(
        handle: *mut fullmag_fem_backend,
        out_count: *mut u64,
    ) -> i32;

    pub fn fullmag_fem_backend_copy_solver_attempts_v1(
        handle: *mut fullmag_fem_backend,
        out_records: *mut fullmag_fem_solver_attempt_record_v1,
        capacity: u64,
        out_count: *mut u64,
    ) -> i32;

    pub fn fullmag_fem_backend_copy_solver_attempts_v2(
        handle: *mut fullmag_fem_backend,
        out_records: *mut fullmag_fem_solver_attempt_record_v2,
        capacity: u64,
        out_count: *mut u64,
    ) -> i32;

    pub fn fullmag_fem_backend_take_accepted_energy_proof_v1(
        handle: *mut fullmag_fem_backend,
        out_proof: *mut fullmag_fem_accepted_energy_proof_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_stage_completion(
        handle: *mut fullmag_fem_backend,
        out_completion: *mut fullmag_fem_stage_completion,
    ) -> i32;

    pub fn fullmag_fem_backend_get_device_info(
        handle: *mut fullmag_fem_backend,
        out_info: *mut fullmag_fem_device_info,
    ) -> i32;

    pub fn fullmag_fem_get_runtime_build_info(out_info: *mut fullmag_fem_runtime_build_info)
        -> i32;
    pub fn fullmag_fem_get_runtime_build_info_v2(
        out_info: *mut fullmag_fem_runtime_build_info_v2,
    ) -> i32;

    pub fn fullmag_fem_backend_get_transfer_audit(
        handle: *mut fullmag_fem_backend,
        out_audit: *mut fullmag_fem_transfer_audit,
    ) -> i32;

    pub fn fullmag_fem_backend_get_gpu_demag_amg_coarse_relax_type_v1(
        handle: *mut fullmag_fem_backend,
        out_relax_type: *mut i32,
    ) -> i32;

    pub fn fullmag_fem_backend_get_gpu_demag_linear_solver_v1(
        handle: *mut fullmag_fem_backend,
        out_linear_solver: *mut u32,
    ) -> i32;

    pub fn fullmag_fem_backend_get_gpu_demag_linear_solver_provenance_v1(
        handle: *const fullmag_fem_backend,
        out_provenance: *mut fullmag_fem_gpu_demag_linear_solver_provenance_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_get_gpu_state_info(
        handle: *mut fullmag_fem_backend,
        out_info: *mut fullmag_fem_gpu_state_info,
    ) -> i32;

    pub fn fullmag_fem_backend_get_gpu_rk_plan_info(
        handle: *mut fullmag_fem_backend,
        out_info: *mut fullmag_fem_gpu_rk_plan_info,
    ) -> i32;

    pub fn fullmag_fem_backend_validate_strict_gpu_rk_plan(handle: *mut fullmag_fem_backend)
        -> i32;

    pub fn fullmag_fem_backend_gpu_execution_receipt_v1(
        handle: *mut fullmag_fem_backend,
        out_receipt: *mut fullmag_fem_gpu_execution_receipt_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_get_cuda_wait_mode_provenance_v1(
        handle: *mut fullmag_fem_backend,
        out_provenance: *mut fullmag_cuda_wait_mode_provenance_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_demag_fem_bem_provenance_v1(
        handle: *mut fullmag_fem_backend,
        out_provenance: *mut fullmag_fem_demag_fem_bem_provenance_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_gpu_performance_snapshot_v1(
        handle: *mut fullmag_fem_backend,
        out_snapshot: *mut fullmag_fem_gpu_performance_snapshot_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_last_error(handle: *mut fullmag_fem_backend) -> *const c_char;

    pub fn fullmag_fem_backend_destroy(handle: *mut fullmag_fem_backend);

    pub fn fullmag_fem_backend_upload_strain(
        handle: *mut fullmag_fem_backend,
        strain_voigt: *const f64,
        len: u64,
        uniform: i32,
    ) -> i32;
}

// ── GPU Dense Generalized Eigenvalue Solver (Etap A4) ────────────────────
//
// Descriptor for `fullmag_fem_eigen_dense`.  Mirrors the C struct exactly.

#[repr(C)]
pub struct fullmag_fem_eigen_dense_desc {
    /// Stiffness matrix K — lower triangle, column-major, n*n f64.
    pub k_lower_col_major: *const f64,
    /// Mass matrix M — lower triangle, column-major, n*n f64.
    pub m_lower_col_major: *const f64,
    /// Matrix dimension (number of active DOF).
    pub n: u32,
    /// How many eigenvalues/vectors to return (≤ n).
    pub n_eigenvalues: u32,
    /// Caller-allocated output: `n_eigenvalues` eigenvalues.
    pub out_eigenvalues: *mut f64,
    /// Caller-allocated output: n * n_eigenvalues doubles, col-major.
    pub out_eigenvectors: *mut f64,
    /// Optional human-readable message buffer (may be null).
    pub out_reason: *mut std::os::raw::c_char,
    /// Capacity of `out_reason` including null terminator.
    pub reason_len: u32,
}

extern "C" {
    /// Solve K·x = λ·M·x on the GPU using cuSolverDN Dsygvd.
    ///
    /// Returns `FULLMAG_FEM_OK` on success.
    /// Returns `FULLMAG_FEM_ERR_UNAVAILABLE` (-2) when the GPU/cuSolver stack
    /// is not compiled in; the caller should fall back to the CPU path.
    pub fn fullmag_fem_eigen_dense(desc: *mut fullmag_fem_eigen_dense_desc) -> i32;
}

// ── Append-only FEM Mechanics & Coupled Magnon-Polaron ABI v1 ──

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_elastic_region_desc_v1 {
    pub cell_marker: u32,
    pub symmetry_class: u32,
    pub density_kg_per_m3: f64,
    pub c_voigt_upper_pa: [f64; 21],
    pub crystal_rotation_row_major: [f64; 9],
    pub eta_mass_per_s: f64,
    pub eta_kv_voigt_upper_pa_s: [f64; 21],
    pub b_mel_constants_pa: [f64; 4],
    pub include_lattice_rotation: u32,
    pub reserved_pad: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mech_bc_desc_v1 {
    pub facet_marker: u32,
    pub bc_kind: u32,
    pub value_xyz: [f64; 3],
    pub pml_width_m: f64,
    pub pml_target_reflection: f64,
    pub pml_f0_hz: f64,
    pub waveform_drive_index: u32,
    pub reserved_pad: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_acoustic_drive_desc_v1 {
    pub drive_kind: u32,
    pub target_marker: u32,
    pub geometry_params: [f64; 8],
    pub waveform_params: [f64; 8],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mechanics_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mode: u32,
    pub displacement_order: u32,
    pub time_scheme: u32,
    pub linear_solver_policy: u32,
    pub rho_inf: f64,
    pub mech_rel_tol: f64,
    pub dt_refactor_min_ratio: f64,
    pub dt_refactor_max_ratio: f64,
    pub max_frozen_pcg_iters: u32,
    pub strong_coupling_corrector: u32,
    pub thermal_temperature_k: f64,
    pub thermal_rng_seed: u64,
    pub regions: *const fullmag_fem_elastic_region_desc_v1,
    pub region_count: u64,
    pub boundary_conditions: *const fullmag_fem_mech_bc_desc_v1,
    pub boundary_condition_count: u64,
    pub acoustic_drives: *const fullmag_fem_acoustic_drive_desc_v1,
    pub acoustic_drive_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_magnon_polaron_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub backend_handle: *mut fullmag_fem_backend,
    pub mechanics: *const fullmag_fem_mechanics_desc_v1,
    pub m0_nodal_soa: *const f64,
    pub u0_mech_nodal: *const f64,
    pub k_vectors_rad_per_m: *const f64,
    pub frequencies_hz: *const f64,
    pub target_omega_rad_s: f64,
    pub modal_residual_tol: f64,
    pub k_point_count: u32,
    pub freq_count: u32,
    pub requested_mode_count: u32,
    pub waveguide_2p5d_axis_z: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_magnon_polaron_result_v1 {
    pub out_omega_re_rad_s: *mut f64,
    pub out_omega_im_rad_s: *mut f64,
    pub out_hybridization_chi_ph: *mut f64,
    pub out_max_block_residual: *mut f64,
    pub out_modes_q_u_re_im: *mut f64,
}

include!(concat!(
    env!("OUT_DIR"),
    "/mechanics_abi_v1_layout_assertions.rs"
));

extern "C" {
    pub fn fullmag_fem_backend_configure_mechanics_v1(
        handle: *mut fullmag_fem_backend,
        desc: *const fullmag_fem_mechanics_desc_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_get_gpu_mechanics_amg_coarse_relax_type_v1(
        handle: *mut fullmag_fem_backend,
        out_relax_type: *mut i32,
    ) -> i32;
    pub fn fullmag_fem_backend_get_mechanics_solver_stats_v1(
        handle: *mut fullmag_fem_backend,
        out_max_pcg_iters: *mut u32,
        out_dt_refactor_count: *mut u32,
        out_max_rel_residual: *mut f64,
    ) -> i32;
    pub fn fullmag_fem_solve_coupled_magnon_polaron_v1(
        desc: *const fullmag_fem_magnon_polaron_desc_v1,
        out: *mut fullmag_fem_magnon_polaron_result_v1,
    ) -> i32;
}

// ── Append-only Task 10 FEM CPU Mechanics Ext, Energies, Field Export & Probe ABI ──

pub const FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MECHANICS_ENERGIES_V1_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_sponge_abl_desc_v1 {
    pub region_marker: u32,
    pub face_mask: u32,
    pub thickness_m: f64,
    pub max_damping_per_s: f64,
    pub exponent: f64,
}

pub const FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_LINEAR: u32 = 0;
pub const FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_QUADRATIC: u32 = 1;
pub const FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_SMOOTHERSTEP: u32 = 2;
pub const FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_LOGARITHMIC: u32 = 3;
pub const FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_TANH: u32 = 4;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_drive_envelope_desc_v1 {
    pub drive_index: u32,
    pub env_kind: u32,
    pub interp_mode: u32,
    pub extrap_mode: u32,
    pub params: [f64; 4],
    pub times_s: *const f64,
    pub values: *const f64,
    pub point_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_mech_load_desc_v1 {
    pub load_kind: u32,
    pub region_marker: u32,
    pub values: [f64; 6],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mechanics_ext_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub use_mitc6_ans_eas: u32,
    pub use_b_bar_sri: u32,
    pub has_explicit_rho_inf: u32,
    pub reserved_pad: u32,
    pub sponge_abls: *const fullmag_fem_sponge_abl_desc_v1,
    pub sponge_abl_count: u64,
    pub drive_envelopes: *const fullmag_fem_drive_envelope_desc_v1,
    pub drive_envelope_count: u64,
    pub loads: *const fullmag_fem_mech_load_desc_v1,
    pub load_count: u64,
    pub mech_abs_tol: f64,
    pub sponge_abl_ramp_widths_m: *const f64,
    pub sponge_abl_profile_kinds: *const u32,
    pub sponge_abl_use_global_bbox: *const u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_mechanics_energies_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub active: u32,
    pub mode: u32,
    pub mech_vertex_count: u64,
    pub e_el_j: f64,
    pub e_kin_el_j: f64,
    pub e_mel_j: f64,
    pub elastic_residual_norm: f64,
}

extern "C" {
    pub fn fullmag_fem_backend_configure_mechanics_ext_v1(
        handle: *mut fullmag_fem_backend,
        desc: *const fullmag_fem_mechanics_desc_v1,
        ext: *const fullmag_fem_mechanics_ext_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_get_mechanics_energies_v1(
        handle: *mut fullmag_fem_backend,
        out_energies: *mut fullmag_fem_mechanics_energies_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_copy_mechanics_field_f64_v1(
        handle: *mut fullmag_fem_backend,
        field_kind: u32,
        out_buf: *mut f64,
        out_len: u64,
    ) -> i32;
    pub fn fullmag_fem_backend_copy_mech_vertex_to_parent_v1(
        handle: *mut fullmag_fem_backend,
        out_indices: *mut u32,
        out_len: u64,
        out_count: *mut u64,
    ) -> i32;
    pub fn fullmag_fem_cpu_mechanics_probe_v1(
        case_name: *const c_char,
        out_json: *mut c_char,
        out_json_capacity: u64,
    ) -> i32;
    pub fn fullmag_fem_gpu_mechanics_probe_v1(
        case_name: *const c_char,
        out_json: *mut c_char,
        out_json_capacity: u64,
    ) -> i32;
    pub fn fullmag_fem_backend_get_mechanics_resolved_solver_v1(
        handle: *mut fullmag_fem_backend,
        out_buf: *mut c_char,
        out_capacity: u64,
    ) -> i32;
    pub fn fullmag_fem_cpu_hpc_probe_v1(
        case_name: *const c_char,
        out_json: *mut c_char,
        out_json_capacity: u64,
    ) -> i32;
}

pub const FULLMAG_FEM_MAGNON_POLARON_EXT_V1_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_magnon_polaron_ext_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub include_damping: u32,
    pub use_gpu: u32,
    pub use_sylvester_inertia: u32,
    pub periodic_axis_mask: u32,
    pub u0_value_count: u64,
    pub omega_min_rad_s: f64,
    pub omega_max_rad_s: f64,
    pub h_rf_re_a_m: [f64; 3],
    pub h_rf_im_a_m: [f64; 3],
    pub out_absorbed_power_w: *mut f64,
    pub out_disp_amplitude_m: *mut f64,
    pub out_mean_delta_u_re_im: *mut f64,
    pub out_mode_count_found: *mut u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_magnon_polaron_ext_susceptibility_v1 {
    pub base: fullmag_fem_magnon_polaron_ext_v1,
    pub out_susceptibility: *mut f64,
    pub susceptibility_double_count: u64,
}

impl fullmag_fem_magnon_polaron_ext_susceptibility_v1 {
    /// Advertise the v1 prefix alone when the optional susceptibility output is empty.
    pub fn with_output(
        mut base: fullmag_fem_magnon_polaron_ext_v1,
        output: &mut [[f64; 22]],
    ) -> Self {
        base.struct_size = if output.is_empty() {
            std::mem::size_of::<fullmag_fem_magnon_polaron_ext_v1>()
        } else {
            std::mem::size_of::<Self>()
        } as u32;
        Self {
            base,
            out_susceptibility: if output.is_empty() {
                std::ptr::null_mut()
            } else {
                output.as_mut_ptr().cast()
            },
            susceptibility_double_count: 22 * output.len() as u64,
        }
    }
}

extern "C" {
    pub fn fullmag_fem_solve_coupled_magnon_polaron_ext_v1(
        desc: *const fullmag_fem_magnon_polaron_desc_v1,
        ext: *const fullmag_fem_magnon_polaron_ext_v1,
        out: *mut fullmag_fem_magnon_polaron_result_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_coupled_magnon_polaron_diagnostics_v1(
        desc: *const fullmag_fem_magnon_polaron_desc_v1,
        ext: *const fullmag_fem_magnon_polaron_ext_v1,
        out: *mut fullmag_fem_magnon_polaron_result_v1,
        out_max_cudss_pivots: *mut i32,
    ) -> i32;
    pub fn fullmag_fem_solve_coupled_magnon_polaron_tracked_v1(
        desc: *const fullmag_fem_magnon_polaron_desc_v1,
        ext: *const fullmag_fem_magnon_polaron_ext_v1,
        out: *mut fullmag_fem_magnon_polaron_result_v1,
        out_max_cudss_pivots: *mut i32,
        out_branch_ids: *mut u32,
        branch_id_capacity: u64,
        out_tracking_omega_ref_rad_s: *mut f64,
    ) -> i32;
    pub fn fullmag_fem_solve_coupled_magnon_polaron_tensors_v1(
        desc: *const fullmag_fem_magnon_polaron_desc_v1,
        ext: *const fullmag_fem_magnon_polaron_ext_v1,
        out: *mut fullmag_fem_magnon_polaron_result_v1,
        out_max_cudss_pivots: *mut i32,
        out_branch_ids: *mut u32,
        branch_id_capacity: u64,
        out_tracking_omega_ref_rad_s: *mut f64,
        out_strain: *mut f64,
        out_stress: *mut f64,
        tensor_capacity: u64,
    ) -> i32;
    pub fn fullmag_fem_magnon_polaron_probe_v1(
        case_name: *const c_char,
        out_json: *mut c_char,
        out_json_capacity: u64,
    ) -> i32;
    pub fn fullmag_fem_backend_solve_mech_quasistatic_v1(
        handle: *mut fullmag_fem_backend,
        time_s: f64,
    ) -> i32;
    pub fn fullmag_fem_backend_step_mech_only_v1(
        handle: *mut fullmag_fem_backend,
        start_time_s: f64,
        dt_s: f64,
    ) -> i32;
}

// ── Persistent steady-transport session ABI (v1) ─────────────────────────

pub const FULLMAG_FEM_STEADY_TRANSPORT_SESSION_ABI_VERSION: u32 = 1;

#[repr(C)]
pub struct fullmag_fem_steady_transport_session_v1 {
    _private: [u8; 0],
}

#[repr(C)]
pub struct fullmag_fem_steady_transport_session_create_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub base: fullmag_fem_steady_transport_request_v1,
    pub is_reciprocal_m2: u32,
    pub reserved_model: u32,
    pub sigma_parallel_spm: f64,
    pub sigma_perpendicular_spm: f64,
    pub sigma_ahe_spm: f64,
    pub session_flags: u64,
}

#[repr(C)]
pub struct fullmag_fem_steady_transport_session_diagnostics_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub session_id: u64,
    pub charge_cache_hits: u64,
    pub charge_solve_count: u64,
    pub mesh_rebuild_count: u64,
    pub warm_start_iterations: i32,
    pub warm_start_used: i32,
    pub charge_scaled_from_cache: i32,
    pub reserved: i32,
    pub error_message: [c_char; 256],
}

extern "C" {
    pub fn fullmag_fem_steady_transport_session_create_v1(
        request: *const fullmag_fem_steady_transport_session_create_request_v1,
        out_session: *mut *mut fullmag_fem_steady_transport_session_v1,
        error_message: *mut c_char,
        error_message_capacity: u64,
    ) -> i32;

    pub fn fullmag_fem_steady_transport_session_evaluate_v1(
        session: *mut fullmag_fem_steady_transport_session_v1,
        request: *const fullmag_fem_steady_transport_request_v1,
        result: *mut fullmag_fem_steady_transport_result_v1,
        diagnostics: *mut fullmag_fem_steady_transport_session_diagnostics_v1,
    ) -> i32;

    pub fn fullmag_fem_steady_transport_session_evaluate_m2_v1(
        session: *mut fullmag_fem_steady_transport_session_v1,
        request: *const fullmag_fem_steady_transport_m2_request_v1,
        result: *mut fullmag_fem_steady_transport_result_v1,
        diagnostics: *mut fullmag_fem_steady_transport_session_diagnostics_v1,
    ) -> i32;

    pub fn fullmag_fem_steady_transport_session_invalidate_v1(
        session: *mut fullmag_fem_steady_transport_session_v1,
    );

    pub fn fullmag_fem_steady_transport_session_destroy_v1(
        session: *mut fullmag_fem_steady_transport_session_v1,
    );
}

// ── FND-010: compile-time FFI enum parity checks ──

#[cfg(test)]
mod tests {
    #[test]
    fn susceptibility_abi_v1_preserves_the_original_descriptor_for_existing_requests() {
        use std::mem::{offset_of, size_of};
        type Base = fullmag_fem_magnon_polaron_ext_v1;
        type Extended = fullmag_fem_magnon_polaron_ext_susceptibility_v1;
        assert_eq!(offset_of!(Extended, base), 0);
        assert_eq!(offset_of!(Extended, out_susceptibility), size_of::<Base>());
        #[cfg(target_pointer_width = "64")]
        assert_eq!((size_of::<Base>(), size_of::<Extended>()), (128, 144));
        // This C descriptor contains only raw pointers and numeric values.
        let base: Base = unsafe { std::mem::zeroed() };
        let legacy = Extended::with_output(base, &mut []);
        assert_eq!(legacy.base.struct_size as usize, size_of::<Base>());
        assert!(legacy.out_susceptibility.is_null());
        assert_eq!(legacy.susceptibility_double_count, 0);
        let mut points = [[0.0; 22]; 2];
        let extended = Extended::with_output(base, &mut points);
        assert_eq!(extended.base.struct_size as usize, size_of::<Extended>());
        assert_eq!(extended.out_susceptibility, points.as_mut_ptr().cast::<f64>());
        assert_eq!(extended.susceptibility_double_count, 44);
    }

    #[cfg(feature = "build-native")]
    #[test]
    fn artifact_identity_v1_native_boundary_rejects_aliases_and_bad_layout() {
        use std::ffi::CString;
        let owner = CString::new("owner:exact").unwrap();
        let mut identity = super::FullmagFemFrequencyDomainArtifactIdentityV1 {
            abi_version: super::FULLMAG_FEM_FREQUENCY_DOMAIN_ARTIFACT_IDENTITY_V1,
            struct_size: std::mem::size_of::<super::FullmagFemFrequencyDomainArtifactIdentityV1>() as u32,
            session_id: owner.as_ptr(),
            run_id: owner.as_ptr(),
            stage_id: owner.as_ptr(),
            runtime_id: owner.as_ptr(),
        };
        let validate = |value: &super::FullmagFemFrequencyDomainArtifactIdentityV1| unsafe {
            super::fullmag_fem_frequency_domain_validate_artifact_identity_v1(value)
        };
        assert_eq!(validate(&identity), super::FULLMAG_FEM_OK);
        for invalid in ["", "current", "Run:CURRENT", "scope:Current", "runtime:not_provided", "\u{a0}CURRENT\u{a0}", "run:\u{85}"] {
            let candidate = CString::new(invalid).unwrap();
            identity.run_id = candidate.as_ptr();
            assert_eq!(validate(&identity), super::FULLMAG_FEM_ERR_INVALID, "{invalid:?}");
        }
        let malformed_utf8 = CString::new(vec![0xc0, 0xaf]).unwrap();
        identity.run_id = malformed_utf8.as_ptr();
        assert_eq!(validate(&identity), super::FULLMAG_FEM_ERR_INVALID);
        identity.run_id = owner.as_ptr();
        identity.abi_version = 99;
        assert_eq!(validate(&identity), super::FULLMAG_FEM_ERR_INVALID);
        identity.abi_version = super::FULLMAG_FEM_FREQUENCY_DOMAIN_ARTIFACT_IDENTITY_V1;
        identity.struct_size = 0;
        assert_eq!(validate(&identity), super::FULLMAG_FEM_ERR_INVALID);
        assert_eq!(unsafe {
            super::fullmag_fem_frequency_domain_validate_artifact_identity_v1(std::ptr::null())
        }, super::FULLMAG_FEM_ERR_INVALID);
    }

    use super::*;

    #[test]
    fn stage_clock_v2_preserves_the_legacy_symbol() {
        let _legacy: unsafe extern "C" fn(*mut fullmag_fem_backend, f64) -> i32 =
            fullmag_fem_backend_begin_stage;
        let _split_clock: unsafe extern "C" fn(*mut fullmag_fem_backend, f64, f64) -> i32 =
            fullmag_fem_backend_begin_stage_v2;
    }

    #[test]
    fn accepted_state_restore_v1_has_a_versioned_native_symbol() {
        let _restore: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const f64,
            u64,
            u64,
            f64,
            f64,
        ) -> i32 = fullmag_fem_backend_restore_accepted_state_v1;
    }

    #[test]
    fn hysteresis_supervisor_abi_v1_signatures_match_c() {
        assert_eq!(FULLMAG_FEM_SUPERVISOR_MAX_RING_SLOTS, 5);
        assert_eq!(FULLMAG_FEM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE, 1);
        assert_eq!(FULLMAG_FEM_SUPERVISOR_PERTURB_LOW_K_PERIODIC, 2);

        let _alloc: unsafe extern "C" fn(*mut fullmag_fem_backend, u32) -> i32 =
            fullmag_fem_backend_supervisor_alloc_ring_v1;
        let _save: unsafe extern "C" fn(*mut fullmag_fem_backend, u32) -> i32 =
            fullmag_fem_backend_supervisor_save_slot_v1;
        let _restore: unsafe extern "C" fn(*mut fullmag_fem_backend, u32) -> i32 =
            fullmag_fem_backend_supervisor_restore_slot_v1;
        let _perturb: unsafe extern "C" fn(*mut fullmag_fem_backend, f64, u32, u64) -> i32 =
            fullmag_fem_backend_supervisor_perturb_v1;
        let _prepare_thermal: unsafe extern "C" fn(*mut fullmag_fem_backend) -> i32 =
            fullmag_fem_backend_supervisor_prepare_thermal_v1;
        let _set_thermal: unsafe extern "C" fn(*mut fullmag_fem_backend, f64, u64) -> i32 =
            fullmag_fem_backend_set_thermal_v1;
        let _set_integrator: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            fullmag_fem_integrator,
        ) -> i32 = fullmag_fem_backend_set_integrator_v1;
    }

    #[test]
    fn typed_mesh_v3_abi_layout_and_wire_codes_are_frozen() {
        assert_eq!(FULLMAG_FEM_MESH_DESC_ABI_VERSION, 3);
        assert_eq!(FULLMAG_FEM_CELL_TET4, 1);
        assert_eq!(FULLMAG_FEM_CELL_PRISM6, 2);
        assert_eq!(FULLMAG_FEM_CELL_PYRAMID5, 3);
        assert_eq!(FULLMAG_FEM_CELL_HEX8, 4);
        assert_eq!(FULLMAG_FEM_FACET_TRI3, 1);
        assert_eq!(FULLMAG_FEM_FACET_QUAD4, 2);
        assert_eq!(FULLMAG_FEM_FACET_ROLE_EXTERIOR, 1);
        assert_eq!(FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 2);
        assert_eq!(FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM, 3);

        assert_eq!(std::mem::size_of::<fullmag_fem_mesh_desc>(), 264);
        assert_eq!(std::mem::align_of::<fullmag_fem_mesh_desc>(), 8);
        assert_eq!(std::mem::offset_of!(fullmag_fem_mesh_desc, abi_version), 0);
        assert_eq!(std::mem::offset_of!(fullmag_fem_mesh_desc, struct_size), 4);
        assert_eq!(std::mem::offset_of!(fullmag_fem_mesh_desc, nodes_xyz), 8);
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, nodes_xyz_len),
            16
        );
        assert_eq!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_types), 24);
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, cell_types_len),
            32
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, cell_offsets),
            40
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, cell_offsets_len),
            48
        );
        assert_eq!(std::mem::offset_of!(fullmag_fem_mesh_desc, cell_nodes), 56);
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, cell_nodes_len),
            64
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, cell_global_ordinals),
            72
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, cell_global_ordinals_len),
            80
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, cell_markers),
            88
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, cell_markers_len),
            96
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_types),
            104
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_types_len),
            112
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_roles),
            120
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_roles_len),
            128
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_offsets),
            136
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_offsets_len),
            144
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_nodes),
            152
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_nodes_len),
            160
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_global_ordinals),
            168
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_global_ordinals_len),
            176
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_markers),
            184
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, facet_markers_len),
            192
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, periodic_node_pairs),
            200
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, periodic_node_pairs_len),
            208
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, periodic_boundary_pair_markers),
            216
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mesh_desc, periodic_boundary_pair_markers_len),
            224
        );
        assert_eq!(std::mem::offset_of!(fullmag_fem_mesh_desc, geometry_edges), 232);
        assert_eq!(std::mem::offset_of!(fullmag_fem_mesh_desc, geometry_edges_len), 240);
        assert_eq!(std::mem::offset_of!(fullmag_fem_mesh_desc, geometry_points_m), 248);
        assert_eq!(std::mem::offset_of!(fullmag_fem_mesh_desc, geometry_points_m_len), 256);
    }

    #[test]
    fn adaptive_v2_keeps_legacy_layout_as_a_versioned_base() {
        assert_eq!(
            std::mem::size_of::<fullmag_fem_adaptive_config>(),
            8 * std::mem::size_of::<f64>() + 2 * std::mem::size_of::<u32>()
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_adaptive_config_v2, base),
            2 * std::mem::size_of::<u32>()
        );
        assert_eq!(FULLMAG_FEM_ADAPTIVE_CONFIG_V2_ABI_VERSION, 2);
    }

    #[test]
    fn solver_attempt_v2_layout_extends_v1_without_mutating_it() {
        assert_eq!(FULLMAG_FEM_SOLVER_ATTEMPT_RECORD_V1_ABI_VERSION, 1);
        assert_eq!(FULLMAG_FEM_SOLVER_ATTEMPT_RECORD_V2_ABI_VERSION, 2);
        assert_eq!(
            std::mem::size_of::<fullmag_fem_solver_attempt_record_v1>(),
            104
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_solver_attempt_record_v2>(),
            152
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_solver_attempt_record_v2, error_norm_type),
            104
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_solver_attempt_record_v2, active_node_count),
            112
        );
        assert_eq!(FULLMAG_FEM_SOLVER_ERROR_NORM_MASS_WEIGHTED_RMS, 2);
    }

    #[test]
    fn endpoint_cache_telemetry_v1_layout_is_versioned_and_stable() {
        assert_eq!(FULLMAG_FEM_ENDPOINT_CACHE_TELEMETRY_V1_ABI_VERSION, 1);
        assert_eq!(
            std::mem::size_of::<fullmag_fem_endpoint_cache_telemetry_v1>(),
            80
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_endpoint_cache_telemetry_v1,
                final_rhs_evaluations
            ),
            8
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_endpoint_cache_telemetry_v1,
                accepted_step_wall_time_ns
            ),
            40
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_endpoint_cache_telemetry_v1, available),
            48
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_endpoint_cache_telemetry_v1,
                cache_projection_valid
            ),
            72
        );
        assert_eq!(FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_HIT, 1);
        assert_eq!(FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_UNAVAILABLE, 8);
    }

    #[test]
    fn cpu_fixed_coupling_v1_has_separate_stable_layout() {
        assert_eq!(FULLMAG_FEM_CPU_FIXED_COUPLING_V1_ABI_VERSION, 1);
        assert_eq!(std::mem::size_of::<fullmag_fem_cpu_transfer_diagnostics_v1>(), 336);
        assert_eq!(std::mem::offset_of!(fullmag_fem_cpu_transfer_diagnostics_v1, build_count), 264);
        assert_eq!(std::mem::size_of::<fullmag_fem_cpu_fixed_coupling_v1>(), 688);
        assert_eq!(std::mem::offset_of!(fullmag_fem_cpu_fixed_coupling_v1, rhs), 16);
        assert_eq!(std::mem::offset_of!(fullmag_fem_cpu_fixed_coupling_v1, recovery), 352);
    }

    #[test]
    fn representation_receipt_v1_layout_is_versioned_and_stable() {
        assert_eq!(FULLMAG_FEM_REPRESENTATION_RECEIPT_V1_ABI_VERSION, 1);
        assert_eq!(
            std::mem::size_of::<fullmag_fem_representation_receipt_v1>(),
            88
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_representation_receipt_v1, local_node_count),
            24
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_representation_receipt_v1,
                hot_loop_gather_scatter_bytes
            ),
            80
        );
        assert_eq!(FULLMAG_FEM_REPRESENTATION_SPACE_LOCAL_NODE_AOS, 1);
        assert_eq!(FULLMAG_FEM_MATERIAL_LOCATION_SCALAR, 1);
        assert_eq!(FULLMAG_FEM_MATERIAL_LOCATION_NODAL_P1, 2);
        assert_eq!(FULLMAG_FEM_MATERIAL_LOCATION_ELEMENT_DG0, 3);
    }

    /// Verify the Rust observable enum has the expected number of variants
    /// matching the C header (M=1 .. DEMAG_PHI=14 -> 14 variants).
    #[test]
    fn observable_enum_has_15_variants() {
        let variants = [
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_M,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EX,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DEMAG,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EXT,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EFF,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_ANI,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DMI,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_MEL,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DMI_BULK,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_OE,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_THERM,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_TORQUE,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_DEMAG_PHI,
            fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DRIVE,
        ];
        assert_eq!(variants.len(), 15);
        // Verify sequential discriminants 1..=15
        for (i, v) in variants.iter().enumerate() {
            assert_eq!(
                *v as i32,
                (i + 1) as i32,
                "variant {i} discriminant mismatch"
            );
        }
    }

    #[test]
    fn regional_field_drive_ffi_layout_matches_native_runtime() {
        let mut layout =
            std::mem::MaybeUninit::<fullmag_fem_regional_field_drive_abi_layout>::zeroed();
        let rc = unsafe { fullmag_fem_get_regional_field_drive_abi_layout(layout.as_mut_ptr()) };
        assert_eq!(rc, FULLMAG_FEM_OK);
        let layout = unsafe { layout.assume_init() };
        assert_eq!(
            layout.abi_version,
            FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION
        );
        assert_eq!(layout.struct_size as usize, std::mem::size_of_val(&layout));
        assert_eq!(
            layout.time_dependence_desc_size as usize,
            std::mem::size_of::<fullmag_fem_time_dependence_desc>()
        );
        assert_eq!(
            layout.field_target_desc_size as usize,
            std::mem::size_of::<fullmag_fem_field_target_desc>()
        );
        assert_eq!(
            layout.spatial_profile_desc_size as usize,
            std::mem::size_of::<fullmag_fem_spatial_profile_desc>()
        );
        assert_eq!(
            layout.regional_field_drive_desc_size as usize,
            std::mem::size_of::<fullmag_fem_regional_field_drive_desc>()
        );
        assert_eq!(
            layout.plan_desc_size as usize,
            std::mem::size_of::<fullmag_fem_plan_desc>()
        );
        assert_eq!(
            layout.step_stats_size as usize,
            std::mem::size_of::<fullmag_fem_step_stats>()
        );
        assert_eq!(
            layout.plan_regional_field_drives_offset as usize,
            std::mem::offset_of!(fullmag_fem_plan_desc, regional_field_drives)
        );
        assert_eq!(
            layout.plan_regional_field_drive_count_offset as usize,
            std::mem::offset_of!(fullmag_fem_plan_desc, regional_field_drive_count)
        );
        assert_eq!(
            layout.plan_stage_start_time_s_offset as usize,
            std::mem::offset_of!(fullmag_fem_plan_desc, stage_start_time_s)
        );
        assert_eq!(
            layout.step_stats_drive_energy_joules_offset as usize,
            std::mem::offset_of!(fullmag_fem_step_stats, drive_energy_joules)
        );
        assert_eq!(
            layout.step_stats_rk_transaction_capture_host_wall_time_ns_offset as usize,
            std::mem::offset_of!(
                fullmag_fem_step_stats,
                rk_transaction_capture_host_wall_time_ns
            )
        );
        assert_eq!(
            layout.step_stats_demag_hypre_timed_solve_count_offset as usize,
            std::mem::offset_of!(fullmag_fem_step_stats, demag_hypre_timed_solve_count)
        );
        let former_tail_offset =
            std::mem::offset_of!(fullmag_fem_step_stats, demag_hypre_timed_solve_count);
        assert_eq!(former_tail_offset, 528);
        assert!(
            std::mem::offset_of!(fullmag_fem_step_stats, demag_potential_order)
                > former_tail_offset
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_step_stats, demag_potential_true_dof_count)
                > former_tail_offset
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_step_stats, demag_variational_energy_joules)
                > former_tail_offset
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_step_stats, demag_recovered_field_energy_joules)
                > former_tail_offset
        );
    }

    /// Verify plan desc contains the use_consistent_mass field (FND-013).
    #[test]
    fn plan_desc_has_consistent_mass_field() {
        let plan = std::mem::MaybeUninit::<fullmag_fem_plan_desc>::zeroed();
        let plan = unsafe { plan.assume_init() };
        assert_eq!(plan.use_consistent_mass, 0);
        assert_eq!(plan.eager_initial_effective_field, 0);
        assert_eq!(plan.has_precession_enabled, 0);
        assert_eq!(plan.precession_enabled, 0);
    }

    #[test]
    fn versioned_stt_extension_is_append_only_after_legacy_plan_prefix() {
        let legacy_tail = std::mem::offset_of!(fullmag_fem_plan_desc, precession_enabled);
        assert!(
            std::mem::offset_of!(fullmag_fem_plan_desc, stt_formula_version) > legacy_tail,
            "versioned STT fields must not shift the established time-domain plan ABI prefix"
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_plan_desc, stt_active_element_mask_len)
                > std::mem::offset_of!(fullmag_fem_plan_desc, stt_formula_version)
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_plan_desc, has_prescribed_sot)
                > std::mem::offset_of!(fullmag_fem_plan_desc, stt_active_element_mask_len)
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_plan_desc, sot_active_node_mask_len)
                > std::mem::offset_of!(fullmag_fem_plan_desc, has_prescribed_sot)
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_plan_desc, sot_envelope)
                > std::mem::offset_of!(fullmag_fem_plan_desc, sot_active_node_mask_len)
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_sot_envelope_desc, abi_version),
            0
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_sot_envelope_desc, struct_size)
                > std::mem::offset_of!(fullmag_fem_sot_envelope_desc, abi_version)
        );
    }

    #[test]
    fn frozen_spins_extension_is_append_only_after_sot_extension() {
        let sot_tail = std::mem::offset_of!(fullmag_fem_plan_desc, sot_envelope);
        assert!(
            std::mem::offset_of!(fullmag_fem_plan_desc, frozen_mask) > sot_tail,
            "frozen spins descriptor must remain strictly after the prescribed SOT extension"
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_plan_desc, frozen_mask_len)
                > std::mem::offset_of!(fullmag_fem_plan_desc, frozen_mask)
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_plan_desc, frozen_reference_xyz)
                > std::mem::offset_of!(fullmag_fem_plan_desc, frozen_mask_len)
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_plan_desc, frozen_reference_len)
                > std::mem::offset_of!(fullmag_fem_plan_desc, frozen_reference_xyz)
        );
        assert_eq!(std::mem::size_of::<fullmag_fem_plan_desc>(), 1648);
        assert_eq!(FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION, 2);
        assert_eq!(std::mem::offset_of!(fullmag_fem_plan_desc_v2, base), 8);
        assert!(
            std::mem::offset_of!(fullmag_fem_plan_desc_v2, has_rotated_interfacial_dmi)
                >= 8 + std::mem::size_of::<fullmag_fem_plan_desc>()
        );
        assert_eq!(FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION, 2);
        assert_eq!(FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION, 3);
        assert_eq!(FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION, 4);
        assert_eq!(FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION, 5);
        assert_eq!(std::mem::size_of::<fullmag_fem_plan_desc_v2>(), 1672);
        assert_eq!(std::mem::size_of::<fullmag_fem_plan_desc_v3>(), 1688);
        assert_eq!(std::mem::size_of::<fullmag_fem_plan_desc_v4>(), 1704);
        assert_eq!(std::mem::size_of::<fullmag_fem_plan_desc_v5>(), 1720);
        assert_eq!(std::mem::offset_of!(fullmag_fem_plan_desc_v4, base), 8);
        assert_eq!(std::mem::offset_of!(fullmag_fem_plan_desc_v4, poisson_boundary_marker),
                   8 + std::mem::size_of::<fullmag_fem_plan_desc_v3>());
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_plan_desc_v5, gpu_demag_solver_strategy),
            8
        );
        assert_eq!(std::mem::offset_of!(fullmag_fem_plan_desc_v5, reserved), 12);
        assert_eq!(std::mem::offset_of!(fullmag_fem_plan_desc_v5, base), 16);
        assert_eq!(
            std::mem::size_of::<fullmag_fem_gpu_demag_linear_solver_provenance_v1>(),
            48
        );
        assert_eq!(std::mem::offset_of!(fullmag_fem_plan_desc_v3, base), 8);
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_plan_desc_v3, mixed_body_certificate_v2),
            8 + std::mem::size_of::<fullmag_fem_plan_desc_v2>()
        );
        assert_eq!(FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION, 1);
        assert_eq!(FULLMAG_FEM_PLAN_DESC_V6_ABI_VERSION, 6);
        assert_eq!(std::mem::size_of::<fullmag_fem_vdw_thermo_llb_ext_v1>(), 200);
        assert_eq!(std::mem::size_of::<fullmag_fem_plan_desc_v6>(), 1736);
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_plan_desc_v6, vdw_thermo_llb_ext),
            8
        );
        assert_eq!(std::mem::offset_of!(fullmag_fem_plan_desc_v6, base), 16);
    }

    #[test]
    fn steady_transport_v1_request_and_result_are_self_describing_and_append_only() {
        assert_eq!(FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION, 1);
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_steady_transport_request_v1, abi_version),
            0
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_steady_transport_request_v1, struct_size)
                > std::mem::offset_of!(fullmag_fem_steady_transport_request_v1, abi_version)
        );
        assert!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_request_v1,
                spin_dirichlet_values_v
            ) > std::mem::offset_of!(fullmag_fem_steady_transport_request_v1, mesh)
        );
        assert!(
            std::mem::offset_of!(fullmag_fem_steady_transport_result_v1, torque_xyz_len)
                > std::mem::offset_of!(
                    fullmag_fem_steady_transport_result_v1,
                    electric_potential_v
                )
        );
    }

    #[test]
    fn steady_transport_session_v1_layout_is_versioned_and_stable() {
        assert_eq!(FULLMAG_FEM_STEADY_TRANSPORT_SESSION_ABI_VERSION, 1);
        assert_eq!(
            std::mem::size_of::<fullmag_fem_steady_transport_session_diagnostics_v1>(),
            320
        );
        assert_eq!(
            std::mem::align_of::<fullmag_fem_steady_transport_session_diagnostics_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_session_diagnostics_v1,
                abi_version
            ),
            0
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_session_diagnostics_v1,
                session_id
            ),
            16
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_session_diagnostics_v1,
                error_message
            ),
            64
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_session_create_request_v1,
                abi_version
            ),
            0
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_session_create_request_v1,
                base
            ),
            16
        );
        assert!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_session_create_request_v1,
                session_flags
            ) > std::mem::offset_of!(
                fullmag_fem_steady_transport_session_create_request_v1,
                sigma_ahe_spm
            )
        );
    }

    #[test]
    fn charge_transport_v1_layout_is_versioned_and_stable() {
        assert_eq!(FULLMAG_FEM_CHARGE_TRANSPORT_ABI_VERSION, 1);
        assert_eq!(
            std::mem::size_of::<fullmag_fem_charge_transport_request_v1>(),
            376
        );
        assert_eq!(
            std::mem::align_of::<fullmag_fem_charge_transport_request_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_charge_transport_request_v1, abi_version),
            0
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_charge_transport_request_v1, mesh),
            48
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_charge_transport_request_v1,
                charge_conductivity_spm_per_element
            ),
            312
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_charge_transport_request_v1,
                dirichlet_boundary_attributes
            ),
            352
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_charge_transport_result_v1>(),
            1392
        );
        assert_eq!(
            std::mem::align_of::<fullmag_fem_charge_transport_result_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_charge_transport_result_v1, electric_potential_v),
            16
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_charge_transport_result_v1,
                charge_current_density_xyz_apm2
            ),
            40
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_charge_transport_result_v1,
                current_density_volume_average_apm2
            ),
            88
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_charge_transport_result_v1, error_message),
            112
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_charge_transport_result_v2>(),
            1416
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_charge_transport_result_v2,
                dirichlet_boundary_currents_a
            ),
            1392
        );
    }

    #[test]
    fn steady_transport_m2_request_keeps_v1_as_a_nested_prefix() {
        assert_eq!(FULLMAG_FEM_STEADY_TRANSPORT_M2_ABI_VERSION, 1);
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_steady_transport_m2_request_v1, base),
            0
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_m2_request_v1,
                sigma_parallel_spm
            ),
            std::mem::size_of::<fullmag_fem_steady_transport_request_v1>()
        );
        assert!(
            std::mem::size_of::<fullmag_fem_steady_transport_m2_request_v1>()
                >= std::mem::size_of::<fullmag_fem_steady_transport_request_v1>()
                    + 3 * std::mem::size_of::<f64>()
        );
    }

    #[test]
    fn steady_transport_rt0_extension_layout_is_frozen_and_append_only() {
        assert_eq!(FULLMAG_FEM_STEADY_TRANSPORT_RT0_ABI_VERSION, 1);
        assert_eq!(FULLMAG_FEM_STEADY_TRANSPORT_RT0_CLOSURE_CLOSED_GEOMETRY, 1);
        assert_eq!(FULLMAG_FEM_STEADY_TRANSPORT_RT0_CLOSURE_EXTERNAL_LEAD, 2);
        assert_eq!(
            std::mem::size_of::<fullmag_fem_steady_transport_request_v1>(),
            504
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_steady_transport_rt0_request_v1, base),
            16
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_steady_transport_rt0_request_v1>(),
            808
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_steady_transport_rt0_request_v1, identity),
            528
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_steady_transport_rt0_request_v1, pins),
            624
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_steady_transport_rt0_request_v1, closed_geometry),
            760
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_steady_transport_rt0_result_v1>(),
            1752
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_steady_transport_rt0_result_v1, operator_version),
            128
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_result_v1,
                view_identity_digest
            ),
            402
        );
        assert_eq!(FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_ABI_VERSION, 1);
        assert_eq!(FULLMAG_FEM_STEADY_TRANSPORT_RT0_CHARGE_SNAPSHOT_ABI_VERSION, 1);
        assert_eq!(
            std::mem::size_of::<fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1>(),
            512
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
                electric_potential_v
            ),
            16
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
                source_view_identity_digest
            ),
            184
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_steady_transport_rt0_oersted_request_v1, rt0),
            16
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_request_v1,
                target_points_xyz
            ),
            824
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_steady_transport_rt0_oersted_request_v1>(),
            872
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_steady_transport_rt0_oersted_result_v1, rt0),
            16
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_result_v1,
                operator_version
            ),
            1824
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_result_v1,
                source_view_identity_digest
            ),
            1920
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_steady_transport_rt0_oersted_result_v1>(),
            3272
        );
        assert_eq!(
            FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_VECTOR_POTENTIAL_ABI_VERSION,
            1
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1,
                rt0
            ),
            16
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                rt0
            ),
            16
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1>(
            ),
            856
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1,
                mu0_si
            ),
            824
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1,
                relative_tolerance
            ),
            832
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1,
                maximum_nd_dofs
            ),
            840
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1,
                maximum_h1_dofs
            ),
            844
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1,
                boundary_gauge_variant
            ),
            848
        );
        // 3432 B is the frozen prefix size before the append-only nodal H1
        // projection fields below. The complete v1 result is asserted as
        // 3456 B at the end of this test.
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                a_dofs_t_m
            ),
            1768
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                a_dofs_t_m_capacity
            ),
            1776
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                a_dofs_t_m_len
            ),
            1784
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                gauge_dofs_apm
            ),
            1792
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                gauge_dofs_apm_capacity
            ),
            1800
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                gauge_dofs_apm_len
            ),
            1808
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                compatible_b_dofs_t
            ),
            1816
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                compatible_b_dofs_t_capacity
            ),
            1824
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                compatible_b_dofs_t_len
            ),
            1832
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                compatible_h_dofs_apm
            ),
            1840
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                compatible_h_dofs_apm_capacity
            ),
            1848
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                compatible_h_dofs_apm_len
            ),
            1856
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                converged
            ),
            1864
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                harmonic_count
            ),
            1868
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                essential_nd_dof_count
            ),
            1872
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                essential_h1_dof_count
            ),
            1876
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                first_block_residual
            ),
            1880
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                constraint_residual
            ),
            1888
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                weak_ampere_residual
            ),
            1896
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                compatible_divergence_residual
            ),
            1904
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                source_pairing_norm
            ),
            1912
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                operator_version
            ),
            1920
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                source_view_identity_digest
            ),
            2016
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                boundary_gauge_variant
            ),
            2081
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                error_message
            ),
            2145
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                diagnostics_json
            ),
            2401
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                nodal_h_xyz_apm
            ),
            3432
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                nodal_h_xyz_apm_capacity
            ),
            3440
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1,
                nodal_h_xyz_apm_len
            ),
            3448
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1>(
            ),
            3456
        );
    }

    /// Verify plan desc carries optional discontinuous per-element A/Ms coefficients.
    #[test]
    fn plan_desc_has_element_material_coefficient_fields() {
        let plan = std::mem::MaybeUninit::<fullmag_fem_plan_desc>::zeroed();
        let plan = unsafe { plan.assume_init() };
        assert!(plan.ms_element_field.is_null());
        assert_eq!(plan.ms_element_field_len, 0);
        assert!(plan.a_element_field.is_null());
        assert_eq!(plan.a_element_field_len, 0);
    }

    /// Verify native solver policy ABI carries the Hypre print level knob.
    #[test]
    fn solver_config_abi_has_print_level_field() {
        let config = std::mem::MaybeUninit::<fullmag_fem_solver_config>::zeroed();
        let config = unsafe { config.assume_init() };
        assert_eq!(config.has_absolute_tolerance, 0);
        assert_eq!(config.absolute_tolerance, 0.0);
        assert_eq!(config.print_level, 0);
    }

    /// Verify mesh desc carries periodic node-pair metadata for native FEM PBC gates.
    #[test]
    fn mesh_desc_has_periodic_node_pair_fields() {
        let mesh = std::mem::MaybeUninit::<fullmag_fem_mesh_desc>::zeroed();
        let mesh = unsafe { mesh.assume_init() };
        assert!(mesh.periodic_node_pairs.is_null());
        assert_eq!(mesh.periodic_node_pairs_len, 0);
    }

    /// Verify mesh desc carries periodic boundary pair marker fields for native demag PBC.
    #[test]
    fn mesh_desc_has_periodic_boundary_pair_marker_fields() {
        let mesh = std::mem::MaybeUninit::<fullmag_fem_mesh_desc>::zeroed();
        let mesh = unsafe { mesh.assume_init() };
        assert!(mesh.periodic_boundary_pair_markers.is_null());
        assert_eq!(mesh.periodic_boundary_pair_markers_len, 0);
    }

    /// Verify transfer-audit ABI fields required by the ALL IN GPU FEM rollout.
    #[test]
    fn transfer_audit_abi_has_hot_loop_fields() {
        let audit = std::mem::MaybeUninit::<fullmag_fem_transfer_audit>::zeroed();
        let audit = unsafe { audit.assume_init() };
        assert_eq!(audit.hot_loop_h2d_bytes, 0);
        assert_eq!(audit.hot_loop_d2h_bytes, 0);
        assert_eq!(audit.hot_loop_host_read_count, 0);
        assert_eq!(audit.hot_loop_host_write_count, 0);
        assert_eq!(audit.hot_loop_host_sync_count, 0);
        assert_eq!(audit.hot_loop_exchange_h2d_bytes, 0);
        assert_eq!(audit.hot_loop_exchange_d2h_bytes, 0);
        assert_eq!(audit.hot_loop_exchange_host_sync_count, 0);
        assert_eq!(audit.hot_loop_compute_h2d_bytes, 0);
        assert_eq!(audit.hot_loop_compute_d2h_bytes, 0);
        assert_eq!(audit.hot_loop_compute_host_sync_count, 0);
        assert_eq!(audit.hot_loop_control_scalar_d2h_bytes, 0);
        assert_eq!(audit.hot_loop_control_scalar_host_sync_count, 0);
    }

    /// Verify availability ABI separates build-time and hot-path GPU capabilities.
    #[test]
    fn availability_abi_has_split_fem_gpu_capability_fields() {
        let info = std::mem::MaybeUninit::<fullmag_fem_availability_info>::zeroed();
        let info = unsafe { info.assume_init() };
        assert_eq!(info.native_fem_cpu_available, 0);
        assert_eq!(info.native_fem_gpu_available, 0);
        assert_eq!(info.native_fem_gpu_full_demag_available, 0);
        assert_eq!(info.mfem_cuda_available, 0);
        assert_eq!(info.hypre_gpu_available, 0);
        assert_eq!(info.libceed_used_hot_path, 0);
        assert_eq!(info.gpu_memory_free_bytes, 0);
        assert_eq!(info.gpu_memory_total_bytes, 0);
    }

    #[test]
    fn frequency_domain_availability_abi_has_status_and_capability_fields() {
        let request = fullmag_fem_frequency_domain_availability_request {
            study_kind:
                fullmag_fem_frequency_domain_study_kind::FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_RESPONSE,
            requires_driven_solver: 0,
            requires_modal_solver: 0,
            requires_static_periodic_boundary: 0,
            requires_floquet_boundary: 0,
            requires_nonzero_k_dynamic_demag: 0,
            requires_gpu: 0,
            strict_device: 0,
            has_floquet_k_vector: 0,
            floquet_k_vector_rad_per_m: [0.0; 3],
            phase_convention:
                fullmag_fem_frequency_domain_phase_convention::FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T,
        };
        assert_eq!(
            request.study_kind,
            fullmag_fem_frequency_domain_study_kind::FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_RESPONSE
        );
        assert_eq!(request.requires_driven_solver, 0);
        assert_eq!(request.requires_modal_solver, 0);
        assert_eq!(request.requires_static_periodic_boundary, 0);
        assert_eq!(request.requires_floquet_boundary, 0);
        assert_eq!(request.requires_nonzero_k_dynamic_demag, 0);
        assert_eq!(request.requires_gpu, 0);
        assert_eq!(request.strict_device, 0);
        assert_eq!(request.has_floquet_k_vector, 0);
        assert_eq!(request.floquet_k_vector_rad_per_m, [0.0; 3]);
        assert_eq!(
            request.phase_convention,
            fullmag_fem_frequency_domain_phase_convention::FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T
        );

        let info =
            std::mem::MaybeUninit::<fullmag_fem_frequency_domain_availability_info>::zeroed();
        let info = unsafe { info.assume_init() };
        assert_eq!(
            info.status,
            fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK
        );
        assert_eq!(info.driven_response_available, 0);
        assert_eq!(info.modal_solver_available, 0);
        assert_eq!(info.static_periodic_response_available, 0);
        assert_eq!(info.floquet_modal_available, 0);
        assert_eq!(info.floquet_response_available, 0);
        assert_eq!(info.dynamic_demag_k_available, 0);
        assert_eq!(info.gpu_available, 0);
        assert_eq!(info.status_name[0], 0);
        assert_eq!(info.study_kind_name[0], 0);
        assert_eq!(info.reason[0], 0);
        assert_eq!(info.diagnostics_json[0], 0);
    }

    #[test]
    fn frequency_domain_status_abi_discriminants_are_stable() {
        assert_eq!(
            fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK as i32,
            0
        );
        assert_eq!(
            fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE
                as i32,
            1
        );
        assert_eq!(
            fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR
                as i32,
            2
        );
        assert_eq!(
            fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR
                as i32,
            3
        );
        assert_eq!(
            fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_SOLVE_ERROR
                as i32,
            4
        );
        assert_eq!(
            fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_ARTIFACT_ERROR
                as i32,
            5
        );
        assert_eq!(
            fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_INTERRUPTED
                as i32,
            6
        );
    }

    #[test]
    fn frequency_domain_phase_convention_abi_discriminants_are_stable() {
        assert_eq!(
            fullmag_fem_frequency_domain_phase_convention::FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T
                as i32,
            0
        );
        assert_eq!(
            fullmag_fem_frequency_domain_phase_convention::FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T
                as i32,
            1
        );
    }

    #[test]
    fn frequency_domain_drive_kind_abi_discriminants_are_stable() {
        assert_eq!(
            fullmag_fem_frequency_domain_drive_kind::FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_UNSPECIFIED
                as i32,
            0
        );
        assert_eq!(
            fullmag_fem_frequency_domain_drive_kind::FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_DYNAMIC_FIELD_PHASOR_A_PER_M
                as i32,
            1
        );
        assert_eq!(
            fullmag_fem_frequency_domain_drive_kind::FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_TANGENT_RHS
                as i32,
            2
        );
    }

    #[test]
    fn frequency_domain_runtime_abi_layout_matches_rust_bindings() {
        let mut legacy_layout = fullmag_fem_frequency_domain_abi_layout::default();
        assert_eq!(
            unsafe { fullmag_fem_get_frequency_domain_abi_layout(&mut legacy_layout) },
            0
        );
        let mut layout = fullmag_fem_frequency_domain_modal_abi_layout_v2::default();
        layout.struct_size = std::mem::size_of_val(&layout) as u64;
        assert_eq!(
            unsafe { fullmag_fem_get_frequency_domain_modal_abi_layout_v2(&mut layout) },
            0
        );

        type AvailabilityRequest = fullmag_fem_frequency_domain_availability_request;
        type AvailabilityInfo = fullmag_fem_frequency_domain_availability_info;
        type DependencyInfo = fullmag_fem_frequency_domain_dependency_info;
        type SweepProgress = fullmag_fem_frequency_domain_sweep_progress;
        type Progress = fullmag_fem_frequency_domain_progress;
        type ExchangeEdge = fullmag_fem_frequency_domain_exchange_edge;
        type PeriodicNodePair = fullmag_fem_frequency_domain_periodic_node_pair;
        type FloquetPeriodicPair = fullmag_fem_frequency_domain_floquet_periodic_pair;
        type DmiElement = fullmag_fem_frequency_domain_dmi_element;
        type DrivenRequest = fullmag_fem_frequency_domain_driven_response_request;
        type SolveResult = fullmag_fem_frequency_domain_solve_result;
        type ModalOperatorRequest = FullmagFemLinearizedOperatorRequest;
        type ModalRequest = FullmagFemModalEigenRequest;
        type ModalPayload = FullmagFemModalSharedDomainPayload;
        type ModalResult = FullmagFemFrequencyDomainResult;
        type ModalCsr = FullmagFemCsrMatrixView;
        let modal_v17_payload_size =
            std::mem::offset_of!(ModalPayload, linearization_descriptor) as u64;

        assert_eq!(legacy_layout.modal_abi_schema, 1);
        assert_eq!(
            legacy_layout.modal_abi_version,
            FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION as u64
        );
        assert_eq!(
            legacy_layout.modal_eigen_request_size,
            std::mem::size_of::<ModalRequest>() as u64
        );
        assert_eq!(
            legacy_layout.modal_shared_domain_payload_size,
            modal_v17_payload_size
        );
        assert_eq!(
            legacy_layout.modal_frequency_domain_result_size,
            std::mem::size_of::<ModalResult>() as u64
        );
        assert_eq!(
            legacy_layout.modal_csr_matrix_view_size,
            std::mem::size_of::<ModalCsr>() as u64
        );
        assert_eq!(
            legacy_layout.modal_eigen_request_struct_size_offset,
            std::mem::offset_of!(ModalRequest, struct_size) as u64
        );
        assert_eq!(
            legacy_layout.modal_eigen_request_shared_domain_payload_offset,
            std::mem::offset_of!(ModalRequest, shared_domain_payload) as u64
        );
        assert_eq!(
            legacy_layout.modal_shared_domain_payload_struct_size_offset,
            std::mem::offset_of!(ModalPayload, struct_size) as u64
        );
        assert_eq!(
            legacy_layout.modal_shared_domain_payload_mesh_certificate_digest_offset,
            std::mem::offset_of!(ModalPayload, mesh_certificate_digest) as u64
        );
        assert_eq!(
            legacy_layout.modal_shared_domain_payload_map_binding_digest_offset,
            std::mem::offset_of!(ModalPayload, mesh_certificate_map_binding_digest) as u64
        );
        assert_eq!(
            legacy_layout.modal_shared_domain_payload_bias_field_sample_id_offset,
            std::mem::offset_of!(ModalPayload, bias_field_sample_id) as u64
        );
        assert_eq!(
            legacy_layout.modal_frequency_domain_result_struct_size_offset,
            std::mem::offset_of!(ModalResult, struct_size) as u64
        );
        assert_eq!(
            legacy_layout.modal_frequency_domain_result_resolved_engine_id_offset,
            std::mem::offset_of!(ModalResult, resolved_engine_id) as u64
        );
        assert_eq!(
            legacy_layout.modal_csr_matrix_view_values_len_offset,
            std::mem::offset_of!(ModalCsr, values_len) as u64
        );

        assert_eq!(layout.modal_abi_schema, 2);
        assert_eq!(
            layout.modal_eigen_request_size,
            std::mem::size_of::<ModalRequest>() as u64
        );
        assert_eq!(
            layout.modal_linearized_operator_request_size,
            std::mem::size_of::<ModalOperatorRequest>() as u64
        );
        assert_eq!(
            layout.modal_shared_domain_payload_size,
            modal_v17_payload_size
        );
        assert_eq!(
            layout.modal_frequency_domain_result_size,
            std::mem::size_of::<ModalResult>() as u64
        );
        assert_eq!(
            layout.modal_csr_matrix_view_size,
            std::mem::size_of::<ModalCsr>() as u64
        );
        assert_eq!(
            legacy_layout.modal_eigen_request_size,
            layout.modal_eigen_request_size
        );
        assert_eq!(
            legacy_layout.modal_shared_domain_payload_size,
            layout.modal_shared_domain_payload_size
        );
        assert_eq!(
            legacy_layout.modal_frequency_domain_result_size,
            layout.modal_frequency_domain_result_size
        );
        assert_eq!(
            legacy_layout.modal_csr_matrix_view_size,
            layout.modal_csr_matrix_view_size
        );
        let modal_operator_request_offsets = [
            std::mem::offset_of!(ModalOperatorRequest, abi_version),
            std::mem::offset_of!(ModalOperatorRequest, mesh_asset_id),
            std::mem::offset_of!(ModalOperatorRequest, equilibrium_source_kind),
            std::mem::offset_of!(ModalOperatorRequest, gamma_rad_s_T),
            std::mem::offset_of!(ModalOperatorRequest, mu0_T_m_A),
            std::mem::offset_of!(ModalOperatorRequest, alpha),
            std::mem::offset_of!(ModalOperatorRequest, include_exchange),
            std::mem::offset_of!(ModalOperatorRequest, include_demag),
            std::mem::offset_of!(ModalOperatorRequest, demag_realization),
            std::mem::offset_of!(ModalOperatorRequest, damping_policy),
            std::mem::offset_of!(ModalOperatorRequest, spin_wave_bc_kind),
            std::mem::offset_of!(ModalOperatorRequest, k_vector_rad_m),
            std::mem::offset_of!(ModalOperatorRequest, k_vector_len),
            std::mem::offset_of!(ModalOperatorRequest, operator_diagnostics_json),
        ];
        let modal_request_offsets = [
            std::mem::offset_of!(ModalRequest, abi_version),
            std::mem::offset_of!(ModalRequest, operator_request),
            std::mem::offset_of!(ModalRequest, requested_mode_count),
            std::mem::offset_of!(ModalRequest, target_kind),
            std::mem::offset_of!(ModalRequest, target_frequency_hz),
            std::mem::offset_of!(ModalRequest, frequency_min_hz),
            std::mem::offset_of!(ModalRequest, frequency_max_hz),
            std::mem::offset_of!(ModalRequest, residual_tolerance),
            std::mem::offset_of!(ModalRequest, max_outer_iterations),
            std::mem::offset_of!(ModalRequest, max_linear_iterations),
            std::mem::offset_of!(ModalRequest, output_directory),
            std::mem::offset_of!(ModalRequest, write_partial_artifacts),
            std::mem::offset_of!(ModalRequest, completeness_policy),
            std::mem::offset_of!(ModalRequest, eigensolver_family),
            std::mem::offset_of!(ModalRequest, spectral_transform_kind),
            std::mem::offset_of!(ModalRequest, cancel_user_data),
            std::mem::offset_of!(ModalRequest, cancel_requested),
            std::mem::offset_of!(ModalRequest, progress_user_data),
            std::mem::offset_of!(ModalRequest, progress_callback),
            std::mem::offset_of!(ModalRequest, tiny_validation_enabled),
            std::mem::offset_of!(ModalRequest, tiny_validation_tangent_dof_count),
            std::mem::offset_of!(ModalRequest, tiny_validation_stiffness_matrix_row_major),
            std::mem::offset_of!(ModalRequest, tiny_validation_mass_matrix_row_major),
            std::mem::offset_of!(ModalRequest, tiny_validation_stiffness_diagonal),
            std::mem::offset_of!(ModalRequest, tiny_validation_mass_diagonal),
            std::mem::offset_of!(ModalRequest, mfem_operator_enabled),
            std::mem::offset_of!(ModalRequest, mfem_tangent_dof_count),
            std::mem::offset_of!(ModalRequest, mfem_stiffness_matrix_row_major),
            std::mem::offset_of!(ModalRequest, mfem_gyrotropic_matrix_row_major),
            std::mem::offset_of!(ModalRequest, mfem_mass_matrix_row_major),
            std::mem::offset_of!(ModalRequest, mfem_linearized_pencil_dependency_digest),
            std::mem::offset_of!(ModalRequest, mfem_linearized_pencil_gamma0_m_per_a_s),
            std::mem::offset_of!(ModalRequest, mfem_sparse_operator_enabled),
            std::mem::offset_of!(ModalRequest, mfem_sparse_stiffness_csr),
            std::mem::offset_of!(ModalRequest, mfem_sparse_gyrotropic_csr),
            std::mem::offset_of!(ModalRequest, mfem_sparse_mass_csr),
            std::mem::offset_of!(ModalRequest, has_floquet_k_vector),
            std::mem::offset_of!(ModalRequest, floquet_k_vector_rad_per_m),
            std::mem::offset_of!(ModalRequest, phase_convention),
            std::mem::offset_of!(ModalRequest, mfem_floquet_periodic_pairs),
            std::mem::offset_of!(ModalRequest, mfem_floquet_periodic_pair_count),
            std::mem::offset_of!(ModalRequest, poisson_airbox_block_enabled),
            std::mem::offset_of!(ModalRequest, poisson_airbox_q_dof_count),
            std::mem::offset_of!(ModalRequest, poisson_airbox_phi_dof_count),
            std::mem::offset_of!(ModalRequest, poisson_airbox_a_qq_csr),
            std::mem::offset_of!(ModalRequest, poisson_airbox_a_qphi_csr),
            std::mem::offset_of!(ModalRequest, poisson_airbox_a_phiq_csr),
            std::mem::offset_of!(ModalRequest, poisson_airbox_a_phiphi_csr),
            std::mem::offset_of!(ModalRequest, poisson_airbox_b_qq_csr),
            std::mem::offset_of!(ModalRequest, poisson_airbox_phi_mean_weights),
            std::mem::offset_of!(ModalRequest, poisson_airbox_phi_mean_weights_count),
            std::mem::offset_of!(ModalRequest, poisson_airbox_target_frequency_hz),
            std::mem::offset_of!(ModalRequest, poisson_airbox_expected_reference_frequency_hz),
            std::mem::offset_of!(
                ModalRequest,
                poisson_airbox_periodic_mesh_certificate_schema
            ),
            std::mem::offset_of!(ModalRequest, poisson_airbox_magnetic_pair_count),
            std::mem::offset_of!(ModalRequest, poisson_airbox_airbox_pair_count),
            std::mem::offset_of!(ModalRequest, poisson_airbox_shift_invert_action_enabled),
            std::mem::offset_of!(ModalRequest, poisson_airbox_shift_invert_action_device),
            std::mem::offset_of!(ModalRequest, poisson_airbox_shift_sigma_real),
            std::mem::offset_of!(ModalRequest, poisson_airbox_shift_sigma_imag),
            std::mem::offset_of!(ModalRequest, poisson_airbox_shift_action_vector_real),
            std::mem::offset_of!(ModalRequest, poisson_airbox_shift_action_vector_imag),
            std::mem::offset_of!(ModalRequest, poisson_airbox_shift_action_vector_count),
            std::mem::offset_of!(ModalRequest, poisson_airbox_outer_boundary_kind),
            std::mem::offset_of!(ModalRequest, poisson_airbox_robin_beta),
            std::mem::offset_of!(ModalRequest, poisson_airbox_gauge_policy),
            std::mem::offset_of!(ModalRequest, poisson_airbox_gauge_reason),
            std::mem::offset_of!(ModalRequest, poisson_airbox_assembly_kind),
            std::mem::offset_of!(ModalRequest, dynamic_demag_k_tangent_matrix_row_major),
            std::mem::offset_of!(ModalRequest, dynamic_demag_k_tangent_matrix_value_count),
            std::mem::offset_of!(ModalRequest, struct_size),
            std::mem::offset_of!(ModalRequest, execution_target),
            std::mem::offset_of!(ModalRequest, scalar_representation),
            std::mem::offset_of!(ModalRequest, result_field_representation),
            std::mem::offset_of!(ModalRequest, reserved_modal_contract_flags),
            std::mem::offset_of!(ModalRequest, shared_domain_payload),
            std::mem::offset_of!(ModalRequest, mesh_generation_identity),
            std::mem::offset_of!(ModalRequest, canonical_preimage_sha256),
        ];
        let modal_payload_offsets = [
            std::mem::offset_of!(ModalPayload, abi_version),
            std::mem::offset_of!(ModalPayload, struct_size),
            std::mem::offset_of!(ModalPayload, mesh),
            std::mem::offset_of!(ModalPayload, equilibrium_m0_xyz),
            std::mem::offset_of!(ModalPayload, equilibrium_m0_xyz_count),
            std::mem::offset_of!(ModalPayload, saturation_magnetisation_a_per_m),
            std::mem::offset_of!(ModalPayload, saturation_magnetisation_count),
            std::mem::offset_of!(ModalPayload, uniform_saturation_magnetisation_a_per_m),
            std::mem::offset_of!(ModalPayload, gamma0_m_per_a_s),
            std::mem::offset_of!(ModalPayload, magnetic_a_qq_csr),
            std::mem::offset_of!(ModalPayload, scalar_reduced_node),
            std::mem::offset_of!(ModalPayload, scalar_reduced_node_count),
            std::mem::offset_of!(ModalPayload, magnetic_reduced_node),
            std::mem::offset_of!(ModalPayload, magnetic_reduced_node_count),
            std::mem::offset_of!(ModalPayload, magnetic_pair_count),
            std::mem::offset_of!(ModalPayload, airbox_pair_count),
            std::mem::offset_of!(ModalPayload, boundary_kind),
            std::mem::offset_of!(ModalPayload, robin_beta),
            std::mem::offset_of!(ModalPayload, boundary_marker),
            std::mem::offset_of!(ModalPayload, equilibrium_digest),
            std::mem::offset_of!(ModalPayload, mesh_certificate_digest),
            std::mem::offset_of!(ModalPayload, mesh_certificate_schema),
            std::mem::offset_of!(ModalPayload, linearization_state_digest),
            std::mem::offset_of!(ModalPayload, linearization_m0_xyz),
            std::mem::offset_of!(ModalPayload, linearization_m0_xyz_count),
            std::mem::offset_of!(ModalPayload, linearization_h_eff0_xyz),
            std::mem::offset_of!(ModalPayload, linearization_h_eff0_xyz_count),
            std::mem::offset_of!(ModalPayload, linearization_h_demag0_xyz),
            std::mem::offset_of!(ModalPayload, linearization_h_demag0_xyz_count),
            std::mem::offset_of!(ModalPayload, linearization_phi0),
            std::mem::offset_of!(ModalPayload, linearization_phi0_count),
            std::mem::offset_of!(ModalPayload, equilibrium_id),
            std::mem::offset_of!(ModalPayload, mesh_snapshot_id),
            std::mem::offset_of!(ModalPayload, material_snapshot_id),
            std::mem::offset_of!(ModalPayload, physics_snapshot_id),
            std::mem::offset_of!(ModalPayload, boundary_snapshot_id),
            std::mem::offset_of!(ModalPayload, producer_run_id),
            std::mem::offset_of!(ModalPayload, equilibrium_content_sha256),
            std::mem::offset_of!(ModalPayload, demag_model),
            std::mem::offset_of!(ModalPayload, m0_norm_tolerance),
            std::mem::offset_of!(ModalPayload, equilibrium_torque_relative_tolerance),
            std::mem::offset_of!(ModalPayload, mesh_certificate_map_binding_digest),
            std::mem::offset_of!(ModalPayload, boundary_gauge_digest),
            std::mem::offset_of!(ModalPayload, bias_field_sample_index),
            std::mem::offset_of!(ModalPayload, bias_field_sample_id),
            std::mem::offset_of!(ModalPayload, bias_field_sample_signature),
            std::mem::offset_of!(ModalPayload, magnetic_part_identity),
            std::mem::offset_of!(ModalPayload, airbox_part_identity),
            std::mem::offset_of!(ModalPayload, mesh_generation_identity),
            std::mem::offset_of!(ModalPayload, canonical_preimage),
            std::mem::offset_of!(ModalPayload, canonical_preimage_len),
            std::mem::offset_of!(ModalPayload, canonical_preimage_sha256),
            std::mem::offset_of!(ModalPayload, magnetic_class_digest_sha256),
            std::mem::offset_of!(ModalPayload, scalar_class_digest_sha256),
            std::mem::offset_of!(ModalPayload, certificate_binding_status),
            std::mem::offset_of!(ModalPayload, certificate_binding_reason),
            std::mem::offset_of!(ModalPayload, certificate_binding_v6),
        ];
        let modal_result_offsets = [
            std::mem::offset_of!(ModalResult, abi_version),
            std::mem::offset_of!(ModalResult, status),
            std::mem::offset_of!(ModalResult, error_message),
            std::mem::offset_of!(ModalResult, diagnostics_json),
            std::mem::offset_of!(ModalResult, result_json),
            std::mem::offset_of!(ModalResult, artifact_manifest_path),
            std::mem::offset_of!(ModalResult, mode_count),
            std::mem::offset_of!(ModalResult, q_dof_count),
            std::mem::offset_of!(ModalResult, phi_dof_count),
            std::mem::offset_of!(ModalResult, mode_lambda_count),
            std::mem::offset_of!(ModalResult, mode_q_complex_count),
            std::mem::offset_of!(ModalResult, mode_phi_complex_count),
            std::mem::offset_of!(ModalResult, mode_delta_m_xyz_complex_count),
            std::mem::offset_of!(ModalResult, mode_residual_count),
            std::mem::offset_of!(ModalResult, mode_cluster_id_count),
            std::mem::offset_of!(ModalResult, mode_lambda),
            std::mem::offset_of!(ModalResult, mode_q_complex),
            std::mem::offset_of!(ModalResult, mode_phi_complex),
            std::mem::offset_of!(ModalResult, mode_delta_m_xyz_complex),
            std::mem::offset_of!(ModalResult, mode_residuals),
            std::mem::offset_of!(ModalResult, mode_cluster_ids),
            std::mem::offset_of!(ModalResult, resolved_execution_target),
            std::mem::offset_of!(ModalResult, resolved_scalar_representation),
            std::mem::offset_of!(ModalResult, resolved_spectral_transform_kind),
            std::mem::offset_of!(ModalResult, result_flags),
            std::mem::offset_of!(ModalResult, struct_size),
            std::mem::offset_of!(ModalResult, resolved_fallback_state),
            std::mem::offset_of!(ModalResult, resolved_engine_id),
            std::mem::offset_of!(ModalResult, resolved_fallback_reason),
            std::mem::offset_of!(ModalResult, resolved_canonical_preimage_sha256),
            std::mem::offset_of!(ModalResult, resolved_certificate_binding_status),
            std::mem::offset_of!(ModalResult, resolved_certificate_binding_reason),
        ];
        let modal_csr_offsets = [
            std::mem::offset_of!(ModalCsr, row_count),
            std::mem::offset_of!(ModalCsr, column_count),
            std::mem::offset_of!(ModalCsr, row_offsets),
            std::mem::offset_of!(ModalCsr, row_offsets_len),
            std::mem::offset_of!(ModalCsr, column_indices),
            std::mem::offset_of!(ModalCsr, column_indices_len),
            std::mem::offset_of!(ModalCsr, values),
            std::mem::offset_of!(ModalCsr, values_len),
        ];
        let offsets_match = |actual: &[u64], expected: &[usize]| {
            actual.len() == expected.len()
                && actual
                    .iter()
                    .zip(expected.iter())
                    .all(|(actual, expected)| *actual == *expected as u64)
        };
        assert_eq!(
            layout.modal_eigen_request_field_count as usize,
            modal_request_offsets.len()
        );
        assert!(offsets_match(
            &layout.modal_eigen_request_field_offsets[..modal_request_offsets.len()],
            &modal_request_offsets
        ));
        assert!(
            layout.modal_eigen_request_field_offsets[modal_request_offsets.len()..]
                .iter()
                .all(|offset| *offset == 0)
        );
        assert_eq!(
            layout.modal_linearized_operator_request_field_count as usize,
            modal_operator_request_offsets.len()
        );
        assert!(offsets_match(
            &layout.modal_linearized_operator_request_field_offsets
                [..modal_operator_request_offsets.len()],
            &modal_operator_request_offsets
        ));
        assert!(layout.modal_linearized_operator_request_field_offsets
            [modal_operator_request_offsets.len()..]
            .iter()
            .all(|offset| *offset == 0));
        assert_eq!(
            layout.modal_shared_domain_payload_field_count as usize,
            modal_payload_offsets.len()
        );
        assert!(offsets_match(
            &layout.modal_shared_domain_payload_field_offsets[..modal_payload_offsets.len()],
            &modal_payload_offsets
        ));
        assert!(
            layout.modal_shared_domain_payload_field_offsets[modal_payload_offsets.len()..]
                .iter()
                .all(|offset| *offset == 0)
        );
        assert_eq!(
            layout.modal_frequency_domain_result_field_count as usize,
            modal_result_offsets.len()
        );
        assert!(offsets_match(
            &layout.modal_frequency_domain_result_field_offsets[..modal_result_offsets.len()],
            &modal_result_offsets
        ));
        assert!(
            layout.modal_frequency_domain_result_field_offsets[modal_result_offsets.len()..]
                .iter()
                .all(|offset| *offset == 0)
        );
        assert_eq!(
            layout.modal_csr_matrix_view_field_count as usize,
            modal_csr_offsets.len()
        );
        assert!(offsets_match(
            &layout.modal_csr_matrix_view_field_offsets[..modal_csr_offsets.len()],
            &modal_csr_offsets
        ));
        assert!(
            layout.modal_csr_matrix_view_field_offsets[modal_csr_offsets.len()..]
                .iter()
                .all(|offset| *offset == 0)
        );

        let layout = legacy_layout;
        {
            assert_eq!(
                layout.availability_request_size,
                std::mem::size_of::<AvailabilityRequest>() as u64
            );
            assert_eq!(
                layout.availability_request_phase_convention_offset,
                std::mem::offset_of!(AvailabilityRequest, phase_convention) as u64
            );
            assert_eq!(
                layout.availability_info_size,
                std::mem::size_of::<AvailabilityInfo>() as u64
            );
            assert_eq!(
                layout.availability_info_diagnostics_json_offset,
                std::mem::offset_of!(AvailabilityInfo, diagnostics_json) as u64
            );
            assert_eq!(
                layout.dependency_info_size,
                std::mem::size_of::<DependencyInfo>() as u64
            );
            assert_eq!(
                layout.dependency_info_modal_eigen_native_cpu_slepc_available_offset,
                std::mem::offset_of!(DependencyInfo, modal_eigen_native_cpu_slepc_available) as u64
            );
            assert_eq!(
                layout.dependency_info_diagnostics_json_offset,
                std::mem::offset_of!(DependencyInfo, diagnostics_json) as u64
            );
            assert_eq!(
                layout.sweep_progress_size,
                std::mem::size_of::<SweepProgress>() as u64
            );
            assert_eq!(
                layout.sweep_progress_progress_json_offset,
                std::mem::offset_of!(SweepProgress, progress_json) as u64
            );
            assert_eq!(layout.progress_size, std::mem::size_of::<Progress>() as u64);
            assert_eq!(
                layout.progress_converged_offset,
                std::mem::offset_of!(Progress, converged) as u64
            );
            assert_eq!(
                layout.exchange_edge_size,
                std::mem::size_of::<ExchangeEdge>() as u64
            );
            assert_eq!(
                layout.exchange_edge_stiffness_offset,
                std::mem::offset_of!(ExchangeEdge, stiffness) as u64
            );
            assert_eq!(
                layout.periodic_node_pair_size,
                std::mem::size_of::<PeriodicNodePair>() as u64
            );
            assert_eq!(
                layout.periodic_node_pair_node_b_offset,
                std::mem::offset_of!(PeriodicNodePair, node_b) as u64
            );
            assert_eq!(
                layout.floquet_periodic_pair_size,
                std::mem::size_of::<FloquetPeriodicPair>() as u64
            );
            assert_eq!(
                layout.floquet_periodic_pair_phase_rad_offset,
                std::mem::offset_of!(FloquetPeriodicPair, phase_rad) as u64
            );
            assert_eq!(
                layout.dmi_element_size,
                std::mem::size_of::<DmiElement>() as u64
            );
            assert_eq!(
                layout.dmi_element_normal_offset,
                std::mem::offset_of!(DmiElement, normal) as u64
            );
            assert_eq!(
                layout.driven_response_request_size,
                std::mem::size_of::<DrivenRequest>() as u64
            );
            assert_eq!(
                layout.driven_response_request_requested_execution_lane_offset,
                std::mem::offset_of!(DrivenRequest, requested_execution_lane) as u64
            );
            assert_eq!(
                layout.driven_response_request_progress_callback_offset,
                std::mem::offset_of!(DrivenRequest, progress_callback) as u64
            );
            assert_eq!(
                layout.driven_response_request_tiny_validation_drive_imag_offset,
                std::mem::offset_of!(DrivenRequest, tiny_validation_drive_imag) as u64
            );
            assert_eq!(
                layout.driven_response_request_phase_convention_offset,
                std::mem::offset_of!(DrivenRequest, phase_convention) as u64
            );
            assert_eq!(
                layout.driven_response_request_drive_kind_offset,
                std::mem::offset_of!(DrivenRequest, drive_kind) as u64
            );
            assert_eq!(
                layout.driven_response_request_require_nonzero_rhs_offset,
                std::mem::offset_of!(DrivenRequest, require_nonzero_rhs) as u64
            );
            assert_eq!(
                layout.driven_response_request_mfem_floquet_periodic_pair_count_offset,
                std::mem::offset_of!(DrivenRequest, mfem_floquet_periodic_pair_count) as u64
            );
            assert_eq!(
            layout.driven_response_request_periodic_airbox_magnetostatic_periodic_node_pairs_offset,
            std::mem::offset_of!(
                DrivenRequest,
                periodic_airbox_magnetostatic_periodic_node_pairs
            ) as u64
        );
            assert_eq!(
                layout.driven_response_request_periodic_airbox_coupled_block_enabled_offset,
                std::mem::offset_of!(DrivenRequest, periodic_airbox_coupled_block_enabled) as u64
            );
            assert_eq!(
                layout.driven_response_request_periodic_airbox_coupled_block_apply_stiffness_offset,
                std::mem::offset_of!(DrivenRequest, periodic_airbox_coupled_block_apply_stiffness)
                    as u64
            );
            assert_eq!(
            layout
                .driven_response_request_periodic_airbox_coupled_block_apply_complex_stiffness_offset,
            std::mem::offset_of!(
                DrivenRequest,
                periodic_airbox_coupled_block_apply_complex_stiffness
            ) as u64
        );
            assert_eq!(
            layout.driven_response_request_periodic_airbox_coupled_block_operator_user_data_offset,
            std::mem::offset_of!(
                DrivenRequest,
                periodic_airbox_coupled_block_operator_user_data
            ) as u64
        );
            assert_eq!(
                layout.driven_response_request_mfem_apply_demag_tangent_offset,
                std::mem::offset_of!(DrivenRequest, mfem_apply_demag_tangent) as u64
            );
            assert_eq!(
                layout.driven_response_request_mfem_demag_tangent_user_data_offset,
                std::mem::offset_of!(DrivenRequest, mfem_demag_tangent_user_data) as u64
            );
            assert_eq!(
                layout.driven_response_request_mfem_demag_tangent_matrix_row_major_offset,
                std::mem::offset_of!(DrivenRequest, mfem_demag_tangent_matrix_row_major) as u64
            );
            assert_eq!(
                layout.driven_response_request_solver_relative_tolerance_offset,
                std::mem::offset_of!(DrivenRequest, solver_relative_tolerance) as u64
            );
            assert_eq!(
                layout.driven_response_request_solver_absolute_tolerance_offset,
                std::mem::offset_of!(DrivenRequest, solver_absolute_tolerance) as u64
            );
            assert_eq!(
                layout.driven_response_request_solver_max_iterations_offset,
                std::mem::offset_of!(DrivenRequest, solver_max_iterations) as u64
            );
            assert_eq!(
                layout.driven_response_request_solver_restart_iterations_offset,
                std::mem::offset_of!(DrivenRequest, solver_restart_iterations) as u64
            );
            assert_eq!(
                layout.driven_response_request_solver_progress_interval_iterations_offset,
                std::mem::offset_of!(DrivenRequest, solver_progress_interval_iterations) as u64
            );
            assert_eq!(
                layout.driven_response_request_tiny_validation_drive_real_value_count_offset,
                std::mem::offset_of!(DrivenRequest, tiny_validation_drive_real_value_count) as u64
            );
            assert_eq!(
                layout.driven_response_request_mfem_equilibrium_m_value_count_offset,
                std::mem::offset_of!(DrivenRequest, mfem_equilibrium_m_value_count) as u64
            );
            assert_eq!(
                layout.driven_response_request_mfem_drive_real_value_count_offset,
                std::mem::offset_of!(DrivenRequest, mfem_drive_real_value_count) as u64
            );
            assert_eq!(
            layout
                .driven_response_request_periodic_airbox_coupled_block_drive_real_value_count_offset,
            std::mem::offset_of!(
                DrivenRequest,
                periodic_airbox_coupled_block_drive_real_value_count
            ) as u64
        );
            assert_eq!(
                layout.solve_result_size,
                std::mem::size_of::<SolveResult>() as u64
            );
            assert_eq!(
                layout.solve_result_artifact_manifest_path_offset,
                std::mem::offset_of!(SolveResult, artifact_manifest_path) as u64
            );
        }
    }

    #[test]
    fn frequency_domain_modal_abi_layout_v2_preserves_v1_and_publishes_manifest() {
        let mut legacy = fullmag_fem_frequency_domain_abi_layout::default();
        assert_eq!(
            unsafe { fullmag_fem_get_frequency_domain_abi_layout(&mut legacy) },
            0
        );
        assert_eq!(
            legacy.solve_result_size,
            std::mem::size_of::<fullmag_fem_frequency_domain_solve_result>() as u64
        );
        let mut modal = fullmag_fem_frequency_domain_modal_abi_layout_v2::default();
        modal.struct_size = std::mem::size_of_val(&modal) as u64;
        assert_eq!(
            unsafe { fullmag_fem_get_frequency_domain_modal_abi_layout_v2(&mut modal) },
            0
        );
        assert_eq!(modal.abi_version, 2);
        assert_eq!(modal.struct_size, std::mem::size_of_val(&modal) as u64);
        assert_eq!(modal.modal_abi_schema, 2);
        let modal_v17_payload_size =
            std::mem::offset_of!(FullmagFemModalSharedDomainPayload, linearization_descriptor)
                as u64;
        assert_eq!(
            modal.modal_shared_domain_payload_size,
            modal_v17_payload_size
        );
        assert_eq!(modal.modal_eigen_request_field_count, 78);
        assert_eq!(modal.modal_linearized_operator_request_field_count, 14);
        assert_eq!(modal.modal_shared_domain_payload_field_count, 57);
        assert_eq!(modal.modal_frequency_domain_result_field_count, 32);
        assert_eq!(modal.modal_csr_matrix_view_field_count, 8);
        assert_eq!(
            modal.modal_certificate_v6_relation_size,
            std::mem::size_of::<FullmagFemModalCertificateV6Relation>() as u64
        );
        assert_eq!(
            modal.modal_certificate_v6_region_role_size,
            std::mem::size_of::<FullmagFemModalCertificateV6RegionRole>() as u64
        );
        assert_eq!(
            modal.modal_certificate_v6_class_digest_size,
            std::mem::size_of::<FullmagFemModalCertificateV6ClassDigest>() as u64
        );
        assert_eq!(
            modal.modal_certificate_v6_view_size,
            std::mem::size_of::<FullmagFemModalCertificateV6View>() as u64
        );
        assert_eq!(
            modal.modal_certificate_v6_binding_request_size,
            std::mem::size_of::<FullmagFemModalCertificateV6BindingRequest>() as u64
        );
        assert_eq!(modal.modal_certificate_v6_relation_field_count, 4);
        assert_eq!(modal.modal_certificate_v6_region_role_field_count, 2);
        assert_eq!(modal.modal_certificate_v6_class_digest_field_count, 3);
        assert_eq!(modal.modal_certificate_v6_view_field_count, 18);
        assert_eq!(modal.modal_certificate_v6_binding_request_field_count, 5);
        let relation_offsets = [
            std::mem::offset_of!(FullmagFemModalCertificateV6Relation, source_node),
            std::mem::offset_of!(FullmagFemModalCertificateV6Relation, destination_node),
            std::mem::offset_of!(FullmagFemModalCertificateV6Relation, axis_mask),
            std::mem::offset_of!(FullmagFemModalCertificateV6Relation, kind),
        ];
        let region_role_offsets = [
            std::mem::offset_of!(FullmagFemModalCertificateV6RegionRole, region_id),
            std::mem::offset_of!(FullmagFemModalCertificateV6RegionRole, part_role),
        ];
        let class_digest_offsets = [
            std::mem::offset_of!(FullmagFemModalCertificateV6ClassDigest, canonical_class_id),
            std::mem::offset_of!(FullmagFemModalCertificateV6ClassDigest, member_count),
            std::mem::offset_of!(FullmagFemModalCertificateV6ClassDigest, sha256),
        ];
        let view_offsets = [
            std::mem::offset_of!(FullmagFemModalCertificateV6View, view_kind),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, part_role),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, part_identity),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, topology_fingerprint),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, node_count),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, region_ids),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, boundary_axis_masks),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, region_roles),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, region_role_count),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, generator_relations),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, generator_relation_count),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, closure_relations),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, closure_relation_count),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, require_complete_closure),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, expected_class_ids),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, expected_class_id_count),
            std::mem::offset_of!(FullmagFemModalCertificateV6View, expected_class_digests),
            std::mem::offset_of!(
                FullmagFemModalCertificateV6View,
                expected_class_digest_count
            ),
        ];
        let binding_request_offsets = [
            std::mem::offset_of!(FullmagFemModalCertificateV6BindingRequest, schema_version),
            std::mem::offset_of!(FullmagFemModalCertificateV6BindingRequest, mesh_magnetic),
            std::mem::offset_of!(FullmagFemModalCertificateV6BindingRequest, payload_magnetic),
            std::mem::offset_of!(FullmagFemModalCertificateV6BindingRequest, mesh_scalar),
            std::mem::offset_of!(FullmagFemModalCertificateV6BindingRequest, payload_scalar),
        ];
        assert_eq!(
            &modal.modal_certificate_v6_relation_field_offsets[..relation_offsets.len()],
            &relation_offsets.map(|offset| offset as u64)
        );
        assert_eq!(
            &modal.modal_certificate_v6_region_role_field_offsets[..region_role_offsets.len()],
            &region_role_offsets.map(|offset| offset as u64)
        );
        assert_eq!(
            &modal.modal_certificate_v6_class_digest_field_offsets[..class_digest_offsets.len()],
            &class_digest_offsets.map(|offset| offset as u64)
        );
        assert_eq!(
            &modal.modal_certificate_v6_view_field_offsets[..view_offsets.len()],
            &view_offsets.map(|offset| offset as u64)
        );
        assert_eq!(
            &modal.modal_certificate_v6_binding_request_field_offsets
                [..binding_request_offsets.len()],
            &binding_request_offsets.map(|offset| offset as u64)
        );
        assert!(modal.modal_certificate_v6_relation_field_offsets[4..]
            .iter()
            .all(|offset| *offset == 0));
        assert!(modal.modal_certificate_v6_region_role_field_offsets[2..]
            .iter()
            .all(|offset| *offset == 0));
        assert!(modal.modal_certificate_v6_class_digest_field_offsets[3..]
            .iter()
            .all(|offset| *offset == 0));
        assert!(modal.modal_certificate_v6_view_field_offsets[18..]
            .iter()
            .all(|offset| *offset == 0));
        assert!(
            modal.modal_certificate_v6_binding_request_field_offsets[5..]
                .iter()
                .all(|offset| *offset == 0)
        );
        assert_eq!(modal.modal_eigen_request_field_offsets[0], 0);
        assert_eq!(
            modal.modal_eigen_request_field_offsets[77],
            std::mem::offset_of!(FullmagFemModalEigenRequest, canonical_preimage_sha256) as u64
        );
        assert_eq!(
            modal.modal_shared_domain_payload_field_offsets[55],
            std::mem::offset_of!(
                FullmagFemModalSharedDomainPayload,
                certificate_binding_reason
            ) as u64
        );
        assert_eq!(
            modal.modal_shared_domain_payload_field_offsets[56],
            std::mem::offset_of!(FullmagFemModalSharedDomainPayload, certificate_binding_v6) as u64
        );
        assert!(modal.modal_shared_domain_payload_field_offsets[57..]
            .iter()
            .all(|offset| *offset == 0));
        assert_eq!(
            modal.modal_frequency_domain_result_field_offsets[31],
            std::mem::offset_of!(
                FullmagFemFrequencyDomainResult,
                resolved_certificate_binding_reason
            ) as u64
        );
    }

    #[test]
    fn frequency_domain_modal_abi_layout_v3_publishes_v18_descriptor_tail() {
        let mut short_layout = fullmag_fem_frequency_domain_modal_abi_layout_v3::default();
        short_layout.v2.struct_size =
            std::mem::size_of::<fullmag_fem_frequency_domain_modal_abi_layout_v3>() as u64 - 1;
        assert_eq!(
            unsafe { fullmag_fem_get_frequency_domain_modal_abi_layout_v3(&mut short_layout) },
            FULLMAG_FEM_ERR_INVALID
        );
        let mut layout = fullmag_fem_frequency_domain_modal_abi_layout_v3::default();
        layout.v2.struct_size = std::mem::size_of_val(&layout) as u64;
        assert_eq!(
            unsafe { fullmag_fem_get_frequency_domain_modal_abi_layout_v3(&mut layout) },
            0
        );
        assert_eq!(
            layout.v2.abi_version,
            FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V3
        );
        assert_eq!(layout.v2.modal_shared_domain_payload_field_count, 59);
        assert_eq!(
            layout.v2.modal_shared_domain_payload_size,
            (std::mem::offset_of!(FullmagFemModalSharedDomainPayload, exchange_material_view)
                + std::mem::size_of::<*const FullmagFemModalExchangeMaterialView>())
                as u64
        );
        assert_eq!(
            layout.v2.modal_shared_domain_payload_field_offsets[57],
            std::mem::offset_of!(FullmagFemModalSharedDomainPayload, linearization_descriptor)
                as u64
        );
        assert_eq!(
            layout.v2.modal_shared_domain_payload_field_offsets[58],
            std::mem::offset_of!(FullmagFemModalSharedDomainPayload, exchange_material_view) as u64
        );
        assert_eq!(
            layout.modal_linearization_descriptor_size,
            std::mem::size_of::<FullmagFemModalLinearizationDescriptor>() as u64
        );
        assert_eq!(
            layout.modal_exchange_material_view_size,
            std::mem::size_of::<FullmagFemModalExchangeMaterialView>() as u64
        );
        assert_eq!(
            layout.modal_exchange_material_view_field_count as usize,
            FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_COUNT
        );
        let material_offsets = [
            std::mem::offset_of!(FullmagFemModalExchangeMaterialView, abi_version),
            std::mem::offset_of!(FullmagFemModalExchangeMaterialView, reserved0),
            std::mem::offset_of!(FullmagFemModalExchangeMaterialView, struct_size),
            std::mem::offset_of!(FullmagFemModalExchangeMaterialView, schema_version),
            std::mem::offset_of!(FullmagFemModalExchangeMaterialView, material_kind),
            std::mem::offset_of!(FullmagFemModalExchangeMaterialView, reserved1),
            std::mem::offset_of!(
                FullmagFemModalExchangeMaterialView,
                exchange_stiffness_j_per_m
            ),
        ];
        assert_eq!(
            &layout.modal_exchange_material_view_field_offsets[..material_offsets.len()],
            &material_offsets.map(|offset| offset as u64)
        );
        assert!(
            layout.modal_exchange_material_view_field_offsets[material_offsets.len()..]
                .iter()
                .all(|offset| *offset == 0)
        );
        let descriptor_offsets = [
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, abi_version),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, reserved0),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, struct_size),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, schema_version),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, node_count),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, tangent_dof_count),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, coordinate_unit),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, magnetisation_unit),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, time_unit),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, frequency_unit),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                angular_frequency_unit
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                linearization_state_digest
            ),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, equilibrium_digest),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, exchange_term_digest),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, field_term_digest),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                anisotropy_term_digest
            ),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, dmi_term_digest),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, demag_term_digest),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                operator_input_digest
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                demag_provider_signature
            ),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, term_presence_mask),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                reserved_contract_flags
            ),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, tangent_frame_xyz),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                tangent_frame_xyz_count
            ),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, equilibrium_m0_xyz),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                equilibrium_m0_xyz_count
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                effective_field_h_eff0_xyz
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                effective_field_h_eff0_xyz_count
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                external_field_h_ext0_xyz
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                external_field_h_ext0_xyz_count
            ),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, alpha_per_node),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, alpha_per_node_count),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, uniaxial_axis_xyz),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                uniaxial_axis_xyz_count
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                uniaxial_anisotropy_field_a_per_m
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                uniaxial_anisotropy_field_count
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                saturation_magnetisation_a_per_m
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                saturation_magnetisation_count
            ),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                uniform_saturation_magnetisation_a_per_m
            ),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, exchange_edges),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, exchange_edge_count),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, dmi_elements),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, dmi_element_count),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, dmi_lumped_mass),
            std::mem::offset_of!(
                FullmagFemModalLinearizationDescriptor,
                dmi_lumped_mass_count
            ),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, dmi_ms_field),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, dmi_ms_field_count),
            std::mem::offset_of!(FullmagFemModalLinearizationDescriptor, dmi_uniform_ms),
        ];
        assert_eq!(
            layout.modal_linearization_descriptor_field_count as usize,
            descriptor_offsets.len()
        );
        assert_eq!(
            &layout.modal_linearization_descriptor_field_offsets[..descriptor_offsets.len()],
            &descriptor_offsets.map(|offset| offset as u64)
        );
        assert!(
            layout.modal_linearization_descriptor_field_offsets[descriptor_offsets.len()..]
                .iter()
                .all(|offset| *offset == 0)
        );
    }

    #[test]
    fn frequency_domain_modal_abi_layout_v4_publishes_v19_acceptance_tail() {
        let mut layout = fullmag_fem_frequency_domain_modal_abi_layout_v4::default();
        layout.v3.v2.struct_size = std::mem::size_of_val(&layout) as u64;
        assert_eq!(
            unsafe { fullmag_fem_get_frequency_domain_modal_abi_layout_v4(&mut layout) },
            0
        );
        assert_eq!(
            layout.v3.v2.abi_version,
            FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V4
        );
        assert_eq!(layout.v3.v2.modal_abi_schema, 4);
        assert_eq!(
            std::mem::size_of::<fullmag_fem_frequency_domain_modal_abi_layout_v4>(),
            std::mem::size_of::<fullmag_fem_frequency_domain_modal_abi_layout_v3>()
                + std::mem::size_of::<u64>()
                + std::mem::size_of::<[u64; 8]>()
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_frequency_domain_modal_abi_layout_v4,
                modal_acceptance_certificate_field_count
            ),
            std::mem::size_of::<fullmag_fem_frequency_domain_modal_abi_layout_v3>()
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_frequency_domain_modal_abi_layout_v4,
                modal_acceptance_certificate_field_offsets
            ),
            std::mem::size_of::<fullmag_fem_frequency_domain_modal_abi_layout_v3>()
                + std::mem::size_of::<u64>()
        );
        assert_eq!(
            layout.v3.v2.modal_shared_domain_payload_size,
            (std::mem::offset_of!(
                FullmagFemModalSharedDomainPayload,
                acceptance_certificate_sha256
            ) + std::mem::size_of::<*const c_char>()) as u64
        );
        assert_eq!(layout.v3.v2.modal_shared_domain_payload_field_count, 65);
        assert_eq!(layout.modal_acceptance_certificate_field_count, 6);
        let offsets = [
            std::mem::offset_of!(FullmagFemModalSharedDomainPayload, acceptance_criterion),
            std::mem::offset_of!(FullmagFemModalSharedDomainPayload, acceptance_metric_kind),
            std::mem::offset_of!(FullmagFemModalSharedDomainPayload, acceptance_unit),
            std::mem::offset_of!(FullmagFemModalSharedDomainPayload, acceptance_metric_value),
            std::mem::offset_of!(FullmagFemModalSharedDomainPayload, acceptance_threshold),
            std::mem::offset_of!(
                FullmagFemModalSharedDomainPayload,
                acceptance_certificate_sha256
            ),
        ];
        assert_eq!(
            &layout.modal_acceptance_certificate_field_offsets[..offsets.len()],
            &offsets.map(|offset| offset as u64)
        );
        assert!(
            layout.modal_acceptance_certificate_field_offsets[offsets.len()..]
                .iter()
                .all(|offset| *offset == 0)
        );
        assert_eq!(
            &layout.v3.v2.modal_shared_domain_payload_field_offsets[59..65],
            &offsets.map(|offset| offset as u64)
        );
    }

    #[test]
    fn modal_gpu_attestation_v1_wire_codes_and_layout_are_frozen() {
        assert_eq!(FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_ABI_VERSION, 1);
        assert_eq!(FULLMAG_FEM_MODAL_GPU_COVERAGE_SETUP, 1);
        assert_eq!(FULLMAG_FEM_MODAL_GPU_COVERAGE_FULLMAG_HOT_LOOP, 2);
        assert_eq!(FULLMAG_FEM_MODAL_GPU_COVERAGE_OBJECT_GRAPH, 4);
        assert_eq!(FULLMAG_FEM_MODAL_GPU_COVERAGE_SCALAR_TELEMETRY, 8);
        assert_eq!(FULLMAG_FEM_MODAL_GPU_COVERAGE_EXPORT, 16);

        type Attestation = FullmagFemModalGpuAttestationV1;
        let attestation = unsafe { std::mem::MaybeUninit::<Attestation>::zeroed().assume_init() };
        assert_eq!(attestation.abi_version, 0);
        assert_eq!(attestation.struct_size, 0);
        assert_eq!(attestation.measurement_state, 0);
        assert_eq!(attestation.fallback_state, 0);
        assert_eq!(attestation.measurement_coverage_flags, 0);
        assert!(attestation.device_name.is_null());
        assert!(attestation.last_invalidation_reason.is_null());
        assert_eq!(attestation.device_uuid, [0; 16]);
        assert_eq!(attestation.object_graph_sha256, [0; 32]);
        assert_eq!(attestation.session_context_sha256, [0; 32]);
        assert_eq!(attestation.operator_dimension, 0);
        assert_eq!(attestation.invalidation_flags, 0);

        let offsets = [
            std::mem::offset_of!(Attestation, abi_version),
            std::mem::offset_of!(Attestation, struct_size),
            std::mem::offset_of!(Attestation, measurement_state),
            std::mem::offset_of!(Attestation, fallback_state),
            std::mem::offset_of!(Attestation, measurement_coverage_flags),
            std::mem::offset_of!(Attestation, device_residency_verified),
            std::mem::offset_of!(Attestation, production_shared_domain),
            std::mem::offset_of!(Attestation, validation_only),
            std::mem::offset_of!(Attestation, operator_kind),
            std::mem::offset_of!(Attestation, hypre_memory_location),
            std::mem::offset_of!(Attestation, hypre_execution_policy),
            std::mem::offset_of!(Attestation, compute_capability_major),
            std::mem::offset_of!(Attestation, compute_capability_minor),
            std::mem::offset_of!(Attestation, cuda_driver_version),
            std::mem::offset_of!(Attestation, cuda_runtime_version),
            std::mem::offset_of!(Attestation, device_name),
            std::mem::offset_of!(Attestation, mfem_version),
            std::mem::offset_of!(Attestation, hypre_version),
            std::mem::offset_of!(Attestation, petsc_version),
            std::mem::offset_of!(Attestation, slepc_version),
            std::mem::offset_of!(Attestation, petsc_vec_type),
            std::mem::offset_of!(Attestation, petsc_matrix_type),
            std::mem::offset_of!(Attestation, matshell_vec_type),
            std::mem::offset_of!(Attestation, slepc_bv_type),
            std::mem::offset_of!(Attestation, eps_type),
            std::mem::offset_of!(Attestation, st_type),
            std::mem::offset_of!(Attestation, ksp_type),
            std::mem::offset_of!(Attestation, poisson_pc_type),
            std::mem::offset_of!(Attestation, shift_pc_type),
            std::mem::offset_of!(Attestation, last_invalidation_reason),
            std::mem::offset_of!(Attestation, device_uuid),
            std::mem::offset_of!(Attestation, object_graph_sha256),
            std::mem::offset_of!(Attestation, native_trace_sha256),
            std::mem::offset_of!(Attestation, source_snapshot_sha256),
            std::mem::offset_of!(Attestation, runtime_manifest_sha256),
            std::mem::offset_of!(Attestation, mesh_identity_sha256),
            std::mem::offset_of!(Attestation, equilibrium_sha256),
            std::mem::offset_of!(Attestation, certificate_sha256),
            std::mem::offset_of!(Attestation, linearization_sha256),
            std::mem::offset_of!(Attestation, material_sha256),
            std::mem::offset_of!(Attestation, physics_sha256),
            std::mem::offset_of!(Attestation, boundary_sha256),
            std::mem::offset_of!(Attestation, gauge_sha256),
            std::mem::offset_of!(Attestation, operator_terms_sha256),
            std::mem::offset_of!(Attestation, solver_policy_sha256),
            std::mem::offset_of!(Attestation, operator_key_sha256),
            std::mem::offset_of!(Attestation, target_key_sha256),
            std::mem::offset_of!(Attestation, session_context_sha256),
            std::mem::offset_of!(Attestation, setup_h2d_count),
            std::mem::offset_of!(Attestation, setup_h2d_bytes),
            std::mem::offset_of!(Attestation, hot_loop_computational_h2d_count),
            std::mem::offset_of!(Attestation, hot_loop_computational_h2d_bytes),
            std::mem::offset_of!(Attestation, hot_loop_computational_d2h_count),
            std::mem::offset_of!(Attestation, hot_loop_computational_d2h_bytes),
            std::mem::offset_of!(Attestation, hot_loop_scalar_telemetry_d2h_count),
            std::mem::offset_of!(Attestation, hot_loop_scalar_telemetry_d2h_bytes),
            std::mem::offset_of!(Attestation, hot_loop_full_vector_crossings),
            std::mem::offset_of!(Attestation, hot_loop_computational_host_syncs),
            std::mem::offset_of!(Attestation, hot_loop_scalar_telemetry_syncs),
            std::mem::offset_of!(Attestation, hot_loop_allocations),
            std::mem::offset_of!(Attestation, export_d2h_count),
            std::mem::offset_of!(Attestation, export_d2h_bytes),
            std::mem::offset_of!(Attestation, device_memory_baseline_bytes),
            std::mem::offset_of!(Attestation, device_memory_peak_bytes),
            std::mem::offset_of!(Attestation, device_memory_final_bytes),
            std::mem::offset_of!(Attestation, operator_dimension),
            std::mem::offset_of!(Attestation, operator_apply_count),
            std::mem::offset_of!(Attestation, poisson_solve_count),
            std::mem::offset_of!(Attestation, poisson_iteration_count),
            std::mem::offset_of!(Attestation, eps_iteration_count),
            std::mem::offset_of!(Attestation, eps_restart_count),
            std::mem::offset_of!(Attestation, eps_converged_reason),
            std::mem::offset_of!(Attestation, operator_state_generation),
            std::mem::offset_of!(Attestation, target_state_generation),
            std::mem::offset_of!(Attestation, operator_reuse_count),
            std::mem::offset_of!(Attestation, target_rebuild_count),
            std::mem::offset_of!(Attestation, invalidation_flags),
        ];
        assert_eq!(offsets.len(), 77);
        assert!(offsets.windows(2).all(|window| window[0] < window[1]));
    }

    #[test]
    fn frequency_domain_result_v20_is_caller_sized_and_publishes_attestation_layout() {
        type ResultV18 = FullmagFemFrequencyDomainResult;
        type ResultV20 = FullmagFemFrequencyDomainResultV20;
        type Attestation = FullmagFemModalGpuAttestationV1;

        assert_eq!(FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION, 20);
        let result = unsafe { std::mem::MaybeUninit::<ResultV20>::zeroed().assume_init() };
        assert_eq!(result.abi_version, 0);
        assert_eq!(result.struct_size, 0);
        assert_eq!(result.scientific_result_v18.abi_version, 0);
        assert!(result.gpu_attestation.is_null());
        assert!(std::mem::size_of::<ResultV20>() > std::mem::size_of::<ResultV18>());
        assert_eq!(
            std::mem::align_of::<ResultV20>(),
            std::mem::align_of::<ResultV18>()
        );

        let result_offsets = [
            std::mem::offset_of!(ResultV20, abi_version),
            std::mem::offset_of!(ResultV20, struct_size),
            std::mem::offset_of!(ResultV20, scientific_result_v18),
            std::mem::offset_of!(ResultV20, gpu_attestation),
        ];
        assert_eq!(result_offsets.len(), 4);
        assert!(result_offsets
            .windows(2)
            .all(|window| window[0] < window[1]));
        assert_eq!(std::mem::offset_of!(ResultV20, scientific_result_v18), 8);
        assert_eq!(
            std::mem::offset_of!(ResultV20, gpu_attestation),
            std::mem::offset_of!(ResultV20, scientific_result_v18)
                + std::mem::size_of::<ResultV18>()
        );

        let mut layout = fullmag_fem_frequency_domain_modal_abi_layout_v5::default();
        layout.v4.v3.v2.struct_size = std::mem::size_of_val(&layout) as u64;
        assert_eq!(
            unsafe { fullmag_fem_get_frequency_domain_modal_abi_layout_v5(&mut layout) },
            0
        );
        assert_eq!(
            layout.v4.v3.v2.abi_version,
            FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V5
        );
        assert_eq!(layout.v4.v3.v2.modal_abi_schema, 5);
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_frequency_domain_modal_abi_layout_v5,
                modal_frequency_domain_result_v20_size
            ),
            std::mem::size_of::<fullmag_fem_frequency_domain_modal_abi_layout_v4>()
        );
        assert_eq!(
            layout.modal_frequency_domain_result_v20_size,
            std::mem::size_of::<ResultV20>() as u64
        );
        assert_eq!(
            layout.modal_frequency_domain_result_v20_align,
            std::mem::align_of::<ResultV20>() as u64
        );
        assert_eq!(layout.modal_frequency_domain_result_v20_field_count, 4);
        assert_eq!(
            layout.modal_frequency_domain_result_v20_field_offsets,
            result_offsets.map(|offset| offset as u64)
        );
        assert_eq!(
            layout.modal_gpu_attestation_v1_size,
            std::mem::size_of::<Attestation>() as u64
        );
        assert_eq!(
            layout.modal_gpu_attestation_v1_align,
            std::mem::align_of::<Attestation>() as u64
        );
        assert_eq!(layout.modal_gpu_attestation_v1_field_count, 77);
        let attestation_offsets = [
            std::mem::offset_of!(Attestation, abi_version),
            std::mem::offset_of!(Attestation, struct_size),
            std::mem::offset_of!(Attestation, measurement_state),
            std::mem::offset_of!(Attestation, fallback_state),
            std::mem::offset_of!(Attestation, measurement_coverage_flags),
            std::mem::offset_of!(Attestation, device_residency_verified),
            std::mem::offset_of!(Attestation, production_shared_domain),
            std::mem::offset_of!(Attestation, validation_only),
            std::mem::offset_of!(Attestation, operator_kind),
            std::mem::offset_of!(Attestation, hypre_memory_location),
            std::mem::offset_of!(Attestation, hypre_execution_policy),
            std::mem::offset_of!(Attestation, compute_capability_major),
            std::mem::offset_of!(Attestation, compute_capability_minor),
            std::mem::offset_of!(Attestation, cuda_driver_version),
            std::mem::offset_of!(Attestation, cuda_runtime_version),
            std::mem::offset_of!(Attestation, device_name),
            std::mem::offset_of!(Attestation, mfem_version),
            std::mem::offset_of!(Attestation, hypre_version),
            std::mem::offset_of!(Attestation, petsc_version),
            std::mem::offset_of!(Attestation, slepc_version),
            std::mem::offset_of!(Attestation, petsc_vec_type),
            std::mem::offset_of!(Attestation, petsc_matrix_type),
            std::mem::offset_of!(Attestation, matshell_vec_type),
            std::mem::offset_of!(Attestation, slepc_bv_type),
            std::mem::offset_of!(Attestation, eps_type),
            std::mem::offset_of!(Attestation, st_type),
            std::mem::offset_of!(Attestation, ksp_type),
            std::mem::offset_of!(Attestation, poisson_pc_type),
            std::mem::offset_of!(Attestation, shift_pc_type),
            std::mem::offset_of!(Attestation, last_invalidation_reason),
            std::mem::offset_of!(Attestation, device_uuid),
            std::mem::offset_of!(Attestation, object_graph_sha256),
            std::mem::offset_of!(Attestation, native_trace_sha256),
            std::mem::offset_of!(Attestation, source_snapshot_sha256),
            std::mem::offset_of!(Attestation, runtime_manifest_sha256),
            std::mem::offset_of!(Attestation, mesh_identity_sha256),
            std::mem::offset_of!(Attestation, equilibrium_sha256),
            std::mem::offset_of!(Attestation, certificate_sha256),
            std::mem::offset_of!(Attestation, linearization_sha256),
            std::mem::offset_of!(Attestation, material_sha256),
            std::mem::offset_of!(Attestation, physics_sha256),
            std::mem::offset_of!(Attestation, boundary_sha256),
            std::mem::offset_of!(Attestation, gauge_sha256),
            std::mem::offset_of!(Attestation, operator_terms_sha256),
            std::mem::offset_of!(Attestation, solver_policy_sha256),
            std::mem::offset_of!(Attestation, operator_key_sha256),
            std::mem::offset_of!(Attestation, target_key_sha256),
            std::mem::offset_of!(Attestation, session_context_sha256),
            std::mem::offset_of!(Attestation, setup_h2d_count),
            std::mem::offset_of!(Attestation, setup_h2d_bytes),
            std::mem::offset_of!(Attestation, hot_loop_computational_h2d_count),
            std::mem::offset_of!(Attestation, hot_loop_computational_h2d_bytes),
            std::mem::offset_of!(Attestation, hot_loop_computational_d2h_count),
            std::mem::offset_of!(Attestation, hot_loop_computational_d2h_bytes),
            std::mem::offset_of!(Attestation, hot_loop_scalar_telemetry_d2h_count),
            std::mem::offset_of!(Attestation, hot_loop_scalar_telemetry_d2h_bytes),
            std::mem::offset_of!(Attestation, hot_loop_full_vector_crossings),
            std::mem::offset_of!(Attestation, hot_loop_computational_host_syncs),
            std::mem::offset_of!(Attestation, hot_loop_scalar_telemetry_syncs),
            std::mem::offset_of!(Attestation, hot_loop_allocations),
            std::mem::offset_of!(Attestation, export_d2h_count),
            std::mem::offset_of!(Attestation, export_d2h_bytes),
            std::mem::offset_of!(Attestation, device_memory_baseline_bytes),
            std::mem::offset_of!(Attestation, device_memory_peak_bytes),
            std::mem::offset_of!(Attestation, device_memory_final_bytes),
            std::mem::offset_of!(Attestation, operator_dimension),
            std::mem::offset_of!(Attestation, operator_apply_count),
            std::mem::offset_of!(Attestation, poisson_solve_count),
            std::mem::offset_of!(Attestation, poisson_iteration_count),
            std::mem::offset_of!(Attestation, eps_iteration_count),
            std::mem::offset_of!(Attestation, eps_restart_count),
            std::mem::offset_of!(Attestation, eps_converged_reason),
            std::mem::offset_of!(Attestation, operator_state_generation),
            std::mem::offset_of!(Attestation, target_state_generation),
            std::mem::offset_of!(Attestation, operator_reuse_count),
            std::mem::offset_of!(Attestation, target_rebuild_count),
            std::mem::offset_of!(Attestation, invalidation_flags),
        ];
        assert_eq!(attestation_offsets.len(), 77);
        assert_eq!(
            &layout.modal_gpu_attestation_v1_field_offsets[..attestation_offsets.len()],
            &attestation_offsets.map(|offset| offset as u64)
        );
        assert!(
            layout.modal_gpu_attestation_v1_field_offsets[attestation_offsets.len()..]
                .iter()
                .all(|offset| *offset == 0)
        );
    }

    #[test]
    fn frequency_domain_modal_abi_layout_v6_publishes_interactions_extension() {
        type Payload = FullmagFemModalSharedDomainPayload;
        type IecPair = FullmagFemModalIecPair;
        type Ext = FullmagFemModalInteractionsExtensionV1;
        assert_eq!(std::mem::size_of::<IecPair>(), 32);
        assert_eq!(std::mem::align_of::<IecPair>(), 8);
        assert_eq!(std::mem::size_of::<Ext>(), 416);
        assert_eq!(std::mem::align_of::<Ext>(), 8);

        let iec_offsets = [
            std::mem::offset_of!(IecPair, node_a),
            std::mem::offset_of!(IecPair, node_b),
            std::mem::offset_of!(IecPair, area_m2),
            std::mem::offset_of!(IecPair, j1_j_per_m2),
            std::mem::offset_of!(IecPair, j2_j_per_m2),
        ];
        let ext_offsets = [
            std::mem::offset_of!(Ext, abi_version),
            std::mem::offset_of!(Ext, flags),
            std::mem::offset_of!(Ext, struct_size),
            std::mem::offset_of!(Ext, schema_version),
            std::mem::offset_of!(Ext, exchange_stiffness_per_node_j_per_m),
            std::mem::offset_of!(Ext, exchange_stiffness_per_node_count),
            std::mem::offset_of!(Ext, uniform_ku1_j_per_m3),
            std::mem::offset_of!(Ext, uniform_ku2_j_per_m3),
            std::mem::offset_of!(Ext, ku1_per_node_j_per_m3),
            std::mem::offset_of!(Ext, ku1_per_node_count),
            std::mem::offset_of!(Ext, ku2_per_node_j_per_m3),
            std::mem::offset_of!(Ext, ku2_per_node_count),
            std::mem::offset_of!(Ext, uniform_uniaxial_axis_xyz),
            std::mem::offset_of!(Ext, uniaxial_axis_per_node_xyz),
            std::mem::offset_of!(Ext, uniaxial_axis_per_node_xyz_count),
            std::mem::offset_of!(Ext, uniform_kc1_j_per_m3),
            std::mem::offset_of!(Ext, uniform_kc2_j_per_m3),
            std::mem::offset_of!(Ext, uniform_kc3_j_per_m3),
            std::mem::offset_of!(Ext, kc1_per_node_j_per_m3),
            std::mem::offset_of!(Ext, kc1_per_node_count),
            std::mem::offset_of!(Ext, kc2_per_node_j_per_m3),
            std::mem::offset_of!(Ext, kc2_per_node_count),
            std::mem::offset_of!(Ext, kc3_per_node_j_per_m3),
            std::mem::offset_of!(Ext, kc3_per_node_count),
            std::mem::offset_of!(Ext, cubic_axis1_xyz),
            std::mem::offset_of!(Ext, cubic_axis2_xyz),
            std::mem::offset_of!(Ext, uniform_interfacial_dmi_j_per_m2),
            std::mem::offset_of!(Ext, uniform_bulk_dmi_j_per_m2),
            std::mem::offset_of!(Ext, uniform_rotated_interfacial_dmi_j_per_m2),
            std::mem::offset_of!(Ext, dmi_interface_normal_xyz),
            std::mem::offset_of!(Ext, interfacial_dmi_per_node_j_per_m2),
            std::mem::offset_of!(Ext, interfacial_dmi_per_node_count),
            std::mem::offset_of!(Ext, bulk_dmi_per_node_j_per_m2),
            std::mem::offset_of!(Ext, bulk_dmi_per_node_count),
            std::mem::offset_of!(Ext, surface_anisotropy_ks_j_per_m2),
            std::mem::offset_of!(Ext, surface_anisotropy_axis_xyz),
            std::mem::offset_of!(Ext, surface_anisotropy_boundary_marker),
            std::mem::offset_of!(Ext, reserved0),
            std::mem::offset_of!(Ext, iec_pairs),
            std::mem::offset_of!(Ext, iec_pair_count),
            std::mem::offset_of!(Ext, robin_origin_xyz),
            std::mem::offset_of!(Ext, static_demag_p1_transverse_torque_tolerance_a_per_m),
        ];

        let mut layout = fullmag_fem_frequency_domain_modal_abi_layout_v6::default();
        layout.v5.v4.v3.v2.struct_size = std::mem::size_of_val(&layout) as u64;
        assert_eq!(
            unsafe { fullmag_fem_get_frequency_domain_modal_abi_layout_v6(&mut layout) },
            0
        );
        assert_eq!(
            layout.v5.v4.v3.v2.abi_version,
            FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V6
        );
        assert_eq!(layout.v5.v4.v3.v2.modal_abi_schema, 6);
        assert_eq!(
            layout.modal_shared_domain_payload_full_size,
            std::mem::size_of::<Payload>() as u64
        );
        assert_eq!(
            layout.modal_shared_domain_payload_interactions_extension_offset,
            std::mem::offset_of!(Payload, interactions_extension) as u64
        );
        assert_eq!(layout.modal_iec_pair_size, std::mem::size_of::<IecPair>() as u64);
        assert_eq!(layout.modal_iec_pair_align, std::mem::align_of::<IecPair>() as u64);
        assert_eq!(layout.modal_iec_pair_field_count, iec_offsets.len() as u64);
        assert_eq!(
            &layout.modal_iec_pair_field_offsets[..iec_offsets.len()],
            &iec_offsets.map(|offset| offset as u64)
        );
        assert_eq!(
            layout.modal_interactions_extension_v1_size,
            std::mem::size_of::<Ext>() as u64
        );
        assert_eq!(
            layout.modal_interactions_extension_v1_align,
            std::mem::align_of::<Ext>() as u64
        );
        assert_eq!(
            layout.modal_interactions_extension_v1_field_count,
            ext_offsets.len() as u64
        );
        assert_eq!(
            &layout.modal_interactions_extension_v1_field_offsets[..ext_offsets.len()],
            &ext_offsets.map(|offset| offset as u64)
        );
        assert!(
            layout.modal_interactions_extension_v1_field_offsets[ext_offsets.len()..]
                .iter()
                .all(|offset| *offset == 0)
        );
    }

    #[test]
    fn frequency_domain_sweep_progress_abi_exposes_partial_artifact_state() {
        let progress =
            std::mem::MaybeUninit::<fullmag_fem_frequency_domain_sweep_progress>::zeroed();
        let progress = unsafe { progress.assume_init() };
        assert_eq!(progress.total_frequency_points, 0);
        assert_eq!(progress.completed_frequency_points, 0);
        assert_eq!(progress.written_frequency_point_artifacts, 0);
        assert_eq!(progress.current_frequency_hz, 0.0);
        assert_eq!(progress.partial_artifacts_available, 0);
        assert_eq!(progress.latest_artifact_manifest_path[0], 0);
        assert_eq!(progress.progress_json[0], 0);
    }

    #[test]
    fn frequency_domain_progress_abi_exposes_iteration_state() {
        let progress = std::mem::MaybeUninit::<fullmag_fem_frequency_domain_progress>::zeroed();
        let progress = unsafe { progress.assume_init() };
        assert_eq!(progress.frequency_index, 0);
        assert_eq!(progress.completed_frequency_count, 0);
        assert_eq!(progress.total_frequency_count, 0);
        assert_eq!(progress.iteration_count, 0);
        assert_eq!(progress.frequency_hz, 0.0);
        assert_eq!(progress.residual_l2_norm, 0.0);
        assert_eq!(progress.relative_residual_l2_norm, 0.0);
        assert_eq!(progress.converged, 0);
    }

    #[test]
    fn modal_eigen_request_abi_exposes_mfem_payload_fields() {
        let request = std::mem::MaybeUninit::<FullmagFemModalEigenRequest>::zeroed();
        let request = unsafe { request.assume_init() };
        assert_eq!(request.mfem_operator_enabled, 0);
        assert_eq!(request.mfem_tangent_dof_count, 0);
        assert!(request.mfem_stiffness_matrix_row_major.is_null());
        assert!(request.mfem_gyrotropic_matrix_row_major.is_null());
        assert!(request.mfem_mass_matrix_row_major.is_null());
        assert_eq!(request.mfem_sparse_operator_enabled, 0);
        assert_eq!(request.mfem_sparse_stiffness_csr.row_count, 0);
        assert_eq!(request.mfem_sparse_stiffness_csr.column_count, 0);
        assert!(request.mfem_sparse_stiffness_csr.row_offsets.is_null());
        assert_eq!(request.mfem_sparse_stiffness_csr.row_offsets_len, 0);
        assert!(request.mfem_sparse_stiffness_csr.column_indices.is_null());
        assert_eq!(request.mfem_sparse_stiffness_csr.column_indices_len, 0);
        assert!(request.mfem_sparse_stiffness_csr.values.is_null());
        assert_eq!(request.mfem_sparse_stiffness_csr.values_len, 0);
        assert_eq!(request.mfem_sparse_gyrotropic_csr.row_count, 0);
        assert_eq!(request.mfem_sparse_mass_csr.row_count, 0);
        assert!(request.shared_domain_payload.is_null());
    }

    #[test]
    fn modal_eigen_request_abi_exposes_floquet_tail_layout() {
        type Request = FullmagFemModalEigenRequest;
        let request = std::mem::MaybeUninit::<Request>::zeroed();
        let request = unsafe { request.assume_init() };

        assert_eq!(request.has_floquet_k_vector, 0);
        assert_eq!(request.floquet_k_vector_rad_per_m, [0.0; 3]);
        assert_eq!(
            request.phase_convention,
            fullmag_fem_frequency_domain_phase_convention::FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T
        );
        assert!(request.mfem_floquet_periodic_pairs.is_null());
        assert_eq!(request.mfem_floquet_periodic_pair_count, 0);

        let sparse_mass = std::mem::offset_of!(Request, mfem_sparse_mass_csr);
        let has_floquet_k_vector = std::mem::offset_of!(Request, has_floquet_k_vector);
        let floquet_k_vector = std::mem::offset_of!(Request, floquet_k_vector_rad_per_m);
        let phase_convention = std::mem::offset_of!(Request, phase_convention);
        let floquet_pair_ptr = std::mem::offset_of!(Request, mfem_floquet_periodic_pairs);
        let floquet_pair_count = std::mem::offset_of!(Request, mfem_floquet_periodic_pair_count);

        assert!(sparse_mass < has_floquet_k_vector);
        assert!(has_floquet_k_vector < floquet_k_vector);
        assert!(floquet_k_vector < phase_convention);
        assert!(phase_convention < floquet_pair_ptr);
        assert!(floquet_pair_ptr < floquet_pair_count);
    }

    #[test]
    fn modal_eigen_request_abi_exposes_poisson_airbox_tail_layout() {
        type Request = FullmagFemModalEigenRequest;
        let request = std::mem::MaybeUninit::<Request>::zeroed();
        let request = unsafe { request.assume_init() };

        assert_eq!(request.poisson_airbox_block_enabled, 0);
        assert_eq!(request.poisson_airbox_q_dof_count, 0);
        assert_eq!(request.poisson_airbox_phi_dof_count, 0);
        assert_eq!(request.poisson_airbox_a_qq_csr.row_count, 0);
        assert_eq!(request.poisson_airbox_a_qphi_csr.row_count, 0);
        assert_eq!(request.poisson_airbox_a_phiq_csr.row_count, 0);
        assert_eq!(request.poisson_airbox_a_phiphi_csr.row_count, 0);
        assert_eq!(request.poisson_airbox_b_qq_csr.row_count, 0);
        assert!(request.poisson_airbox_phi_mean_weights.is_null());
        assert_eq!(request.poisson_airbox_phi_mean_weights_count, 0);
        assert_eq!(request.poisson_airbox_target_frequency_hz, 0.0);
        assert_eq!(request.poisson_airbox_expected_reference_frequency_hz, 0.0);
        assert!(request
            .poisson_airbox_periodic_mesh_certificate_schema
            .is_null());
        assert_eq!(request.poisson_airbox_magnetic_pair_count, 0);
        assert_eq!(request.poisson_airbox_airbox_pair_count, 0);
        assert_eq!(request.poisson_airbox_shift_invert_action_enabled, 0);
        assert_eq!(request.poisson_airbox_shift_invert_action_device, 0);
        assert_eq!(request.poisson_airbox_shift_sigma_real, 0.0);
        assert_eq!(request.poisson_airbox_shift_sigma_imag, 0.0);
        assert!(request.poisson_airbox_shift_action_vector_real.is_null());
        assert!(request.poisson_airbox_shift_action_vector_imag.is_null());
        assert_eq!(request.poisson_airbox_shift_action_vector_count, 0);
        assert!(request.poisson_airbox_outer_boundary_kind.is_null());
        assert_eq!(request.poisson_airbox_robin_beta, 0.0);
        assert!(request.poisson_airbox_gauge_policy.is_null());
        assert!(request.poisson_airbox_gauge_reason.is_null());
        assert!(request.poisson_airbox_assembly_kind.is_null());
        assert!(request.mfem_linearized_pencil_dependency_digest.is_null());
        assert_eq!(request.mfem_linearized_pencil_gamma0_m_per_a_s, 0.0);
        assert!(request.dynamic_demag_k_tangent_matrix_row_major.is_null());
        assert_eq!(request.dynamic_demag_k_tangent_matrix_value_count, 0);

        let floquet_pair_count = std::mem::offset_of!(Request, mfem_floquet_periodic_pair_count);
        let magnetic_pencil_dependency =
            std::mem::offset_of!(Request, mfem_linearized_pencil_dependency_digest);
        let magnetic_pencil_gamma0 =
            std::mem::offset_of!(Request, mfem_linearized_pencil_gamma0_m_per_a_s);
        let poisson_enabled = std::mem::offset_of!(Request, poisson_airbox_block_enabled);
        let poisson_a_qq = std::mem::offset_of!(Request, poisson_airbox_a_qq_csr);
        let poisson_reference =
            std::mem::offset_of!(Request, poisson_airbox_expected_reference_frequency_hz);
        let poisson_certificate =
            std::mem::offset_of!(Request, poisson_airbox_periodic_mesh_certificate_schema);
        let poisson_pair_count = std::mem::offset_of!(Request, poisson_airbox_airbox_pair_count);
        let poisson_shift_action =
            std::mem::offset_of!(Request, poisson_airbox_shift_invert_action_enabled);
        let poisson_shift_device =
            std::mem::offset_of!(Request, poisson_airbox_shift_invert_action_device);
        let poisson_shift_vector_count =
            std::mem::offset_of!(Request, poisson_airbox_shift_action_vector_count);
        let poisson_outer_boundary_kind =
            std::mem::offset_of!(Request, poisson_airbox_outer_boundary_kind);
        let poisson_robin_beta = std::mem::offset_of!(Request, poisson_airbox_robin_beta);
        let poisson_gauge_policy = std::mem::offset_of!(Request, poisson_airbox_gauge_policy);
        let poisson_gauge_reason = std::mem::offset_of!(Request, poisson_airbox_gauge_reason);
        let poisson_assembly_kind = std::mem::offset_of!(Request, poisson_airbox_assembly_kind);
        let dynamic_demag_k_matrix =
            std::mem::offset_of!(Request, dynamic_demag_k_tangent_matrix_row_major);
        let dynamic_demag_k_count =
            std::mem::offset_of!(Request, dynamic_demag_k_tangent_matrix_value_count);

        assert!(floquet_pair_count < poisson_enabled);
        assert!(magnetic_pencil_dependency < magnetic_pencil_gamma0);
        assert!(magnetic_pencil_gamma0 < floquet_pair_count);
        assert!(poisson_enabled < poisson_a_qq);
        assert!(poisson_a_qq < poisson_reference);
        assert!(poisson_reference < poisson_certificate);
        assert!(poisson_certificate < poisson_pair_count);
        assert!(poisson_pair_count < poisson_shift_action);
        assert!(poisson_shift_action < poisson_shift_device);
        assert!(poisson_shift_device < poisson_shift_vector_count);
        assert!(poisson_shift_vector_count < poisson_outer_boundary_kind);
        assert!(poisson_outer_boundary_kind < poisson_robin_beta);
        assert!(poisson_robin_beta < poisson_gauge_policy);
        assert!(poisson_gauge_policy < poisson_gauge_reason);
        assert!(poisson_gauge_reason < poisson_assembly_kind);
        assert!(poisson_assembly_kind < dynamic_demag_k_matrix);
        assert!(dynamic_demag_k_matrix < dynamic_demag_k_count);
    }

    #[test]
    fn modal_v16_request_and_result_tails_are_append_only_and_zeroable() {
        type Request = FullmagFemModalEigenRequest;
        type Result = FullmagFemFrequencyDomainResult;
        type Shared = FullmagFemModalSharedDomainPayload;
        let request = unsafe { std::mem::MaybeUninit::<Request>::zeroed().assume_init() };
        assert_eq!(request.struct_size, 0);
        assert_eq!(request.execution_target as u32, 0);
        assert_eq!(request.scalar_representation as u32, 0);
        assert_eq!(request.result_field_representation as u32, 0);
        assert_eq!(
            fullmag_fem_modal_spectral_transform_kind::FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_AUTO
                as u32,
            0
        );
        assert_eq!(
            fullmag_fem_modal_spectral_transform_kind::FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_SHIFT_INVERT
                as u32,
            1
        );
        let dynamic_count =
            std::mem::offset_of!(Request, dynamic_demag_k_tangent_matrix_value_count);
        let request_struct_size = std::mem::offset_of!(Request, struct_size);
        assert!(dynamic_count < request_struct_size);
        assert!(request_struct_size < std::mem::offset_of!(Request, execution_target));
        assert!(
            std::mem::offset_of!(Request, execution_target)
                < std::mem::offset_of!(Request, scalar_representation)
        );
        assert!(
            std::mem::offset_of!(Request, scalar_representation)
                < std::mem::offset_of!(Request, result_field_representation)
        );

        let result = unsafe { std::mem::MaybeUninit::<Result>::zeroed().assume_init() };
        assert_eq!(result.mode_count, 0);
        assert_eq!(
            result.resolved_certificate_binding_status,
            FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNSPECIFIED
        );
        assert!(result.resolved_canonical_preimage_sha256.is_null());
        assert!(result.resolved_certificate_binding_reason.is_null());
        assert!(result.mode_lambda.is_null());
        assert!(result.mode_q_complex.is_null());
        assert!(result.mode_phi_complex.is_null());
        assert!(result.mode_delta_m_xyz_complex.is_null());
        assert!(result.mode_residuals.is_null());
        assert!(result.mode_cluster_ids.is_null());
        let shared = unsafe { std::mem::MaybeUninit::<Shared>::zeroed().assume_init() };
        assert!(shared.mesh_generation_identity.is_null());
        assert!(shared.canonical_preimage.is_null());
        assert_eq!(shared.canonical_preimage_len, 0);
        assert!(shared.canonical_preimage_sha256.is_null());
        assert!(shared.magnetic_class_digest_sha256.is_null());
        assert!(shared.scalar_class_digest_sha256.is_null());
        assert_eq!(shared.certificate_binding_status, 0);
        assert!(shared.certificate_binding_reason.is_null());
        assert!(shared.certificate_binding_v6.is_null());
        assert!(shared.linearization_descriptor.is_null());
        assert!(shared.acceptance_criterion.is_null());
        assert!(shared.acceptance_metric_kind.is_null());
        assert!(shared.acceptance_unit.is_null());
        assert_eq!(shared.acceptance_metric_value, 0.0);
        assert_eq!(shared.acceptance_threshold, 0.0);
        assert!(shared.acceptance_certificate_sha256.is_null());
        assert!(shared.linearization_state_digest.is_null());
        assert!(shared.linearization_m0_xyz.is_null());
        assert!(shared.linearization_h_eff0_xyz.is_null());
        assert!(shared.linearization_h_demag0_xyz.is_null());
        assert!(shared.linearization_phi0.is_null());
        assert!(shared.equilibrium_id.is_null());
        assert_eq!(shared.m0_norm_tolerance, 0.0);
        assert_eq!(shared.equilibrium_torque_relative_tolerance, 0.0);
        assert!(
            std::mem::offset_of!(Shared, linearization_state_digest)
                < std::mem::offset_of!(Shared, linearization_m0_xyz)
        );
        assert!(
            std::mem::offset_of!(Shared, linearization_m0_xyz_count)
                < std::mem::offset_of!(Shared, linearization_h_eff0_xyz)
        );
        assert!(
            std::mem::offset_of!(Shared, linearization_phi0_count)
                < std::mem::offset_of!(Shared, equilibrium_id)
        );
        assert!(
            std::mem::offset_of!(Shared, equilibrium_content_sha256)
                < std::mem::offset_of!(Shared, demag_model)
        );
        assert!(
            std::mem::offset_of!(Shared, demag_model)
                < std::mem::offset_of!(Shared, m0_norm_tolerance)
        );
        assert!(
            std::mem::offset_of!(Result, mode_count)
                > std::mem::offset_of!(Result, artifact_manifest_path)
        );
        assert!(
            std::mem::offset_of!(Result, mode_lambda)
                < std::mem::offset_of!(Result, mode_q_complex)
        );
        assert!(
            std::mem::offset_of!(Result, mode_cluster_ids)
                < std::mem::offset_of!(Result, struct_size)
        );
        assert_eq!(FULLMAG_FEM_FREQUENCY_DOMAIN_LEGACY_ABI_VERSION, 12);
        assert_eq!(FULLMAG_FEM_FREQUENCY_DOMAIN_PRIOR_ABI_VERSION, 13);
        assert_eq!(FULLMAG_FEM_FREQUENCY_DOMAIN_PREVIOUS_ABI_VERSION, 14);
        assert_eq!(FULLMAG_FEM_FREQUENCY_DOMAIN_V15_ABI_VERSION, 15);
        assert_eq!(FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION, 16);
        assert_eq!(FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION, 17);
        assert_eq!(FULLMAG_FEM_FREQUENCY_DOMAIN_V18_ABI_VERSION, 18);
        assert_eq!(FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION, 19);
        assert_eq!(FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_ABI_VERSION, 18);
        assert_eq!(FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION, 1);
        assert!(
            std::mem::offset_of!(Shared, exchange_material_view)
                < std::mem::offset_of!(Shared, acceptance_criterion)
        );
        assert!(
            std::mem::offset_of!(Shared, acceptance_criterion)
                < std::mem::offset_of!(Shared, acceptance_certificate_sha256)
        );
        assert!(
            std::mem::offset_of!(Request, reserved_modal_contract_flags)
                < std::mem::offset_of!(Request, shared_domain_payload)
        );
        assert!(
            std::mem::offset_of!(Request, shared_domain_payload)
                + std::mem::size_of::<*const FullmagFemModalSharedDomainPayload>()
                <= std::mem::size_of::<Request>()
        );
    }

    #[cfg(feature = "build-native")]
    #[test]
    fn driven_response_p1_cpu_rejects_invalid_rows_and_incompatible_lanes() {
        use fullmag_fem_frequency_domain_execution_lane::*;
        // All request enums have a zero discriminant. No solver or file I/O is
        // needed to validate the borrowed P1 buffers at the C boundary.
        let mut request: fullmag_fem_frequency_domain_driven_response_request =
            unsafe { std::mem::zeroed() };
        request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
        request.mfem_operator_enabled = 1;
        request.node_count = 2;
        request.tangent_dof_count = 4;
        let scale = [1.0, 2.0];
        let shift = [-1.0, 0.0];
        let reject = |request: &fullmag_fem_frequency_domain_driven_response_request,
                      scale: *const f64,
                      shift: *const f64,
                      count: u64| {
            let mut result: fullmag_fem_frequency_domain_solve_result =
                unsafe { std::mem::zeroed() };
            let rc = unsafe {
                fullmag_fem_frequency_domain_solve_driven_response_p1_cpu_v1(
                    request,
                    std::ptr::null(),
                    None,
                    std::ptr::null(),
                    scale,
                    shift,
                    count,
                    &mut result,
                )
            };
            assert_eq!(rc, FULLMAG_FEM_ERR_INVALID);
            assert!(result.error_message.is_null() && result.result_json.is_null());
        };
        reject(&request, std::ptr::null(), shift.as_ptr(), 2);
        reject(&request, scale.as_ptr(), std::ptr::null(), 2);
        reject(&request, std::ptr::null(), std::ptr::null(), 0);
        reject(&request, scale.as_ptr(), shift.as_ptr(), 1);
        for invalid in [0.0, -1.0, f64::INFINITY, f64::NAN] {
            reject(&request, [1.0, invalid].as_ptr(), shift.as_ptr(), 2);
        }
        reject(&request, scale.as_ptr(), [0.0, f64::NAN].as_ptr(), 2);
        let mut incompatible = request;
        incompatible.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_GPU;
        reject(&incompatible, scale.as_ptr(), shift.as_ptr(), 2);
        incompatible = request;
        incompatible.requires_periodic_airbox_dynamic_demag = 1;
        reject(&incompatible, scale.as_ptr(), shift.as_ptr(), 2);
        incompatible = request;
        incompatible.has_floquet_k_vector = 1;
        reject(&incompatible, scale.as_ptr(), shift.as_ptr(), 2);
        incompatible = request;
        incompatible.mfem_dmi_element_count = 1;
        reject(&incompatible, scale.as_ptr(), shift.as_ptr(), 2);
        incompatible = request;
        incompatible.mfem_static_periodic_node_pair_count = 1;
        reject(&incompatible, scale.as_ptr(), shift.as_ptr(), 2);

        // Signed off-diagonals and a negative longitudinal field must reach
        // ordinary solver validation. A zero m0 stops before the actual solve.
        let m0 = [0.0; 6];
        request.mfem_equilibrium_m = m0.as_ptr();
        request.mfem_equilibrium_m_value_count = m0.len() as u64;
        request.periodic_airbox_delta_m_tangent_dof_count = request.tangent_dof_count;
        request.mfem_exchange_edge_count = 1;
        let mut edge = fullmag_fem_frequency_domain_exchange_edge {
            node_i: 0,
            node_j: 1,
            stiffness: f64::NAN,
        };
        request.mfem_exchange_edges = &edge;
        reject(&request, scale.as_ptr(), shift.as_ptr(), 2);
        for stiffness in [-1.0e-20, 1.0e-20] {
            edge.stiffness = stiffness;
            request.mfem_exchange_edges = &edge;
            let mut result: fullmag_fem_frequency_domain_solve_result =
                unsafe { std::mem::zeroed() };
            let rc = unsafe {
                fullmag_fem_frequency_domain_solve_driven_response_p1_cpu_v1(
                    &request,
                    std::ptr::null(),
                    None,
                    std::ptr::null(),
                    scale.as_ptr(),
                    shift.as_ptr(),
                    2,
                    &mut result,
                )
            };
            assert_eq!(rc, FULLMAG_FEM_OK);
            let status = result.status;
            unsafe { fullmag_fem_frequency_domain_solve_result_release(&mut result) };
            assert_eq!(
                status,
                fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR
            );
        }
    }

    #[test]
    fn frequency_domain_driven_response_solve_abi_has_owned_result_boundary() {
        let request =
            std::mem::MaybeUninit::<fullmag_fem_frequency_domain_driven_response_request>::zeroed();
        let request = unsafe { request.assume_init() };
        assert_eq!(request.node_count, 0);
        assert_eq!(request.tangent_dof_count, 0);
        assert_eq!(request.alpha, 0.0);
        assert_eq!(request.gamma0, 0.0);
        assert_eq!(
            request.requested_execution_lane,
            fullmag_fem_frequency_domain_execution_lane::FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_VALIDATION
        );
        assert!(request.frequencies_hz.is_null());
        assert_eq!(request.frequency_count, 0);
        assert!(request.output_directory.is_null());
        assert_eq!(request.write_response_fields, 0);
        assert_eq!(request.write_partial_artifacts, 0);
        assert!(request.operator_diagnostics_json.is_null());
        assert!(request.cancel_requested.is_none());
        assert!(request.cancel_user_data.is_null());
        assert!(request.progress_callback.is_none());
        assert!(request.progress_user_data.is_null());
        assert_eq!(request.tiny_validation_enabled, 0);
        assert_eq!(request.tiny_validation_tangent_dof_count, 0);
        assert!(request.tiny_validation_stiffness_matrix_row_major.is_null());
        assert!(request.tiny_validation_mass_matrix_row_major.is_null());
        assert!(request.tiny_validation_stiffness_diagonal.is_null());
        assert!(request.tiny_validation_mass_diagonal.is_null());
        assert!(request.tiny_validation_drive_real.is_null());
        assert_eq!(request.mfem_operator_enabled, 0);
        assert_eq!(request.mfem_include_zeeman, 0);
        assert!(request.mfem_equilibrium_m.is_null());
        assert!(request.mfem_h_ext_a_per_m.is_null());
        assert!(request.mfem_uniaxial_anisotropy_axis.is_null());
        assert_eq!(request.mfem_uniaxial_anisotropy_field_a_per_m, 0.0);
        assert!(request.mfem_alpha_per_node.is_null());
        assert!(request.mfem_drive_real.is_null());
        assert!(request.mfem_exchange_edges.is_null());
        assert_eq!(request.mfem_exchange_edge_count, 0);
        assert!(request.mfem_dmi_elements.is_null());
        assert_eq!(request.mfem_dmi_element_count, 0);
        assert!(request.mfem_dmi_lumped_mass.is_null());
        assert!(request.mfem_dmi_ms_field.is_null());
        assert!(request.mfem_observable_ms_field.is_null());
        assert_eq!(request.mfem_observable_ms_field_len, 0);
        assert_eq!(request.mfem_observable_uniform_ms, 0.0);
        assert!(request.tiny_validation_drive_imag.is_null());
        assert!(request.mfem_drive_imag.is_null());
        assert!(request.mfem_static_periodic_node_pairs.is_null());
        assert_eq!(request.mfem_static_periodic_node_pair_count, 0);
        assert_eq!(request.has_floquet_k_vector, 0);
        assert_eq!(request.floquet_k_vector_rad_per_m, [0.0; 3]);
        assert_eq!(
            request.phase_convention,
            fullmag_fem_frequency_domain_phase_convention::FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T
        );
        assert_eq!(
            request.drive_kind,
            fullmag_fem_frequency_domain_drive_kind::FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_UNSPECIFIED
        );
        assert_eq!(request.require_nonzero_rhs, 0);
        assert!(request.mfem_floquet_periodic_pairs.is_null());
        assert_eq!(request.mfem_floquet_periodic_pair_count, 0);
        assert_eq!(request.mfem_dmi_uniform_ms, 0.0);
        assert_eq!(request.requires_periodic_airbox_dynamic_demag, 0);
        assert_eq!(request.requires_floquet_airbox_dynamic_demag, 0);
        assert_eq!(request.magnetic_periodic_constraint_set_count, 0);
        assert_eq!(request.magnetostatic_periodic_constraint_set_count, 0);
        assert_eq!(request.periodic_airbox_delta_m_tangent_dof_count, 0);
        assert_eq!(request.periodic_airbox_delta_phi_dof_count, 0);
        assert!(request
            .periodic_airbox_magnetostatic_periodic_node_pairs
            .is_null());
        assert_eq!(
            request.periodic_airbox_magnetostatic_periodic_node_pair_count,
            0
        );
        assert_eq!(request.periodic_airbox_coupled_block_enabled, 0);
        assert_eq!(
            request.periodic_airbox_coupled_block_delta_m_tangent_dof_count,
            0
        );
        assert_eq!(request.periodic_airbox_coupled_block_delta_phi_dof_count, 0);
        assert!(request
            .periodic_airbox_coupled_block_stiffness_matrix_row_major
            .is_null());
        assert!(request
            .periodic_airbox_coupled_block_mass_matrix_row_major
            .is_null());
        assert!(request
            .periodic_airbox_coupled_block_apply_stiffness
            .is_none());
        assert!(request.periodic_airbox_coupled_block_apply_mass.is_none());
        assert!(request
            .periodic_airbox_coupled_block_apply_complex_stiffness
            .is_none());
        assert!(request
            .periodic_airbox_coupled_block_apply_complex_mass
            .is_none());
        assert!(request
            .periodic_airbox_coupled_block_operator_user_data
            .is_null());
        assert!(request.periodic_airbox_coupled_block_drive_real.is_null());
        assert!(request.periodic_airbox_coupled_block_drive_imag.is_null());
        assert!(request.mfem_apply_demag_tangent.is_none());
        assert!(request.mfem_demag_tangent_user_data.is_null());
        assert!(request.mfem_demag_tangent_matrix_row_major.is_null());

        let result = std::mem::MaybeUninit::<fullmag_fem_frequency_domain_solve_result>::zeroed();
        let result = unsafe { result.assume_init() };
        assert_eq!(
            result.status,
            fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK
        );
        assert_eq!(result.total_frequency_count, 0);
        assert_eq!(result.completed_frequency_count, 0);
        assert_eq!(result.written_frequency_point_artifacts, 0);
        assert!(result.error_message.is_null());
        assert!(result.diagnostics_json.is_null());
        assert!(result.result_json.is_null());
        assert!(result.artifact_manifest_path.is_null());
    }

    #[test]
    fn frequency_domain_driven_response_solve_abi_keeps_floquet_tail_layout() {
        type Request = fullmag_fem_frequency_domain_driven_response_request;

        let static_pair_ptr = std::mem::offset_of!(Request, mfem_static_periodic_node_pairs);
        let static_pair_count = std::mem::offset_of!(Request, mfem_static_periodic_node_pair_count);
        let has_floquet_k_vector = std::mem::offset_of!(Request, has_floquet_k_vector);
        let floquet_k_vector = std::mem::offset_of!(Request, floquet_k_vector_rad_per_m);
        let phase_convention = std::mem::offset_of!(Request, phase_convention);
        let drive_kind = std::mem::offset_of!(Request, drive_kind);
        let require_nonzero_rhs = std::mem::offset_of!(Request, require_nonzero_rhs);
        let floquet_pair_ptr = std::mem::offset_of!(Request, mfem_floquet_periodic_pairs);
        let floquet_pair_count = std::mem::offset_of!(Request, mfem_floquet_periodic_pair_count);
        let airbox_phi_pair_ptr =
            std::mem::offset_of!(Request, periodic_airbox_magnetostatic_periodic_node_pairs);
        let airbox_phi_pair_count = std::mem::offset_of!(
            Request,
            periodic_airbox_magnetostatic_periodic_node_pair_count
        );
        let mfem_apply_demag_tangent = std::mem::offset_of!(Request, mfem_apply_demag_tangent);
        let mfem_demag_tangent_user_data =
            std::mem::offset_of!(Request, mfem_demag_tangent_user_data);
        let mfem_demag_tangent_matrix =
            std::mem::offset_of!(Request, mfem_demag_tangent_matrix_row_major);
        let observable_ms_field = std::mem::offset_of!(Request, mfem_observable_ms_field);
        let observable_ms_field_len = std::mem::offset_of!(Request, mfem_observable_ms_field_len);
        let observable_uniform_ms = std::mem::offset_of!(Request, mfem_observable_uniform_ms);

        assert!(static_pair_ptr < static_pair_count);
        assert!(static_pair_count < has_floquet_k_vector);
        assert!(has_floquet_k_vector < floquet_k_vector);
        assert!(floquet_k_vector < phase_convention);
        assert!(phase_convention < drive_kind);
        assert!(drive_kind < require_nonzero_rhs);
        assert!(require_nonzero_rhs < floquet_pair_ptr);
        assert!(floquet_pair_ptr < floquet_pair_count);
        assert!(floquet_pair_count < airbox_phi_pair_ptr);
        assert!(airbox_phi_pair_ptr < airbox_phi_pair_count);
        assert!(mfem_apply_demag_tangent < mfem_demag_tangent_user_data);
        assert!(mfem_demag_tangent_user_data < mfem_demag_tangent_matrix);
        assert!(mfem_demag_tangent_matrix < observable_ms_field);
        assert!(observable_ms_field < observable_ms_field_len);
        assert!(observable_ms_field_len < observable_uniform_ms);
        assert!(
            std::mem::size_of::<fullmag_fem_frequency_domain_floquet_periodic_pair>()
                <= std::mem::size_of::<Request>()
        );
    }

    #[test]
    fn frequency_domain_driven_response_solver_option_abi_fields_and_flags_layout() {
        type Request = fullmag_fem_frequency_domain_driven_response_request;

        let abi_version_off = std::mem::offset_of!(Request, abi_version);
        let reserved_flags_off = std::mem::offset_of!(Request, reserved_contract_flags);
        let struct_size_off = std::mem::offset_of!(Request, struct_size);
        let rtol_off = std::mem::offset_of!(Request, solver_relative_tolerance);
        let atol_off = std::mem::offset_of!(Request, solver_absolute_tolerance);
        let max_iter_off = std::mem::offset_of!(Request, solver_max_iterations);
        let restart_off = std::mem::offset_of!(Request, solver_restart_iterations);
        let progress_off = std::mem::offset_of!(Request, solver_progress_interval_iterations);

        assert_eq!(reserved_flags_off, abi_version_off + 4);
        assert_eq!(struct_size_off, reserved_flags_off + 4);
        assert_eq!(rtol_off, struct_size_off + 8);
        assert_eq!(atol_off, rtol_off + 8);
        assert_eq!(max_iter_off, atol_off + 8);
        assert_eq!(restart_off, max_iter_off + 8);
        assert_eq!(progress_off, restart_off + 8);

        assert_eq!(
            pack_driven_response_contract_flags(
                FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_UNSPECIFIED,
                FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_UNSPECIFIED,
            ),
            0
        );
        let two_level = pack_driven_response_contract_flags(
            FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_TWO_LEVEL,
            FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_UNSPECIFIED,
        );
        assert_eq!(two_level, 6 << FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT);
        let packed = pack_driven_response_contract_flags(
            FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BLOCK_JACOBI,
            FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON,
        );
        assert_eq!(
            (packed & FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK)
                >> FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT,
            FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BLOCK_JACOBI
        );
        assert_eq!(
            (packed & FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK)
                >> FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_SHIFT,
            FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON
        );
    }

    #[test]
    fn frequency_domain_dmi_element_abi_exposes_tetra_payload() {
        let element = std::mem::MaybeUninit::<fullmag_fem_frequency_domain_dmi_element>::zeroed();
        let element = unsafe { element.assume_init() };
        assert_eq!(
            element.kind,
            fullmag_fem_frequency_domain_dmi_kind::FULLMAG_FEM_FREQUENCY_DOMAIN_DMI_INTERFACIAL
        );
        assert_eq!(element.node_indices, [0; 4]);
        assert_eq!(element.shape, [0.0; 4]);
        assert_eq!(element.grad_shape, [0.0; 12]);
        assert_eq!(element.weight, 0.0);
        assert_eq!(element.d, 0.0);
        assert_eq!(element.normal, [0.0; 3]);
        assert_eq!(
            fullmag_fem_frequency_domain_dmi_kind::FULLMAG_FEM_FREQUENCY_DOMAIN_DMI_BULK as i32,
            1
        );
    }

    #[test]
    fn frequency_domain_periodic_node_pair_abi_exposes_node_indices() {
        let pair =
            std::mem::MaybeUninit::<fullmag_fem_frequency_domain_periodic_node_pair>::zeroed();
        let pair = unsafe { pair.assume_init() };
        assert_eq!(pair.node_a, 0);
        assert_eq!(pair.node_b, 0);
    }

    #[test]
    fn frequency_domain_floquet_periodic_pair_abi_exposes_source_contract_metadata() {
        let pair =
            std::mem::MaybeUninit::<fullmag_fem_frequency_domain_floquet_periodic_pair>::zeroed();
        let pair = unsafe { pair.assume_init() };
        assert!(pair.pair_id.is_null());
        assert_eq!(pair.node_a, 0);
        assert_eq!(pair.node_b, 0);
        assert_eq!(pair.has_translation, 0);
        assert_eq!(pair.translation_m, [0.0; 3]);
        assert_eq!(pair.has_phase, 0);
        assert_eq!(pair.phase_rad, 0.0);
    }

    #[test]
    fn device_info_abi_exposes_gpu_memory_budget() {
        let info = std::mem::MaybeUninit::<fullmag_fem_device_info>::zeroed();
        let info = unsafe { info.assume_init() };
        assert_eq!(info.gpu_memory_free_bytes, 0);
        assert_eq!(info.gpu_memory_total_bytes, 0);
    }

    #[test]
    fn runtime_build_info_abi_exposes_versioned_mfem_identity() {
        let info = std::mem::MaybeUninit::<fullmag_fem_runtime_build_info>::zeroed();
        let info = unsafe { info.assume_init() };
        assert_eq!(info.abi_version, 0);
        assert_eq!(info.struct_size, 0);
        assert_eq!(info.mfem_version, [0; 32]);
        assert_eq!(std::mem::size_of::<fullmag_fem_runtime_build_info>(), 40);
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_runtime_build_info, abi_version),
            0
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_runtime_build_info, struct_size),
            4
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_runtime_build_info, mfem_version),
            8
        );
    }

    #[test]
    fn runtime_build_info_v2_abi_keeps_v1_layout_and_adds_hypre_identity() {
        let info = std::mem::MaybeUninit::<fullmag_fem_runtime_build_info_v2>::zeroed();
        let info = unsafe { info.assume_init() };
        assert_eq!(info.abi_version, 0);
        assert_eq!(info.struct_size, 0);
        assert_eq!(info.mfem_version, [0; 32]);
        assert_eq!(info.hypre_version, [0; 32]);
        assert_eq!(std::mem::size_of::<fullmag_fem_runtime_build_info>(), 40);
        assert_eq!(std::mem::size_of::<fullmag_fem_runtime_build_info_v2>(), 72);
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_runtime_build_info_v2, abi_version),
            0
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_runtime_build_info_v2, struct_size),
            4
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_runtime_build_info_v2, mfem_version),
            8
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_runtime_build_info_v2, hypre_version),
            40
        );
    }

    /// Verify native FEM demag timing totals are ABI-visible.
    #[test]
    fn demag_profile_abi_has_timing_fields() {
        let stats = std::mem::MaybeUninit::<fullmag_fem_step_stats>::zeroed();
        let stats = unsafe { stats.assume_init() };
        assert_eq!(stats.demag_wall_time_ns, 0);
        assert_eq!(stats.demag_assemble_wall_time_ns, 0);
        assert_eq!(stats.demag_solve_wall_time_ns, 0);
        assert_eq!(stats.demag_solver_setup_wall_time_ns, 0);
        assert_eq!(stats.demag_solver_apply_wall_time_ns, 0);
        assert_eq!(stats.demag_solver_setup_reused, 0);
        assert_eq!(stats.demag_recover_wall_time_ns, 0);
        assert_eq!(stats.demag_energy_wall_time_ns, 0);
        assert_eq!(stats.extra_energy_wall_time_ns, 0);
        assert_eq!(stats.relaxation_preconditioner_wall_time_ns, 0);
        assert_eq!(stats.relaxation_state_copy_wall_time_ns, 0);
        assert_eq!(stats.relaxation_state_upload_wall_time_ns, 0);
        assert_eq!(stats.relaxation_retraction_wall_time_ns, 0);
        assert_eq!(stats.relaxation_gradient_wall_time_ns, 0);
        assert_eq!(stats.relaxation_metric_wall_time_ns, 0);
        assert_eq!(stats.relaxation_line_search_wall_time_ns, 0);
        assert_eq!(stats.relaxation_update_wall_time_ns, 0);
        assert_eq!(stats.relaxation_preconditioner_cache_hits, 0);
        assert_eq!(stats.relaxation_preconditioner_cache_misses, 0);
        assert_eq!(stats.cpu_thread_cap_reason, 0);
        assert_eq!(
            fullmag_fem_host_thread_policy_reason::FULLMAG_FEM_HOST_THREAD_POLICY_GPU_DEFAULT_ONE
                as i32,
            4
        );
        assert_eq!(stats.demag_amg_strength_threshold, 0.0);
        assert_eq!(stats.demag_amg_strength_threshold_is_set, 0);
        assert_eq!(stats.demag_amg_max_levels, 0);
        assert_eq!(stats.demag_amg_max_levels_is_set, 0);
        assert_eq!(stats.demag_potential_order, 0);
        assert_eq!(stats.demag_potential_true_dof_count, 0);
        assert_eq!(stats.demag_variational_energy_joules, 0.0);
        assert_eq!(stats.demag_recovered_field_energy_joules, 0.0);
    }

    #[test]
    fn accepted_energy_proof_v1_has_stable_sized_layout() {
        assert_eq!(FULLMAG_FEM_ACCEPTED_ENERGY_PROOF_V1_ABI_VERSION, 1);
        assert_eq!(
            std::mem::size_of::<fullmag_fem_accepted_energy_proof_v1>(),
            48
        );
        let proof = std::mem::MaybeUninit::<fullmag_fem_accepted_energy_proof_v1>::uninit();
        let base = proof.as_ptr() as usize;
        unsafe {
            assert_eq!(
                std::ptr::addr_of!((*proof.as_ptr()).abi_version) as usize - base,
                0
            );
            assert_eq!(
                std::ptr::addr_of!((*proof.as_ptr()).struct_size) as usize - base,
                4
            );
            assert_eq!(
                std::ptr::addr_of!((*proof.as_ptr()).accepted_energy_proof_available) as usize
                    - base,
                8
            );
            assert_eq!(
                std::ptr::addr_of!((*proof.as_ptr()).armijo_increment_rhs_j) as usize - base,
                40
            );
        }
        let _take_symbol: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *mut fullmag_fem_accepted_energy_proof_v1,
        ) -> i32 = fullmag_fem_backend_take_accepted_energy_proof_v1;
    }

    /// Verify Phase 1 exposes GPU state residency metadata through C ABI.
    #[test]
    fn gpu_state_info_abi_has_residency_and_allocation_fields() {
        let info = std::mem::MaybeUninit::<fullmag_fem_gpu_state_info>::zeroed();
        let info = unsafe { info.assume_init() };
        assert_eq!(info.allocated, 0);
        assert_eq!(info.node_count, 0);
        assert_eq!(info.dof_len, 0);
        assert_eq!(info.stage_count, 0);
        assert_eq!(info.device_bytes, 0);
        assert_eq!(info.reduction_workspace_bytes, 0);
        assert_eq!(
            info.source_of_truth,
            fullmag_fem_data_residency::FULLMAG_FEM_RESIDENCY_HOST_SOURCE_OF_TRUTH
        );
    }

    /// Verify Phase 2 exposes the exchange-only GPU RK decision through C ABI.
    #[test]
    fn gpu_rk_plan_info_abi_has_exchange_only_gate_fields() {
        let info = std::mem::MaybeUninit::<fullmag_fem_gpu_rk_plan_info>::zeroed();
        let info = unsafe { info.assume_init() };
        assert_eq!(info.exchange_only_enabled, 0);
        assert_eq!(info.stage_count, 0);
        assert_eq!(info.uses_cuda_kernels, 0);
        assert_eq!(info.allows_exchange_host_sync, 0);
        assert_eq!(info.stage_exchange_device_resident, 0);
        assert_eq!(info.uses_gpu_poisson, 0);
        assert_eq!(info.exchange_operator_mode[0], 0);
        assert_eq!(info.demag_operator_mode[0], 0);
        assert_eq!(info.hypre_execution_policy[0], 0);
        assert_eq!(info.demag_residency[0], 0);
        assert_eq!(info.reason[0], 0);
    }

    #[test]
    #[rustfmt::skip]
    fn gpu_execution_receipt_v1_has_stable_layout_and_symbol() {
        use std::mem::{align_of, offset_of, size_of};

        assert_eq!(FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1, 1);
        assert_eq!(size_of::<fullmag_fem_gpu_execution_receipt_v1>(), 136);
        assert_eq!(align_of::<fullmag_fem_gpu_execution_receipt_v1>(), 8);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, abi_version), 0);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, struct_size), 4);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, execution_class), 8);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, precision), 12);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, integrator), 16);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, device_ordinal), 20);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, required_operator_mask), 24);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, resolved_device_operator_mask), 32);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, resolved_host_operator_mask), 40);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, resolved_unknown_operator_mask), 48);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, executed_device_operator_mask), 56);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, executed_host_operator_mask), 64);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, executed_unknown_operator_mask), 72);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, fallback_count), 80);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, accepted_step_count), 88);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, rejected_attempt_count), 96);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, failed_attempt_count), 104);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, hot_loop_compute_h2d_bytes), 112);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, hot_loop_compute_d2h_bytes), 120);
        assert_eq!(offset_of!(fullmag_fem_gpu_execution_receipt_v1, hot_loop_compute_host_sync_count), 128);

        let _symbol: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *mut fullmag_fem_gpu_execution_receipt_v1,
        ) -> i32 = fullmag_fem_backend_gpu_execution_receipt_v1;
    }

    #[test]
    #[rustfmt::skip]
    fn nonlinear_gpu_receipt_and_six_gpu_entrypoints_have_stable_abi() {
        use std::mem::{align_of, offset_of, size_of};
        type Receipt = fullmag_fem_nonlinear_gpu_receipt_v1;

        assert_eq!(FULLMAG_FEM_NONLINEAR_GPU_RECEIPT_ABI_V1, 1);
        assert_eq!(size_of::<Receipt>(), 128);
        assert_eq!(align_of::<Receipt>(), 8);
        assert_eq!(offset_of!(Receipt, abi_version), 0);
        assert_eq!(offset_of!(Receipt, struct_size), 4);
        assert_eq!(offset_of!(Receipt, precision), 8);
        assert_eq!(offset_of!(Receipt, compute_major), 12);
        assert_eq!(offset_of!(Receipt, compute_minor), 16);
        assert_eq!(offset_of!(Receipt, device_ordinal), 20);
        assert_eq!(offset_of!(Receipt, device_uuid), 24);
        assert_eq!(offset_of!(Receipt, kernel_count), 40);
        assert_eq!(offset_of!(Receipt, linear_solve_count), 48);
        assert_eq!(offset_of!(Receipt, h2d_bytes), 56);
        assert_eq!(offset_of!(Receipt, d2h_bytes), 64);
        assert_eq!(offset_of!(Receipt, peak_workspace_bytes), 72);
        assert_eq!(offset_of!(Receipt, fallback_count), 80);
        assert_eq!(offset_of!(Receipt, preparation_seconds), 88);
        assert_eq!(offset_of!(Receipt, assembly_seconds), 96);
        assert_eq!(offset_of!(Receipt, iteration_seconds), 104);
        assert_eq!(offset_of!(Receipt, linear_solve_seconds), 112);
        assert_eq!(offset_of!(Receipt, total_seconds), 120);

        let _conservative: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_conservative_orbit_request_v1,
            *mut f64,
            u64,
            *mut fullmag_fem_conservative_orbit_certificate_v1,
            *mut Receipt,
        ) -> i32 = fullmag_fem_backend_solve_conservative_orbit_gpu_v1;
        let _driven: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_driven_orbit_request_v1,
            fullmag_fem_driven_orbit_accepted_point_fn_v1,
            *mut c_void,
            *mut fullmag_fem_driven_orbit_summary_v1,
            *mut Receipt,
        ) -> i32 = fullmag_fem_backend_trace_driven_orbit_gpu_v1;
        type Poisson = fullmag_fem_nonlinear_gpu_poisson_v1;
        assert_eq!(FULLMAG_FEM_NONLINEAR_GPU_POISSON_ABI_V1, 1);
        assert_eq!(size_of::<Poisson>(), 40);
        assert_eq!(align_of::<Poisson>(), 8);
        assert_eq!(offset_of!(Poisson, abi_version), 0);
        assert_eq!(offset_of!(Poisson, struct_size), 4);
        assert_eq!(offset_of!(Poisson, solver), 8);
        assert_eq!(offset_of!(Poisson, reserved), 12);
        assert_eq!(offset_of!(Poisson, rhs_count), 16);
        assert_eq!(offset_of!(Poisson, max_relative_residual), 24);
        assert_eq!(offset_of!(Poisson, residual_tolerance), 32);
        let _driven_v2: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_driven_orbit_request_v1,
            fullmag_fem_driven_orbit_accepted_point_fn_v1,
            *mut c_void,
            *mut fullmag_fem_driven_orbit_summary_v1,
            *mut Receipt,
            *mut Poisson,
        ) -> i32 = fullmag_fem_backend_trace_driven_orbit_gpu_v2;
        let _autonomous_v1: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_autonomous_orbit_request_v1,
            fullmag_fem_autonomous_orbit_accepted_point_fn_v1,
            *mut c_void,
            *mut fullmag_fem_autonomous_orbit_summary_v1,
            *mut Receipt,
        ) -> i32 = fullmag_fem_backend_trace_autonomous_orbit_gpu_v1;
        let _autonomous_v2: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_autonomous_orbit_request_v1,
            fullmag_fem_autonomous_orbit_accepted_point_fn_v1,
            *mut c_void,
            *mut fullmag_fem_autonomous_orbit_summary_v1,
            *mut Receipt,
            *mut Poisson,
        ) -> i32 = fullmag_fem_backend_trace_autonomous_orbit_gpu_v2;
        let _hill: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_floquet_hill_request_v1,
            *mut f64,
            u64,
            *mut f64,
            u64,
            *mut fullmag_fem_floquet_hill_certificate_v1,
            *mut Receipt,
        ) -> i32 = fullmag_fem_backend_solve_floquet_hill_gpu_v1;
        let _dc_hill: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_floquet_hill_request_v1,
            f64,
            *mut f64,
            u64,
            *mut f64,
            u64,
            *mut fullmag_fem_floquet_hill_certificate_v1,
            *mut Receipt,
        ) -> i32 = fullmag_fem_backend_solve_dc_floquet_hill_gpu_v1;
        let _periodic_hill: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_floquet_hill_request_v1,
            *const f64,
            *mut f64,
            u64,
            *mut f64,
            u64,
            *mut fullmag_fem_floquet_hill_certificate_v1,
            *mut Receipt,
        ) -> i32 = fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v1;
        let _periodic_hill_v2: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_floquet_hill_request_v1,
            *const f64,
            *mut f64,
            u64,
            *mut f64,
            u64,
            *mut fullmag_fem_floquet_hill_certificate_v1,
            *mut Receipt,
            *mut Poisson,
        ) -> i32 = fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v2;
        let _hill_v2: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_floquet_hill_request_v1,
            *mut f64,
            u64,
            *mut f64,
            u64,
            *mut fullmag_fem_floquet_hill_certificate_v1,
            *mut Receipt,
            *mut Poisson,
        ) -> i32 = fullmag_fem_backend_solve_floquet_hill_gpu_v2;
        let _dc_hill_v2: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *const fullmag_fem_floquet_hill_request_v1,
            f64,
            *mut f64,
            u64,
            *mut f64,
            u64,
            *mut fullmag_fem_floquet_hill_certificate_v1,
            *mut Receipt,
            *mut Poisson,
        ) -> i32 = fullmag_fem_backend_solve_dc_floquet_hill_gpu_v2;
    }

    #[test]
    #[rustfmt::skip]
    fn demag_fem_bem_provenance_v1_has_stable_layout_and_symbol() {
        use std::mem::{align_of, offset_of, size_of};

        assert_eq!(FULLMAG_FEM_DEMAG_FEM_BEM_PROVENANCE_V1_ABI_VERSION, 1);
        assert_eq!(size_of::<fullmag_fem_demag_fem_bem_provenance_v1>(), 440);
        assert_eq!(align_of::<fullmag_fem_demag_fem_bem_provenance_v1>(), 8);
        assert_eq!(offset_of!(fullmag_fem_demag_fem_bem_provenance_v1, abi_version), 0);
        assert_eq!(offset_of!(fullmag_fem_demag_fem_bem_provenance_v1, struct_size), 4);
        assert_eq!(offset_of!(fullmag_fem_demag_fem_bem_provenance_v1, available), 8);
        assert_eq!(offset_of!(fullmag_fem_demag_fem_bem_provenance_v1, operator_mode), 16);
        assert_eq!(offset_of!(fullmag_fem_demag_fem_bem_provenance_v1, operator_fingerprint), 80);
        assert_eq!(offset_of!(fullmag_fem_demag_fem_bem_provenance_v1, boundary_node_count), 336);
        assert_eq!(offset_of!(fullmag_fem_demag_fem_bem_provenance_v1, max_rank), 384);
        assert_eq!(offset_of!(fullmag_fem_demag_fem_bem_provenance_v1, relative_error_estimate), 392);
        assert_eq!(offset_of!(fullmag_fem_demag_fem_bem_provenance_v1, apply_count), 432);
        let _: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *mut fullmag_fem_demag_fem_bem_provenance_v1,
        ) -> i32 = fullmag_fem_backend_demag_fem_bem_provenance_v1;
    }

    #[test]
    fn gpu_performance_snapshot_v1_has_stable_append_only_layout_and_symbol() {
        use std::mem::{align_of, offset_of, size_of};

        assert_eq!(align_of::<fullmag_fem_gpu_performance_snapshot_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fem_gpu_performance_snapshot_v1, abi_version),
            0
        );
        assert_eq!(
            offset_of!(fullmag_fem_gpu_performance_snapshot_v1, struct_size),
            4
        );
        assert_eq!(
            offset_of!(fullmag_fem_gpu_performance_snapshot_v1, available),
            8
        );
        assert_eq!(
            offset_of!(fullmag_fem_gpu_performance_snapshot_v1, completed_step),
            32
        );
        assert_eq!(
            offset_of!(
                fullmag_fem_gpu_performance_snapshot_v1,
                physical_rhs_evaluations
            ),
            80
        );
        assert_eq!(
            offset_of!(
                fullmag_fem_gpu_performance_snapshot_v1,
                accepted_rhs_evaluations
            ),
            240
        );
        assert_eq!(
            offset_of!(
                fullmag_fem_gpu_performance_snapshot_v1,
                physical_exchange_elapsed_ns
            ),
            400
        );
        assert_eq!(size_of::<fullmag_fem_gpu_performance_snapshot_v1>(), 480);
        let _symbol: unsafe extern "C" fn(
            *mut fullmag_fem_backend,
            *mut fullmag_fem_gpu_performance_snapshot_v1,
        ) -> i32 = fullmag_fem_backend_gpu_performance_snapshot_v1;
    }
}

pub const FULLMAG_FEM_PREPARED_CLOSED_LOOP_ABI_VERSION: u32 = 2;
pub const FULLMAG_FEM_PREPARED_CLOSED_LOOP_CERTIFICATE_MAX_BYTES: usize = 128 << 20;
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_prepared_closed_loop_binding_v2 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub source_revision: *const c_char,
    pub object_id: *const c_char,
    pub geometry_id: *const c_char,
    pub source_module_id: *const c_char,
    pub mesh_revision: *const c_char,
    pub topology_revision: *const c_char,
    pub mesh_digest: *const c_char,
    pub authored_input_digest: *const c_char,
    pub materials_digest: *const c_char,
    pub envelope_revision: *const c_char,
    pub envelope_digest: *const c_char,
    pub expected_prepared_execution_digest: *const c_char,
    pub stage_identity: u64,
    pub evaluation_time_s: f64,
    pub evaluated_envelope_multiplier: f64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_prepared_closed_loop_material_part_v2 {
    pub part_id: *const c_char,
    pub material_assignment_index: u32,
    pub reserved: u32,
    pub element_ordinals: *const u64,
    pub element_count: u64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_prepared_closed_loop_observation_face_v2 {
    pub face_vertex_ids: [u64; 3],
    pub part_cell_ordinal: u64,
    pub bridge_cell_ordinal: u64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_prepared_closed_loop_observation_v2 {
    pub id: *const c_char,
    pub part_id: *const c_char,
    pub selector: *const c_char,
    pub normal_convention: *const c_char,
    pub faces: *const fullmag_fem_prepared_closed_loop_observation_face_v2,
    pub face_count: u64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_prepared_closed_loop_request_v2 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub base: fullmag_fem_charge_transport_request_v1,
    pub binding: fullmag_fem_prepared_closed_loop_binding_v2,
    pub stable_vertex_identities: fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1,
    pub boundary_faces: *const fullmag_fem_steady_transport_rt0_boundary_face_v1,
    pub boundary_face_count: u64,
    pub closed_geometry: *const fullmag_fem_steady_transport_rt0_closed_geometry_closure_v1,
    pub material_assignment_count: u64,
    pub material_parts: *const fullmag_fem_prepared_closed_loop_material_part_v2,
    pub material_part_count: u64,
    pub observations: *const fullmag_fem_prepared_closed_loop_observation_v2,
    pub observation_count: u64,
    pub algebraic_relative_tolerance: f64,
    pub physical_relative_gate: f64,
    pub physical_absolute_gate_a: f64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_prepared_closed_loop_oersted_request_v2 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub rt0: fullmag_fem_prepared_closed_loop_request_v2,
    pub target_points_xyz: *const f64,
    pub target_points_xyz_len: u64,
    pub base_quadrature_order: i32,
    pub maximum_subdivision_depth: i32,
    pub absolute_tolerance_apm: f64,
    pub relative_tolerance: f64,
    pub maximum_source_target_pairs: u64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_prepared_closed_loop_source_snapshot_result_v2 {
    pub source: fullmag_fem_closed_loop_source_snapshot_result_v2,
    pub prepared_execution_digest: [c_char; 65],
    pub accepted_charge_field_digest: [c_char; 65],
    pub accepted_source_state_digest: [c_char; 65],
    pub digest_encoding_version: [c_char; 96],
    pub prepared_digest_version: [c_char; 96],
    pub accepted_charge_digest_version: [c_char; 96],
    pub accepted_source_digest_version: [c_char; 96],
    pub canonical_balance_certificate_bytes: *mut u8,
    pub canonical_balance_certificate_capacity: u64,
    pub canonical_balance_certificate_len: u64,
}
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_prepared_closed_loop_binding_v2>() == 136);
    assert!(std::mem::size_of::<fullmag_fem_prepared_closed_loop_material_part_v2>() == 32);
    assert!(std::mem::size_of::<fullmag_fem_prepared_closed_loop_observation_face_v2>() == 40);
    assert!(std::mem::size_of::<fullmag_fem_prepared_closed_loop_observation_v2>() == 48);
    assert!(std::mem::size_of::<fullmag_fem_prepared_closed_loop_request_v2>() == 640);
    assert!(std::mem::size_of::<fullmag_fem_prepared_closed_loop_oersted_request_v2>() == 704);
    assert!(std::mem::size_of::<fullmag_fem_prepared_closed_loop_source_snapshot_result_v2>() == 1336);
    assert!(std::mem::offset_of!(fullmag_fem_prepared_closed_loop_source_snapshot_result_v2, canonical_balance_certificate_bytes) == 1312);
};
extern "C" {
    pub fn fullmag_fem_solve_prepared_closed_loop_rt0_v2(request: *const fullmag_fem_prepared_closed_loop_request_v2, result: *mut fullmag_fem_steady_transport_rt0_result_v1, charge: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1, source: *mut fullmag_fem_prepared_closed_loop_source_snapshot_result_v2) -> i32;
    pub fn fullmag_fem_solve_prepared_closed_loop_rt0_oersted_v2(request: *const fullmag_fem_prepared_closed_loop_oersted_request_v2, result: *mut fullmag_fem_steady_transport_rt0_oersted_result_v1, charge: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1, quadrature: *mut fullmag_fem_direct_oersted_snapshot_result_v1, source: *mut fullmag_fem_prepared_closed_loop_source_snapshot_result_v2) -> i32;
    pub fn fullmag_fem_solve_prepared_closed_loop_rt0_oersted_observed_v1(request: *const fullmag_fem_prepared_closed_loop_oersted_request_v2, result: *mut fullmag_fem_steady_transport_rt0_oersted_result_v1, charge: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1, quadrature: *mut fullmag_fem_direct_oersted_snapshot_result_v1, source: *mut fullmag_fem_prepared_closed_loop_source_snapshot_result_v2, observer: *const fullmag_fem_antenna_operation_observer_v1) -> i32;
}

pub const FULLMAG_FEM_SURFACE_RT0_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_SURFACE_RT0_WORK_KIND_COUNT: usize = 14;
pub const FULLMAG_FEM_SURFACE_RT0_PROFILE_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_SURFACE_RT0_PROFILE_PHASE_COUNT: usize = 9;
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_surface_rt0_profile_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub available: u64,
    pub accounting_issue: u64,
    pub operator_wall_time_ns: u64,
    pub phase_wall_time_ns: [u64; 9],
}
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_surface_rt0_profile_result_v1>() == 112);
    assert!(std::mem::offset_of!(fullmag_fem_surface_rt0_profile_result_v1, phase_wall_time_ns) == 40);
};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_surface_rt0_work_limits_v1 {
    pub total: [u64; 14],
    pub per_target: [u64; 14],
    pub maximum_raw_integer_bits: u64,
    pub maximum_reduced_fraction_bits: u64,
    pub maximum_lifetime_peak_rss_bytes: u64,
    pub guard_interval_events: u64,
    pub maximum_total_seconds: f64,
    pub maximum_target_seconds: f64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_surface_rt0_tolerances_v1 {
    pub absolute_field_apm: f64,
    pub relative_field: f64,
    pub cancellation_floor_apm: f64,
    pub scalar_relative_80: f64,
    pub scalar_relative_120: f64,
    pub angle_relative_80: f64,
    pub angle_relative_120: f64,
    pub binary_scalar_epsilon_factor: f64,
    pub binary_roundoff_epsilon_factor: f64,
    pub binary_cancellation_limit: f64,
    pub highprecision_cancellation_limit: f64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_surface_rt0_options_v1 {
    pub work_limits: fullmag_fem_surface_rt0_work_limits_v1,
    pub tolerances: fullmag_fem_surface_rt0_tolerances_v1,
    pub policy_version: *const c_char,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_prepared_closed_loop_rt0_surface_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub rt0: fullmag_fem_prepared_closed_loop_request_v2,
    pub target_points_xyz: *const f64,
    pub target_points_xyz_len: u64,
    pub options: fullmag_fem_surface_rt0_options_v1,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_prepared_closed_loop_rt0_surface_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub rt0: fullmag_fem_steady_transport_rt0_result_v1,
    pub h_xyz_apm: *mut f64,
    pub h_xyz_apm_capacity: u64,
    pub h_xyz_apm_len: u64,
    pub evidence_json: *mut u8,
    pub evidence_json_capacity: u64,
    pub evidence_json_len: u64,
    pub error_message: [c_char; 256],
}
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_surface_rt0_work_limits_v1>() == 272);
    assert!(std::mem::size_of::<fullmag_fem_surface_rt0_tolerances_v1>() == 88);
    assert!(std::mem::size_of::<fullmag_fem_surface_rt0_options_v1>() == 368);
    assert!(std::mem::size_of::<fullmag_fem_prepared_closed_loop_rt0_surface_request_v1>() == 1040);
    assert!(std::mem::size_of::<fullmag_fem_prepared_closed_loop_rt0_surface_result_v1>() == 2072);
    assert!(std::mem::offset_of!(fullmag_fem_prepared_closed_loop_rt0_surface_result_v1, evidence_json) == 1792);
};
extern "C" {
    pub fn fullmag_fem_solve_prepared_closed_loop_rt0_surface_v1(
        request: *const fullmag_fem_prepared_closed_loop_rt0_surface_request_v1,
        result: *mut fullmag_fem_prepared_closed_loop_rt0_surface_result_v1,
        charge: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
        source: *mut fullmag_fem_prepared_closed_loop_source_snapshot_result_v2,
    ) -> i32;
    pub fn fullmag_fem_solve_prepared_closed_loop_rt0_surface_profiled_v1(
        request: *const fullmag_fem_prepared_closed_loop_rt0_surface_request_v1,
        result: *mut fullmag_fem_prepared_closed_loop_rt0_surface_result_v1,
        charge: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
        source: *mut fullmag_fem_prepared_closed_loop_source_snapshot_result_v2,
        profile: *mut fullmag_fem_surface_rt0_profile_result_v1,
    ) -> i32;
}

/// Optional operation observer; no physical state or field payload.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_antenna_operation_progress_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub phase: u32,
    pub reserved: u32,
    pub completed_targets: u64,
    pub total_targets: u64,
    pub source_cells: u64,
    pub elapsed_seconds: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct fullmag_fem_antenna_operation_observer_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub callback: Option<unsafe extern "C" fn(*mut c_void, *const fullmag_fem_antenna_operation_progress_v1)>,
    pub user_data: *mut c_void,
}
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_antenna_operation_progress_v1>() == 56);
    assert!(std::mem::size_of::<fullmag_fem_antenna_operation_observer_v1>() == 32);
};
extern "C" {
    pub fn fullmag_fem_solve_prepared_closed_loop_rt0_surface_observed_v1(
        request: *const fullmag_fem_prepared_closed_loop_rt0_surface_request_v1,
        result: *mut fullmag_fem_prepared_closed_loop_rt0_surface_result_v1,
        charge: *mut fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1,
        source: *mut fullmag_fem_prepared_closed_loop_source_snapshot_result_v2,
        profile: *mut fullmag_fem_surface_rt0_profile_result_v1,
        observer: *const fullmag_fem_antenna_operation_observer_v1,
    ) -> i32;
}

// Additive H-only kernel input. Durable source authentication remains above FFI.
pub const FULLMAG_FEM_FROZEN_RT0_SURFACE_ABI_VERSION: u32 = 1;
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frozen_rt0_element_v1 {
    pub vertices_m: [f64; 12],
    pub signed_coefficients_a: [f64; 4],
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frozen_rt0_surface_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub execution_lane: fullmag_fem_steady_transport_execution_lane,
    pub reserved: u32,
    pub source: *const fullmag_fem_frozen_rt0_element_v1,
    pub source_count: u64,
    pub target_points_xyz: *const f64,
    pub target_points_xyz_len: u64,
    pub source_view_identity_digest: *const c_char,
    pub accepted_source_state_digest: *const c_char,
    pub options: fullmag_fem_surface_rt0_options_v1,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frozen_rt0_surface_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub h_xyz_apm: *mut f64,
    pub h_xyz_apm_capacity: u64,
    pub h_xyz_apm_len: u64,
    pub evidence_json: *mut u8,
    pub evidence_json_capacity: u64,
    pub evidence_json_len: u64,
    pub error_message: [c_char; 256],
}
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_frozen_rt0_element_v1>() == 128);
    assert!(std::mem::size_of::<fullmag_fem_frozen_rt0_surface_request_v1>() == 440);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_surface_request_v1, source) == 24);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_surface_request_v1, target_points_xyz) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_surface_request_v1, source_view_identity_digest) == 56);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_surface_request_v1, accepted_source_state_digest) == 64);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_surface_request_v1, options) == 72);
    assert!(std::mem::size_of::<fullmag_fem_frozen_rt0_surface_result_v1>() == 320);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_surface_result_v1, evidence_json) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_surface_result_v1, error_message) == 64);
};
extern "C" {
    pub fn fullmag_fem_evaluate_frozen_rt0_surface_observed_v1(
        request: *const fullmag_fem_frozen_rt0_surface_request_v1,
        result: *mut fullmag_fem_frozen_rt0_surface_result_v1,
        profile: *mut fullmag_fem_surface_rt0_profile_result_v1,
        observer: *const fullmag_fem_antenna_operation_observer_v1,
    ) -> i32;
}

pub const FULLMAG_FEM_FROZEN_RT0_DIRECT_ABI_VERSION: u32 = 1;
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frozen_rt0_direct_request_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub execution_lane: fullmag_fem_steady_transport_execution_lane,
    pub reserved: u32,
    pub source: *const fullmag_fem_frozen_rt0_element_v1,
    pub source_count: u64,
    pub target_points_xyz: *const f64,
    pub target_points_xyz_len: u64,
    pub base_quadrature_order: i32,
    pub maximum_subdivision_depth: i32,
    pub absolute_tolerance_apm: f64,
    pub relative_tolerance: f64,
    pub maximum_source_target_pairs: u64,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_frozen_rt0_direct_result_v1 {
    pub abi_version: u32,
    pub reserved_flags: u32,
    pub struct_size: u64,
    pub target_records: *mut fullmag_fem_direct_oersted_target_record_v1,
    pub target_records_capacity: u64,
    pub target_records_len: u64,
    pub source_target_pairs: u64,
    pub refined_pairs: u64,
    pub unconverged_pair_count: u64,
    pub maximum_pair_error_apm: f64,
    pub kernel_evaluations: u64,
    pub ledger_leaf_visits: u64,
    pub base_quadrature_order: i32,
    pub maximum_subdivision_depth: i32,
    pub absolute_tolerance_apm: f64,
    pub relative_tolerance: f64,
    pub relative_scale_floor_apm: f64,
    pub maximum_source_target_pairs: u64,
    pub maximum_final_leaves_per_target: u64,
    pub maximum_kernel_evaluations: u64,
    pub maximum_ledger_leaf_visits: u64,
    pub error_message: [c_char; 256],
}
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_frozen_rt0_direct_request_v1>() == 88);
    assert!(std::mem::align_of::<fullmag_fem_frozen_rt0_direct_request_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_direct_request_v1, source) == 24);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_direct_request_v1, target_points_xyz) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_direct_request_v1, base_quadrature_order) == 56);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_direct_request_v1, maximum_source_target_pairs) == 80);
    assert!(std::mem::size_of::<fullmag_fem_frozen_rt0_direct_result_v1>() == 408);
    assert!(std::mem::align_of::<fullmag_fem_frozen_rt0_direct_result_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_direct_result_v1, target_records) == 16);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_direct_result_v1, source_target_pairs) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_direct_result_v1, base_quadrature_order) == 88);
    assert!(std::mem::offset_of!(fullmag_fem_frozen_rt0_direct_result_v1, error_message) == 152);
};
extern "C" {
    pub fn fullmag_fem_evaluate_frozen_rt0_direct_observed_v1(
        request: *const fullmag_fem_frozen_rt0_direct_request_v1,
        result: *mut fullmag_fem_frozen_rt0_direct_result_v1,
        observer: *const fullmag_fem_antenna_operation_observer_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_create_with_nm_markers_v1(
        plan: *const fullmag_fem_plan_desc_v4,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
        non_magnetic_solid_markers: *const u32,
        non_magnetic_solid_marker_count: u64,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_create_v6_with_nm_markers_v1(
        plan: *const fullmag_fem_plan_desc_v5,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
        non_magnetic_solid_markers: *const u32,
        non_magnetic_solid_marker_count: u64,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_create_v6_with_mtj_ties_v1(
        plan: *const fullmag_fem_plan_desc_v5,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
        non_magnetic_solid_markers: *const u32,
        non_magnetic_solid_marker_count: u64,
        scalar_potential_tie_pairs: *const u32,
        scalar_potential_tie_pair_count: u64,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_create_v7_with_nm_markers_v1(
        plan: *const fullmag_fem_plan_desc_v6,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
        non_magnetic_solid_markers: *const u32,
        non_magnetic_solid_marker_count: u64,
    ) -> *mut fullmag_fem_backend;
    pub fn fullmag_fem_backend_create_v7_with_mtj_ties_v1(
        plan: *const fullmag_fem_plan_desc_v6,
        adaptive_config: *const fullmag_fem_adaptive_config_v2,
        non_magnetic_solid_markers: *const u32,
        non_magnetic_solid_marker_count: u64,
        scalar_potential_tie_pairs: *const u32,
        scalar_potential_tie_pair_count: u64,
    ) -> *mut fullmag_fem_backend;
}

pub const FULLMAG_FEM_MANAGED_OPENMPI_CONFIG_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_env_default_kv_v1 {
    pub key: *const c_char,
    pub value: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_managed_openmpi_config_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub defaults: *const fullmag_fem_env_default_kv_v1,
    pub default_count: u64,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_env_default_kv_v1>() == 16);
    assert!(std::mem::align_of::<fullmag_fem_env_default_kv_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_env_default_kv_v1, key) == 0);
    assert!(std::mem::offset_of!(fullmag_fem_env_default_kv_v1, value) == 8);
    assert!(std::mem::size_of::<fullmag_fem_managed_openmpi_config_v1>() == 24);
    assert!(std::mem::align_of::<fullmag_fem_managed_openmpi_config_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_managed_openmpi_config_v1, abi_version) == 0);
    assert!(std::mem::offset_of!(fullmag_fem_managed_openmpi_config_v1, struct_size) == 4);
    assert!(std::mem::offset_of!(fullmag_fem_managed_openmpi_config_v1, defaults) == 8);
    assert!(std::mem::offset_of!(fullmag_fem_managed_openmpi_config_v1, default_count) == 16);
};

extern "C" {
    pub fn fullmag_fem_configure_managed_openmpi_v1(
        config: *const fullmag_fem_managed_openmpi_config_v1,
    ) -> i32;
}

pub const FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MECHANICS_V21_TELEMETRY_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_region_v21_physics_v1 {
    pub cell_marker: u32,
    pub include_barnett_gyromagnetic: u32,
    pub include_shape_rotation: u32,
    pub reserved0: u32,
    pub shape_normal_lab: [f64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mechanics_v21_ext_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub use_taylor_hood_p2_p1: u32,
    pub reserved0: u32,
    pub region_physics: *const fullmag_fem_region_v21_physics_v1,
    pub region_physics_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mechanics_v21_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub taylor_hood_active: u32,
    pub barnett_active: u32,
    pub shape_rotation_active: u32,
    pub reserved0: u32,
    pub displacement_dofs: u64,
    pub pressure_dofs: u64,
    pub max_pressure_residual_rel: f64,
}

impl Default for fullmag_fem_mechanics_v21_telemetry_v1 {
    fn default() -> Self {
        Self {
            abi_version: FULLMAG_FEM_MECHANICS_V21_TELEMETRY_ABI_VERSION,
            struct_size: std::mem::size_of::<Self>() as u32,
            taylor_hood_active: 0,
            barnett_active: 0,
            shape_rotation_active: 0,
            reserved0: 0,
            displacement_dofs: 0,
            pressure_dofs: 0,
            max_pressure_residual_rel: 0.0,
        }
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_region_v21_physics_v1>() == 40);
    assert!(std::mem::align_of::<fullmag_fem_region_v21_physics_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_region_v21_physics_v1, shape_normal_lab) == 16);
    assert!(std::mem::size_of::<fullmag_fem_mechanics_v21_ext_v1>() == 32);
    assert!(std::mem::align_of::<fullmag_fem_mechanics_v21_ext_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_v21_ext_v1, region_physics) == 16);
    assert!(std::mem::size_of::<fullmag_fem_mechanics_v21_telemetry_v1>() == 48);
    assert!(std::mem::align_of::<fullmag_fem_mechanics_v21_telemetry_v1>() == 8);
    assert!(
        std::mem::offset_of!(fullmag_fem_mechanics_v21_telemetry_v1, displacement_dofs) == 24
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_mechanics_v21_telemetry_v1,
            max_pressure_residual_rel
        ) == 40
    );
};

extern "C" {
    pub fn fullmag_fem_backend_configure_mechanics_v21_v1(
        handle: *mut fullmag_fem_backend,
        desc: *const fullmag_fem_mechanics_desc_v1,
        ext: *const fullmag_fem_mechanics_ext_v1,
        v21: *const fullmag_fem_mechanics_v21_ext_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_get_mechanics_v21_telemetry_v1(
        handle: *mut fullmag_fem_backend,
        out_telemetry: *mut fullmag_fem_mechanics_v21_telemetry_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_coupled_magnon_polaron_v21_v1(
        desc: *const fullmag_fem_magnon_polaron_desc_v1,
        ext: *const fullmag_fem_magnon_polaron_ext_v1,
        v21: *const fullmag_fem_mechanics_v21_ext_v1,
        out: *mut fullmag_fem_magnon_polaron_result_v1,
        out_max_cudss_pivots: *mut i32,
        out_branch_ids: *mut u32,
        branch_id_capacity: u64,
        out_tracking_omega_ref_rad_s: *mut f64,
        out_strain: *mut f64,
        out_stress: *mut f64,
        tensor_capacity: u64,
    ) -> i32;
}

pub const FULLMAG_FEM_MECHANICS_V22_EXT_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MECHANICS_V22_TELEMETRY_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_KINEMATICS_SMALL_STRAIN: u32 = 0;
pub const FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE: u32 = 1;
pub const FULLMAG_FEM_CONSTITUTIVE_SVK: u32 = 0;
pub const FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN: u32 = 1;
pub const FULLMAG_FEM_MECH_FIELD_GL_STRAIN: u32 = 12;
pub const FULLMAG_FEM_MECH_FIELD_PK2_STRESS: u32 = 13;
pub const FULLMAG_FEM_MECH_FIELD_PK1_STRESS: u32 = 14;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_region_v22_kinematics_v1 {
    pub cell_marker: u32,
    pub kinematics: u32,
    pub constitutive_model: u32,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_schoenberg_interface_v1 {
    pub cell_marker_a: u32,
    pub cell_marker_b: u32,
    pub interface_facet_marker: u32,
    pub reserved0: u32,
    pub normal_lab: [f64; 3],
    pub tangent1_lab: [f64; 3],
    pub tangent2_lab: [f64; 3],
    pub k_principal_pa_per_m: [f64; 3],
    pub d_principal_pa_s_per_m: [f64; 3],
    pub k_lab_upper6_pa_per_m: [f64; 6],
    pub d_lab_upper6_pa_s_per_m: [f64; 6],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mechanics_v22_ext_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub kinematics: u32,
    pub newton_max_iterations: u32,
    pub load_steps: u32,
    pub enable_taylor_hood_spectral: u32,
    pub newton_rtol: f64,
    pub newton_atol: f64,
    pub region_kinematics: *const fullmag_fem_region_v22_kinematics_v1,
    pub region_kinematics_count: u64,
    pub interfaces: *const fullmag_fem_schoenberg_interface_v1,
    pub interface_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mechanics_v22_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub green_lagrange_active: u32,
    pub schoenberg_interface_count: u32,
    pub last_newton_iterations: u32,
    pub total_newton_iterations: u32,
    pub split_interface_dof_count: u64,
    pub last_newton_rel_residual: f64,
    pub interface_energy_j: f64,
    pub min_deformation_jacobian: f64,
    pub max_green_lagrange_strain: f64,
}

impl Default for fullmag_fem_mechanics_v22_telemetry_v1 {
    fn default() -> Self {
        Self {
            abi_version: FULLMAG_FEM_MECHANICS_V22_TELEMETRY_ABI_VERSION,
            struct_size: std::mem::size_of::<Self>() as u32,
            green_lagrange_active: 0,
            schoenberg_interface_count: 0,
            last_newton_iterations: 0,
            total_newton_iterations: 0,
            split_interface_dof_count: 0,
            last_newton_rel_residual: 0.0,
            interface_energy_j: 0.0,
            min_deformation_jacobian: 1.0,
            max_green_lagrange_strain: 0.0,
        }
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_region_v22_kinematics_v1>() == 16);
    assert!(std::mem::align_of::<fullmag_fem_region_v22_kinematics_v1>() == 4);
    assert!(std::mem::offset_of!(fullmag_fem_region_v22_kinematics_v1, constitutive_model) == 8);

    assert!(std::mem::size_of::<fullmag_fem_schoenberg_interface_v1>() == 232);
    assert!(std::mem::align_of::<fullmag_fem_schoenberg_interface_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_schoenberg_interface_v1, normal_lab) == 16);
    assert!(
        std::mem::offset_of!(fullmag_fem_schoenberg_interface_v1, k_principal_pa_per_m) == 88
    );
    assert!(
        std::mem::offset_of!(fullmag_fem_schoenberg_interface_v1, k_lab_upper6_pa_per_m) == 136
    );
    assert!(
        std::mem::offset_of!(fullmag_fem_schoenberg_interface_v1, d_lab_upper6_pa_s_per_m) == 184
    );

    assert!(std::mem::size_of::<fullmag_fem_mechanics_v22_ext_v1>() == 72);
    assert!(std::mem::align_of::<fullmag_fem_mechanics_v22_ext_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_v22_ext_v1, newton_rtol) == 24);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_v22_ext_v1, region_kinematics) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_v22_ext_v1, interfaces) == 56);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_v22_ext_v1, interface_count) == 64);

    assert!(std::mem::size_of::<fullmag_fem_mechanics_v22_telemetry_v1>() == 64);
    assert!(std::mem::align_of::<fullmag_fem_mechanics_v22_telemetry_v1>() == 8);
    assert!(
        std::mem::offset_of!(
            fullmag_fem_mechanics_v22_telemetry_v1,
            split_interface_dof_count
        ) == 24
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_mechanics_v22_telemetry_v1,
            last_newton_rel_residual
        ) == 32
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fem_mechanics_v22_telemetry_v1,
            max_green_lagrange_strain
        ) == 56
    );
};

extern "C" {
    pub fn fullmag_fem_backend_configure_mechanics_v22_v1(
        handle: *mut fullmag_fem_backend,
        desc: *const fullmag_fem_mechanics_desc_v1,
        ext: *const fullmag_fem_mechanics_ext_v1,
        v21: *const fullmag_fem_mechanics_v21_ext_v1,
        v22: *const fullmag_fem_mechanics_v22_ext_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_get_mechanics_v22_telemetry_v1(
        handle: *mut fullmag_fem_backend,
        out_telemetry: *mut fullmag_fem_mechanics_v22_telemetry_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_coupled_magnon_polaron_v22_v1(
        desc: *const fullmag_fem_magnon_polaron_desc_v1,
        ext: *const fullmag_fem_magnon_polaron_ext_v1,
        v21: *const fullmag_fem_mechanics_v21_ext_v1,
        v22: *const fullmag_fem_mechanics_v22_ext_v1,
        out: *mut fullmag_fem_magnon_polaron_result_v1,
        out_max_cudss_pivots: *mut i32,
        out_branch_ids: *mut u32,
        branch_id_capacity: u64,
        out_tracking_omega_ref_rad_s: *mut f64,
        out_strain: *mut f64,
        out_stress: *mut f64,
        tensor_capacity: u64,
    ) -> i32;
}

pub const FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MECHANICS_PIEZO_TELEMETRY_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MECH_FIELD_PHI_E: u32 = 15;
pub const FULLMAG_FEM_MECH_FIELD_E_FIELD: u32 = 16;
pub const FULLMAG_FEM_MECH_FIELD_D_FIELD: u32 = 17;

pub const FULLMAG_FEM_ELECTRIC_BC_OPEN_CIRCUIT: u32 = 0;
pub const FULLMAG_FEM_ELECTRIC_BC_GROUNDED: u32 = 1;
pub const FULLMAG_FEM_ELECTRIC_BC_DIRICHLET_POTENTIAL: u32 = 2;
pub const FULLMAG_FEM_ELECTRIC_BC_FLOATING_ELECTRODE: u32 = 3;
pub const FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE: u32 = 4;

pub const FULLMAG_FEM_PIEZO_GAUSS_SOLVER_AUTO: u32 = 0;
pub const FULLMAG_FEM_PIEZO_GAUSS_SOLVER_DIRECT: u32 = 1;
pub const FULLMAG_FEM_PIEZO_GAUSS_SOLVER_PCG: u32 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_region_piezo_v1 {
    pub cell_marker: u32,
    pub piezo_active: u32,
    pub e_voigt_lab_c_m2: [f64; 18],
    pub epsilon_s_lab_upper: [f64; 6],
    pub free_charge_density_c_m3: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_electric_bc_desc_v1 {
    pub facet_marker: u32,
    pub kind: u32,
    pub face_mask: u32,
    pub region_marker: u32,
    pub electrode_index: u32,
    pub finger_pairs: u32,
    pub bipolar: u32,
    pub env_kind: u32,
    pub env_table_offset: u32,
    pub env_table_count: u32,
    pub env_interp_extrap: u32,
    pub reserved0: u32,
    pub voltage_v: f64,
    pub voltage_phasor_re_im: [f64; 2],
    pub total_charge_c: f64,
    pub center_m: [f64; 3],
    pub direction_unit: [f64; 3],
    pub pitch_m: f64,
    pub metallization_ratio: f64,
    pub aperture_m: f64,
    pub frequency_hz: f64,
    pub phase_rad: f64,
    pub env_params: [f64; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mechanics_piezo_ext_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub potential_order: u32,
    pub floating_electrode_count: u32,
    pub gauss_solver_policy: u32,
    pub reserved0: u32,
    pub gauss_rel_tol: f64,
    pub gauss_abs_tol: f64,
    pub region_piezo: *const fullmag_fem_region_piezo_v1,
    pub region_piezo_count: u64,
    pub electric_bcs: *const fullmag_fem_electric_bc_desc_v1,
    pub electric_bc_count: u64,
    pub env_times_s: *const f64,
    pub env_values: *const f64,
    pub env_table_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_mechanics_piezo_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub piezo_active: u32,
    pub potential_order: u32,
    pub potential_dofs: u64,
    pub floating_electrode_dofs: u64,
    pub e_elec_j: f64,
    pub h_piezo_j: f64,
    pub gauss_residual_norm: f64,
    pub max_abs_phi_e_v: f64,
}

impl Default for fullmag_fem_mechanics_piezo_telemetry_v1 {
    fn default() -> Self {
        Self {
            abi_version: FULLMAG_FEM_MECHANICS_PIEZO_TELEMETRY_ABI_VERSION,
            struct_size: std::mem::size_of::<Self>() as u32,
            piezo_active: 0,
            potential_order: 0,
            potential_dofs: 0,
            floating_electrode_dofs: 0,
            e_elec_j: 0.0,
            h_piezo_j: 0.0,
            gauss_residual_norm: 0.0,
            max_abs_phi_e_v: 0.0,
        }
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_region_piezo_v1>() == 208);
    assert!(std::mem::align_of::<fullmag_fem_region_piezo_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_region_piezo_v1, e_voigt_lab_c_m2) == 8);
    assert!(std::mem::offset_of!(fullmag_fem_region_piezo_v1, epsilon_s_lab_upper) == 152);
    assert!(std::mem::offset_of!(fullmag_fem_region_piezo_v1, free_charge_density_c_m3) == 200);

    assert!(std::mem::size_of::<fullmag_fem_electric_bc_desc_v1>() == 200);
    assert!(std::mem::align_of::<fullmag_fem_electric_bc_desc_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_electric_bc_desc_v1, voltage_v) == 48);
    assert!(std::mem::offset_of!(fullmag_fem_electric_bc_desc_v1, total_charge_c) == 72);
    assert!(std::mem::offset_of!(fullmag_fem_electric_bc_desc_v1, pitch_m) == 128);
    assert!(std::mem::offset_of!(fullmag_fem_electric_bc_desc_v1, env_params) == 168);

    assert!(std::mem::size_of::<fullmag_fem_mechanics_piezo_ext_v1>() == 96);
    assert!(std::mem::align_of::<fullmag_fem_mechanics_piezo_ext_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_piezo_ext_v1, gauss_rel_tol) == 24);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_piezo_ext_v1, region_piezo) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_piezo_ext_v1, electric_bcs) == 56);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_piezo_ext_v1, env_table_len) == 88);

    assert!(std::mem::size_of::<fullmag_fem_mechanics_piezo_telemetry_v1>() == 64);
    assert!(std::mem::align_of::<fullmag_fem_mechanics_piezo_telemetry_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_piezo_telemetry_v1, potential_dofs) == 16);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_piezo_telemetry_v1, e_elec_j) == 32);
    assert!(std::mem::offset_of!(fullmag_fem_mechanics_piezo_telemetry_v1, max_abs_phi_e_v) == 56);
};

extern "C" {
    pub fn fullmag_fem_backend_configure_mechanics_piezo_v1(
        handle: *mut fullmag_fem_backend,
        desc: *const fullmag_fem_mechanics_desc_v1,
        ext: *const fullmag_fem_mechanics_ext_v1,
        piezo: *const fullmag_fem_mechanics_piezo_ext_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_get_mechanics_piezo_telemetry_v1(
        handle: *mut fullmag_fem_backend,
        out_telemetry: *mut fullmag_fem_mechanics_piezo_telemetry_v1,
    ) -> i32;
    pub fn fullmag_fem_solve_coupled_magnon_polaron_piezo_v1(
        desc: *const fullmag_fem_magnon_polaron_desc_v1,
        ext: *const fullmag_fem_magnon_polaron_ext_v1,
        piezo: *const fullmag_fem_mechanics_piezo_ext_v1,
        out: *mut fullmag_fem_magnon_polaron_result_v1,
        out_max_cudss_pivots: *mut i32,
        out_branch_ids: *mut u32,
        branch_id_capacity: u64,
        out_tracking_omega_ref_rad_s: *mut f64,
        out_phi_e_re_im: *mut f64,
        phi_e_capacity: u64,
        out_strain: *mut f64,
        out_stress: *mut f64,
        tensor_capacity: u64,
    ) -> i32;
}

pub const FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fem_waveguide_orbit_request_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub harmonics: u32,
    pub phase_samples: u32,
    pub validation_samples: u32,
    pub seed_phase_count: u32,
    pub node_count: u64,
    pub triangle_count: u64,
    pub outer_dirichlet_edge_count: u64,
    pub nodes_uv_m: *const f64,
    pub triangle_nodes: *const u32,
    pub magnetic_element_mask: *const u8,
    pub outer_dirichlet_edges: *const u32,
    pub saturation_magnetization_a_per_m_by_element: *const f64,
    pub exchange_a_j_per_m_by_element: *const f64,
    pub uniaxial_k1_j_per_m3_by_element: *const f64,
    pub uniaxial_axis_xyz_by_element: *const f64,
    pub frame_e_u_xyz: [f64; 3],
    pub frame_e_v_xyz: [f64; 3],
    pub frame_axis_xyz: [f64; 3],
    pub bias_field_a_per_m_xyz: [f64; 3],
    pub wave_number_rad_per_m: f64,
    pub gamma0_m_per_a_s: f64,
    pub demag_enabled: i32,
    pub reference_m_xyz: *const f64,
    pub reference_len: u64,
    pub seed_m_xyz: *const f64,
    pub seed_len: u64,
    pub frequency_seed_rad_s: f64,
    pub action_target_j_s_per_m: f64,
    pub llg_residual_rtol: f64,
    pub interrupt_poll: fullmag_fem_interrupt_poll_fn,
    pub interrupt_user_data: *mut c_void,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fem_waveguide_orbit_certificate_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub harmonics: u32,
    pub phase_samples: u32,
    pub validation_samples: u32,
    pub output_phase_count: u32,
    pub angular_frequency_rad_s: f64,
    pub action_j_s_per_m: f64,
    pub relative_llg_residual: f64,
    pub projected_residual: f64,
    pub unfolding_parameter: f64,
}

pub const FULLMAG_FEM_CONSERVATIVE_ORBIT_ABI_V1: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fullmag_fem_conservative_orbit_request_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub harmonics: u32,
    pub phase_samples: u32,
    pub validation_samples: u32,
    pub seed_phase_count: u32,
    pub reference_m_xyz: *const f64,
    pub reference_len: u64,
    pub seed_m_xyz: *const f64,
    pub seed_len: u64,
    pub frequency_seed_rad_s: f64,
    pub action_target_j_s: f64,
    pub llg_residual_rtol: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct fullmag_fem_conservative_orbit_certificate_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub harmonics: u32,
    pub phase_samples: u32,
    pub validation_samples: u32,
    pub output_phase_count: u32,
    pub angular_frequency_rad_s: f64,
    pub action_j_s: f64,
    pub relative_llg_residual: f64,
    pub projected_residual: f64,
    pub unfolding_parameter: f64,
}

pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_ABI_V1: u32 = 1;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_ABI_V1: u32 = 1;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_SUMMARY_ABI_V1: u32 = 1;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_CONTINUE: i32 = 0;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_ERROR: i32 = 1;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SINGLE_FIXED_CURRENT: u32 = 1;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_FIRST_CURRENT_ANCHOR: u32 = 2;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SECOND_CURRENT_ANCHOR: u32 = 3;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_PALC_CORRECTOR: u32 = 4;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_COMPLETED: u32 = 0;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CANCELLED: u32 = 1;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CALLBACK_FAILED: u32 = 2;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_INCOMPLETE: u32 = 3;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_INVALID_INPUT: u32 = 4;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_SUCCESS: u32 = 0;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_INVALID_INPUT: u32 = 1;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_CANCELLED: u32 = 2;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_CALLBACK_FAILED: u32 = 3;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_NONLINEAR_FAILED: u32 = 4;
pub const FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_RESIDUAL_REJECTED: u32 = 5;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fullmag_fem_autonomous_orbit_request_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub precision: u32,
    pub harmonics: u32,
    pub seed_phase_count: u32,
    pub phase_samples: u32,
    pub validation_samples: u32,
    pub output_phase_count: u32,
    pub max_iterations: u32,
    pub max_branch_steps: u32,
    pub node_count: u64,
    pub reference_m_xyz: *const f64,
    pub reference_len: u64,
    pub first_seed_m_xyz: *const f64,
    pub first_seed_len: u64,
    pub second_seed_m_xyz: *const f64,
    pub second_seed_len: u64,
    pub first_current_density_a_per_m2: f64,
    pub first_frequency_seed_rad_s: f64,
    pub second_current_density_a_per_m2: f64,
    pub second_frequency_seed_rad_s: f64,
    pub newton_rtol: f64,
    pub llgs_residual_rtol: f64,
    pub power_balance_rtol: f64,
    pub initial_arc_step: f64,
    pub min_arc_step: f64,
    pub max_arc_step: f64,
    pub physics_fingerprint_sha256: [u8; 32],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct fullmag_fem_autonomous_orbit_point_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub point_kind: u32,
    pub current_direction: i32,
    pub fundamental_period_verified: u32,
    pub harmonics: u32,
    pub phase_samples: u32,
    pub validation_samples: u32,
    pub output_phase_count: u32,
    pub reserved0: u32,
    pub point_index: u64,
    pub accepted_palc_step: u64,
    pub node_count: u64,
    pub active_spin_count: u64,
    pub attempt_count: u64,
    pub retry_count: u64,
    pub accepted_arc_step: f64,
    pub cumulative_arclength: f64,
    pub angular_frequency_rad_s: f64,
    pub current_density_a_per_m2: f64,
    pub frequency_scale_rad_s: f64,
    pub current_scale_a_per_m2: f64,
    pub relative_llgs_residual: f64,
    pub maximum_relative_tangency_tau: f64,
    pub projected_residual: f64,
    pub gilbert_work_power_w: f64,
    pub current_work_power_w: f64,
    pub relative_power_imbalance: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct fullmag_fem_autonomous_orbit_summary_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub branch_status: u32,
    pub last_solver_status: u32,
    pub accepted_point_count: u64,
    pub accepted_palc_step_count: u64,
    pub retry_count: u64,
    pub has_certified_point: u32,
    pub reserved: u32,
    pub last_angular_frequency_rad_s: f64,
    pub last_current_density_a_per_m2: f64,
    pub last_accepted_arc_step: f64,
    pub next_arc_step: f64,
    pub cumulative_arclength: f64,
}

pub type fullmag_fem_autonomous_orbit_accepted_point_fn_v1 = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        point: *const fullmag_fem_autonomous_orbit_point_v1,
        sampled_m_xyz: *const f64,
        sampled_m_len: u64,
    ) -> i32,
>;

#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::{align_of, offset_of, size_of};
    type Request = fullmag_fem_autonomous_orbit_request_v1;
    type Point = fullmag_fem_autonomous_orbit_point_v1;
    type Summary = fullmag_fem_autonomous_orbit_summary_v1;
    assert!(size_of::<Request>() == 208 && align_of::<Request>() == 8);
    assert!(offset_of!(Request, node_count) == 40);
    assert!(offset_of!(Request, first_seed_m_xyz) == 64);
    assert!(offset_of!(Request, first_current_density_a_per_m2) == 96);
    assert!(offset_of!(Request, physics_fingerprint_sha256) == 176);
    assert!(size_of::<Point>() == 184 && align_of::<Point>() == 8);
    assert!(offset_of!(Point, current_direction) == 12);
    assert!(offset_of!(Point, point_index) == 40);
    assert!(offset_of!(Point, accepted_arc_step) == 88);
    assert!(offset_of!(Point, relative_llgs_residual) == 136);
    assert!(offset_of!(Point, gilbert_work_power_w) == 160);
    assert!(size_of::<Summary>() == 88 && align_of::<Summary>() == 8);
    assert!(offset_of!(Summary, accepted_point_count) == 16);
    assert!(offset_of!(Summary, last_angular_frequency_rad_s) == 48);
};

pub const FULLMAG_FEM_DRIVEN_ORBIT_ABI_V1: u32 = 1;
pub const FULLMAG_FEM_DRIVEN_ORBIT_POINT_ABI_V1: u32 = 1;
pub const FULLMAG_FEM_DRIVEN_ORBIT_SUMMARY_ABI_V1: u32 = 1;
pub const FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_CONTINUE: i32 = 0;
pub const FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_COMPLETE: i32 = 1;
pub const FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_ERROR: i32 = 2;
pub const FULLMAG_FEM_DRIVEN_ORBIT_POINT_FIRST_FIXED_FREQUENCY: u32 = 1;
pub const FULLMAG_FEM_DRIVEN_ORBIT_POINT_SECOND_FIXED_FREQUENCY: u32 = 2;
pub const FULLMAG_FEM_DRIVEN_ORBIT_POINT_PALC_CORRECTOR: u32 = 3;
pub const FULLMAG_FEM_DRIVEN_ORBIT_FOLD_NONE: u32 = 0;
pub const FULLMAG_FEM_DRIVEN_ORBIT_FOLD_LOCAL_MAXIMUM: u32 = 1;
pub const FULLMAG_FEM_DRIVEN_ORBIT_FOLD_LOCAL_MINIMUM: u32 = 2;
pub const FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_COMPLETED: u32 = 0;
pub const FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_CANCELLED: u32 = 1;
pub const FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_CALLBACK_FAILED: u32 = 2;
pub const FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_INCOMPLETE: u32 = 3;
pub const FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_INVALID_INPUT: u32 = 4;
pub const FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_SUCCESS: u32 = 0;
pub const FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_INVALID_INPUT: u32 = 1;
pub const FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_CANCELLED: u32 = 2;
pub const FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_CALLBACK_FAILED: u32 = 3;
pub const FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_NONLINEAR_FAILED: u32 = 4;
pub const FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_RESIDUAL_REJECTED: u32 = 5;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fullmag_fem_driven_orbit_request_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub harmonics: u32,
    pub phase_samples: u32,
    pub validation_samples: u32,
    pub output_phase_count: u32,
    pub max_newton_iterations: u32,
    pub drive_ramp_steps: u32,
    pub max_branch_steps: u32,
    pub node_count: u64,
    pub newton_rtol: f64,
    pub llg_residual_rtol: f64,
    pub drive_cos_a_per_m_xyz: [f64; 3],
    pub drive_sin_a_per_m_xyz: [f64; 3],
    pub first_frequency_rad_s: f64,
    pub second_frequency_rad_s: f64,
    pub initial_arc_step: f64,
    pub min_arc_step: f64,
    pub max_arc_step: f64,
    pub physics_fingerprint: [u8; 32],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct fullmag_fem_driven_orbit_point_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub point_index: u64,
    pub point_kind: u32,
    pub frequency_direction: i32,
    pub caller_may_complete: u32,
    pub has_frequency_fold_bracket: u32,
    pub fold_kind: u32,
    pub reserved0: u32,
    pub fold_left_point_index: u64,
    pub fold_turning_point_index: u64,
    pub fold_right_point_index: u64,
    pub accepted_arc_step: f64,
    pub cumulative_arclength: f64,
    pub fold_arclength_lower: f64,
    pub fold_arclength_upper: f64,
    pub fold_frequency_lower_rad_s: f64,
    pub fold_frequency_upper_rad_s: f64,
    pub angular_frequency_rad_s: f64,
    pub drive_scale: f64,
    pub relative_gilbert_residual: f64,
    pub projected_residual: f64,
    pub harmonics: u32,
    pub phase_samples: u32,
    pub validation_samples: u32,
    pub output_phase_count: u32,
    pub node_count: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct fullmag_fem_driven_orbit_summary_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub branch_status: u32,
    pub last_solver_status: u32,
    pub accepted_point_count: u64,
    pub accepted_palc_step_count: u64,
    pub retry_count: u64,
    pub frequency_fold_count: u64,
    pub last_angular_frequency_rad_s: f64,
    pub last_accepted_arc_step: f64,
    pub next_arc_step: f64,
    pub cumulative_arclength: f64,
}

pub type fullmag_fem_driven_orbit_accepted_point_fn_v1 = Option<
    unsafe extern "C" fn(
        user_data: *mut c_void,
        point: *const fullmag_fem_driven_orbit_point_v1,
        sampled_m_xyz: *const f64,
        sampled_m_len: u64,
    ) -> i32,
>;

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_driven_orbit_request_v1>() == 184);
    assert!(std::mem::align_of::<fullmag_fem_driven_orbit_request_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_driven_orbit_request_v1, node_count) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_driven_orbit_request_v1, newton_rtol) == 48);
    assert!(std::mem::offset_of!(fullmag_fem_driven_orbit_request_v1, drive_cos_a_per_m_xyz) == 64);
    assert!(std::mem::offset_of!(fullmag_fem_driven_orbit_request_v1, drive_sin_a_per_m_xyz) == 88);
    assert!(
        std::mem::offset_of!(fullmag_fem_driven_orbit_request_v1, first_frequency_rad_s) == 112
    );
    assert!(std::mem::offset_of!(fullmag_fem_driven_orbit_request_v1, max_arc_step) == 144);
    assert!(std::mem::offset_of!(fullmag_fem_driven_orbit_request_v1, physics_fingerprint) == 152);
    assert!(std::mem::size_of::<fullmag_fem_driven_orbit_point_v1>() == 168);
    assert!(std::mem::align_of::<fullmag_fem_driven_orbit_point_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_driven_orbit_point_v1, fold_left_point_index) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_driven_orbit_point_v1, accepted_arc_step) == 64);
    assert!(
        std::mem::offset_of!(fullmag_fem_driven_orbit_point_v1, angular_frequency_rad_s) == 112
    );
    assert!(std::mem::offset_of!(fullmag_fem_driven_orbit_point_v1, node_count) == 160);
    assert!(std::mem::size_of::<fullmag_fem_driven_orbit_summary_v1>() == 80);
    assert!(std::mem::align_of::<fullmag_fem_driven_orbit_summary_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fem_driven_orbit_summary_v1, accepted_point_count) == 16);
    assert!(
        std::mem::offset_of!(
            fullmag_fem_driven_orbit_summary_v1,
            last_angular_frequency_rad_s
        ) == 48
    );
};

pub const FULLMAG_FEM_DISPERSIVE_NEP_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_DISPERSIVE_NEP_CERT_REAL_SYMMETRY: u32 = 1 << 5;
pub const FULLMAG_FEM_DISPERSIVE_NEP_CERT_ALL: u32 = 0x3f;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fullmag_fem_dispersive_nep_options_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub frequency_min_hz: f64,
    pub frequency_max_hz: f64,
    pub backward_error_tol: f64,
    pub min_magnetic_participation: f64,
    pub max_candidates: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct fullmag_fem_dispersive_nep_mode_certificate_v1 {
    pub backward_error: f64,
    pub acoustic_backward_error: f64,
    pub pole_separation: f64,
    pub magnetic_participation: f64,
    pub flags: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fullmag_fem_dispersive_nep_certificate_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mode_capacity: u64,
    pub modes: *mut fullmag_fem_dispersive_nep_mode_certificate_v1,
    pub modes_written: u32,
    pub candidates_found: u32,
    pub candidates_rejected: u32,
    pub reserved: u32,
    pub equilibrium_max_torque_apm: f64,
    pub equilibrium_rms_torque_apm: f64,
    pub equilibrium_rms_relative_torque: f64,
}

extern "C" {
    pub fn fullmag_fem_solve_dispersive_nep_v1(
        desc: *const fullmag_fem_magnon_polaron_desc_v1,
        ext: *const fullmag_fem_magnon_polaron_ext_v1,
        v21: *const fullmag_fem_mechanics_v21_ext_v1,
        v22: *const fullmag_fem_mechanics_v22_ext_v1,
        options: *const fullmag_fem_dispersive_nep_options_v1,
        result: *mut fullmag_fem_magnon_polaron_result_v1,
        certificate: *mut fullmag_fem_dispersive_nep_certificate_v1,
    ) -> i32;
}

const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_dispersive_nep_options_v1>() == 48);
    assert!(std::mem::size_of::<fullmag_fem_dispersive_nep_mode_certificate_v1>() == 40);
    #[cfg(target_pointer_width = "64")]
    assert!(std::mem::size_of::<fullmag_fem_dispersive_nep_certificate_v1>() == 64);
};

pub const FULLMAG_FEM_FLOQUET_HILL_ABI_V1: u32 = 1;
pub const FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A: u32 = 1;
pub const FULLMAG_FEM_FLOQUET_HILL_ORBIT_DRIVEN_2B: u32 = 2;
pub const FULLMAG_FEM_FLOQUET_HILL_ORBIT_AUTO_OSCILLATOR_2C: u32 = 3;
pub const FULLMAG_FEM_FLOQUET_HILL_CERT_WAVEGUIDE_FIXED_Q: u32 = 1 << 6;
pub const FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_CELL_BLOCH: u32 = 1 << 7;
pub const FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_BLOCH_DEMAG: u32 = 1 << 8;
pub const FULLMAG_FEM_FLOQUET_HILL_CERT_DC_TORQUE: u32 = 1 << 9;

/// Device execution and cost receipt for the native nonlinear CUDA solvers.
/// The counters attest kernels and linear solves from one solver call, while
/// timings and transfer counts describe the corresponding stage.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct fullmag_fem_nonlinear_gpu_receipt_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub precision: u32,
    pub compute_major: u32,
    pub compute_minor: u32,
    pub device_ordinal: i32,
    pub device_uuid: [u8; 16],
    pub kernel_count: u64,
    pub linear_solve_count: u64,
    pub h2d_bytes: u64,
    pub d2h_bytes: u64,
    pub peak_workspace_bytes: u64,
    pub fallback_count: u64,
    pub preparation_seconds: f64,
    pub assembly_seconds: f64,
    pub iteration_seconds: f64,
    pub linear_solve_seconds: f64,
    pub total_seconds: f64,
}

pub const FULLMAG_FEM_NONLINEAR_GPU_RECEIPT_ABI_V1: u32 = 1;

/// Poisson operator evidence returned alongside nonlinear GPU v2 receipts.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct fullmag_fem_nonlinear_gpu_poisson_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub solver: u32,
    pub reserved: u32,
    pub rhs_count: u64,
    pub max_relative_residual: f64,
    pub residual_tolerance: f64,
}

pub const FULLMAG_FEM_NONLINEAR_GPU_POISSON_ABI_V1: u32 = 1;
pub const FULLMAG_FEM_GPU_POISSON_NONE: u32 = 0;
pub const FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS: u32 = 1;
pub const FULLMAG_FEM_GPU_POISSON_ZGETRF_GETRS: u32 = 2;

const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_nonlinear_gpu_receipt_v1>() == 128);
    assert!(std::mem::offset_of!(fullmag_fem_nonlinear_gpu_receipt_v1, kernel_count) == 40);
    assert!(std::mem::offset_of!(fullmag_fem_nonlinear_gpu_receipt_v1, total_seconds) == 120);
    assert!(std::mem::size_of::<fullmag_fem_nonlinear_gpu_poisson_v1>() == 40);
    assert!(std::mem::offset_of!(fullmag_fem_nonlinear_gpu_poisson_v1, rhs_count) == 16);
    assert!(std::mem::offset_of!(fullmag_fem_nonlinear_gpu_poisson_v1, residual_tolerance) == 32);
};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct fullmag_fem_floquet_hill_request_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub orbit_kind: u32,
    pub hill_harmonics: u32,
    pub num_exponents: u32,
    pub reserved: u32,
    pub phase_count: u64,
    pub node_count: u64,
    pub active_node_count: u64,
    pub orbit_m_xyz: *const f64,
    pub orbit_len: u64,
    pub angular_frequency_rad_s: f64,
    pub drive_cos_a_per_m_xyz: [f64; 3],
    pub drive_sin_a_per_m_xyz: [f64; 3],
    pub orbit_residual_rtol: f64,
    pub hill_residual_rtol: f64,
    pub replica_convergence_rtol: f64,
    pub replica_shift_rtol: f64,
    pub max_outer_harmonic_fraction: f64,
    pub goldstone_multiplier_tol: f64,
    pub interrupt_poll: fullmag_fem_interrupt_poll_fn,
    pub interrupt_user_data: *mut std::ffi::c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct fullmag_fem_floquet_hill_certificate_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub flags: u32,
    pub exponent_count: u32,
    pub operator_phase_count: u32,
    pub hill_harmonics: u32,
    pub refinement_hill_harmonics: u32,
    pub reserved: u32,
    pub active_node_count: u64,
    pub complex_matrix_dimension: u64,
    pub field_sample_count: u64,
    pub maximum_unit_norm_error: f64,
    pub relative_gilbert_residual: f64,
    pub maximum_hill_relative_residual: f64,
    pub spectrum_refinement_relative_error: f64,
    pub replica_shift_relative_error: f64,
    pub maximum_outer_harmonic_fraction: f64,
    pub goldstone_multiplier_distance: f64,
}

extern "C" {
    pub fn fullmag_fem_backend_solve_floquet_hill_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_floquet_hill_request_v1,
        out_mu_s_inv_ri: *mut f64,
        out_mu_len: u64,
        out_multiplier_ri: *mut f64,
        out_multiplier_len: u64,
        certificate: *mut fullmag_fem_floquet_hill_certificate_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_solve_floquet_hill_gpu_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_floquet_hill_request_v1,
        out_mu_s_inv_ri: *mut f64,
        out_mu_len: u64,
        out_multiplier_ri: *mut f64,
        out_multiplier_len: u64,
        certificate: *mut fullmag_fem_floquet_hill_certificate_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_solve_dc_floquet_hill_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_floquet_hill_request_v1,
        current_density_a_per_m2: f64,
        out_mu_s_inv_ri: *mut f64,
        out_mu_len: u64,
        out_multiplier_ri: *mut f64,
        out_multiplier_len: u64,
        certificate: *mut fullmag_fem_floquet_hill_certificate_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_solve_dc_floquet_hill_gpu_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_floquet_hill_request_v1,
        current_density_a_per_m2: f64,
        out_mu_s_inv_ri: *mut f64,
        out_mu_len: u64,
        out_multiplier_ri: *mut f64,
        out_multiplier_len: u64,
        certificate: *mut fullmag_fem_floquet_hill_certificate_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
    ) -> i32;
    pub fn fullmag_fem_backend_solve_periodic_floquet_hill_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_floquet_hill_request_v1,
        q_xyz_rad_per_m: *const f64,
        out_mu_s_inv_ri: *mut f64,
        out_mu_len: u64,
        out_multiplier_ri: *mut f64,
        out_multiplier_len: u64,
        certificate: *mut fullmag_fem_floquet_hill_certificate_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v1(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_floquet_hill_request_v1,
        q_xyz_rad_per_m: *const f64,
        out_mu_s_inv_ri: *mut f64,
        out_mu_len: u64,
        out_multiplier_ri: *mut f64,
        out_multiplier_len: u64,
        certificate: *mut fullmag_fem_floquet_hill_certificate_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_solve_floquet_hill_gpu_v2(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_floquet_hill_request_v1,
        out_mu_s_inv_ri: *mut f64,
        out_mu_len: u64,
        out_multiplier_ri: *mut f64,
        out_multiplier_len: u64,
        certificate: *mut fullmag_fem_floquet_hill_certificate_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
        poisson: *mut fullmag_fem_nonlinear_gpu_poisson_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_solve_dc_floquet_hill_gpu_v2(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_floquet_hill_request_v1,
        current_density_a_per_m2: f64,
        out_mu_s_inv_ri: *mut f64,
        out_mu_len: u64,
        out_multiplier_ri: *mut f64,
        out_multiplier_len: u64,
        certificate: *mut fullmag_fem_floquet_hill_certificate_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
        poisson: *mut fullmag_fem_nonlinear_gpu_poisson_v1,
    ) -> i32;

    pub fn fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v2(
        handle: *mut fullmag_fem_backend,
        request: *const fullmag_fem_floquet_hill_request_v1,
        q_xyz_rad_per_m: *const f64,
        out_mu_s_inv_ri: *mut f64,
        out_mu_len: u64,
        out_multiplier_ri: *mut f64,
        out_multiplier_len: u64,
        certificate: *mut fullmag_fem_floquet_hill_certificate_v1,
        receipt: *mut fullmag_fem_nonlinear_gpu_receipt_v1,
        poisson: *mut fullmag_fem_nonlinear_gpu_poisson_v1,
    ) -> i32;

    pub fn fullmag_fem_solve_waveguide_floquet_hill_v1(
        carrier: *const fullmag_fem_waveguide_orbit_request_v1,
        request: *const fullmag_fem_floquet_hill_request_v1,
        modulation_q_rad_per_m: f64,
        out_mu_s_inv_ri: *mut f64,
        out_mu_len: u64,
        out_multiplier_ri: *mut f64,
        out_multiplier_len: u64,
        certificate: *mut fullmag_fem_floquet_hill_certificate_v1,
        error_message: *mut std::ffi::c_char,
        error_capacity: u64,
    ) -> i32;
}

const _: () = {
    #[cfg(target_pointer_width = "64")]
    assert!(std::mem::size_of::<fullmag_fem_floquet_hill_request_v1>() == 184);
    assert!(std::mem::size_of::<fullmag_fem_floquet_hill_certificate_v1>() == 112);
};
