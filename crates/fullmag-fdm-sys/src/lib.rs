//! Raw FFI declarations for the Fullmag FDM CUDA backend.
//!
//! These match `native/include/fullmag_fdm.h` exactly.
//! All safe wrappers live in `fullmag-runner::native_fdm`.

#![allow(non_camel_case_types)]

pub mod gpu_transport_abi_v1;
pub mod tier2_spin_transport;

use std::ffi::c_void;
use std::os::raw::c_char;

// ── Constants ──

pub const FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V1: u32 = 1;
pub const FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V2: u32 = 2;
pub const FULLMAG_FDM_CHECKPOINT_BACKEND_FDM: u32 = 1;
pub const FULLMAG_FDM_CHECKPOINT_POLICY_GPU_REQUIRED: u32 = 1;
pub const FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM: u32 = 1;
pub const FULLMAG_FDM_FROZEN_SPINS_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_CAPABILITY_FROZEN_SPINS_V1: u64 = 1_u64 << 0;
pub const FULLMAG_FDM_CAPABILITY_HOST_MULTIPLIER_DRIVES_V1: u64 = 1_u64 << 1;
pub const FULLMAG_FDM_CAPABILITY_MTJ_TRANSPORT_CIRCUIT_V1: u64 = 1_u64 << 2;
pub const FULLMAG_FDM_ELASTODYNAMICS_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_MAGNETIC_MATERIAL_STATIONARY: u8 = 0x80;
pub const FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1: u64 = 1_u64 << 3;
pub const FULLMAG_FDM_PIEZOELECTRIC_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_CAPABILITY_PIEZOELECTRIC_V1: u64 = 1_u64 << 4;
pub const FULLMAG_FDM_CAPABILITY_TIER2_SPIN_TRANSPORT_V1: u64 = 1_u64 << 5;
pub const FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1: u64 = 1_u64 << 6;
pub const FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1: u64 = 1_u64 << 7;
pub const FULLMAG_FDM_CAPABILITY_VDW_THERMO_LLB_V1: u64 = 1_u64 << 8;
pub const FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_VDW_THERMO_LLB_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_MULTILAYER_CURVILINEAR_DMI_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_SPATIAL_MATERIAL_FIELDS_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_MULTILAYER_THERMAL_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_PLAN_DESC_ABI_V2: u32 = 2;
pub const FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_LAYERS_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_SINGLE_LAYER_BB_OP_EVALUATE: u32 = 0;
pub const FULLMAG_FDM_SINGLE_LAYER_BB_OP_CAPTURE: u32 = 1;
pub const FULLMAG_FDM_SINGLE_LAYER_BB_OP_TRIAL: u32 = 2;
pub const FULLMAG_FDM_SINGLE_LAYER_BB_OP_RESTORE: u32 = 3;
pub const FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_RESET: u32 = 4;
pub const FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_TRIAL: u32 = 5;
pub const FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_UPDATE: u32 = 6;
pub const FULLMAG_FDM_SINGLE_LAYER_BB_SCALAR_COUNT_V1: u64 = 22;
pub const FULLMAG_FDM_SUPERVISOR_MAX_RING_SLOTS: u32 = 5;
pub const FULLMAG_FDM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE: u32 = 1 << 0;
pub const FULLMAG_FDM_SUPERVISOR_PERTURB_LOW_K_PERIODIC: u32 = 1 << 1;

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

// ── Return codes ──

pub const FULLMAG_FDM_OK: i32 = 0;
pub const FULLMAG_FDM_ERR_INVALID: i32 = -1;
pub const FULLMAG_FDM_ERR_CUDA: i32 = -2;
pub const FULLMAG_FDM_ERR_INTERNAL: i32 = -3;
pub const FULLMAG_FDM_ERR_INTERRUPTED: i32 = -4;
pub const FULLMAG_FDM_ERR_DT_MIN_EXHAUSTED: i32 = -5;
pub const FULLMAG_FDM_ERR_ABI: i32 = -6;
pub const FULLMAG_FDM_ERR_MTJ_BREAKDOWN: i32 = -7;
pub const FULLMAG_FDM_ERR_MTJ_NUMERICAL: i32 = -8;
pub const FULLMAG_FDM_ERR_UNSUPPORTED: i32 = -9;

// ── Enums ──

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_precision {
    FULLMAG_FDM_PRECISION_SINGLE = 1,
    FULLMAG_FDM_PRECISION_DOUBLE = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_plan_kind {
    FULLMAG_FDM_PLAN_UNIFORM_GRID = 0,
    FULLMAG_FDM_PLAN_MULTILAYER_CONV = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_transfer_kind {
    FULLMAG_FDM_TRANSFER_IDENTITY = 0,
    FULLMAG_FDM_TRANSFER_PUSH_PULL = 1,
    FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_integrator {
    FULLMAG_FDM_INTEGRATOR_HEUN = 1,
    FULLMAG_FDM_INTEGRATOR_DP45 = 2,
    FULLMAG_FDM_INTEGRATOR_ABM3 = 3,
    FULLMAG_FDM_INTEGRATOR_RK4 = 4,
    FULLMAG_FDM_INTEGRATOR_RK23 = 5,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_observable {
    FULLMAG_FDM_OBSERVABLE_M = 1,
    FULLMAG_FDM_OBSERVABLE_H_EX = 2,
    FULLMAG_FDM_OBSERVABLE_H_DEMAG = 3,
    FULLMAG_FDM_OBSERVABLE_H_EXT = 4,
    FULLMAG_FDM_OBSERVABLE_H_EFF = 5,
    FULLMAG_FDM_OBSERVABLE_H_OE = 6,
    FULLMAG_FDM_OBSERVABLE_H_DMI = 7,
    FULLMAG_FDM_OBSERVABLE_H_ANI = 8,
    FULLMAG_FDM_OBSERVABLE_EDEN_EX = 9,
    FULLMAG_FDM_OBSERVABLE_EDEN_DEMAG = 10,
    FULLMAG_FDM_OBSERVABLE_EDEN_EXT = 11,
    FULLMAG_FDM_OBSERVABLE_EDEN_DRIVE = 12,
    FULLMAG_FDM_OBSERVABLE_EDEN_ANI = 13,
    FULLMAG_FDM_OBSERVABLE_EDEN_DMI = 14,
    FULLMAG_FDM_OBSERVABLE_EDEN_TOTAL = 15,
    FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI = 16,
    FULLMAG_FDM_OBSERVABLE_EDEN_ROTATED_DMI = 17,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_snapshot_scalar_type {
    FULLMAG_FDM_SNAPSHOT_SCALAR_F32 = 1,
    FULLMAG_FDM_SNAPSHOT_SCALAR_F64 = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_prescribed_sot_formula {
    FULLMAG_FDM_PRESCRIBED_SOT_LEGACY_V0 = 0,
    FULLMAG_FDM_PRESCRIBED_SOT_V1 = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_zhang_li_formula {
    FULLMAG_FDM_ZHANG_LI_LEGACY_FULLMAG_V0 = 0,
    FULLMAG_FDM_ZHANG_LI_MUMAX3_CENTRAL_V1 = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_slonczewski_formula {
    FULLMAG_FDM_SLONCZEWSKI_LEGACY_FULLMAG_V0 = 0,
    FULLMAG_FDM_SLONCZEWSKI_FULLMAG_V2 = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_boundary_correction {
    FULLMAG_FDM_BOUNDARY_NONE = 0,
    FULLMAG_FDM_BOUNDARY_VOLUME = 1,
    FULLMAG_FDM_BOUNDARY_FULL = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_exchange_pair_mode {
    FULLMAG_FDM_EXCHANGE_PAIR_UNSPECIFIED = 0,
    FULLMAG_FDM_EXCHANGE_PAIR_HARMONIC_MEAN = 1,
    FULLMAG_FDM_EXCHANGE_PAIR_EXPLICIT = 2,
    FULLMAG_FDM_EXCHANGE_PAIR_DISABLED = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_exchange_pair_desc {
    pub region_i: u32,
    pub region_j: u32,
    pub mode: fullmag_fdm_exchange_pair_mode,
    pub scale: f64,
    pub inter_exchange: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_stats_mode {
    FULLMAG_FDM_STATS_FULL = 0,
    FULLMAG_FDM_STATS_NONE = 1,
    FULLMAG_FDM_STATS_CONTROL = 2,
    FULLMAG_FDM_STATS_REQUESTED = 3,
}

pub const FULLMAG_FDM_STATS_QUANTITY_E_EX: u64 = 1 << 0;
pub const FULLMAG_FDM_STATS_QUANTITY_E_DEMAG: u64 = 1 << 1;
pub const FULLMAG_FDM_STATS_QUANTITY_E_EXT: u64 = 1 << 2;
pub const FULLMAG_FDM_STATS_QUANTITY_E_ANI: u64 = 1 << 3;
pub const FULLMAG_FDM_STATS_QUANTITY_E_DMI: u64 = 1 << 4;
pub const FULLMAG_FDM_STATS_QUANTITY_E_TOTAL: u64 = 1 << 5;
pub const FULLMAG_FDM_STATS_QUANTITY_MAX_H_EFF: u64 = 1 << 6;
pub const FULLMAG_FDM_STATS_QUANTITY_MAX_H_DEMAG: u64 = 1 << 7;
pub const FULLMAG_FDM_STATS_QUANTITY_MAX_TORQUE: u64 = 1 << 8;
pub const FULLMAG_FDM_STATS_QUANTITY_MAX_RHS: u64 = 1 << 9;
pub const FULLMAG_FDM_STATS_QUANTITY_ALL: u64 = (1 << 10) - 1;
pub const FULLMAG_FDM_STATS_QUANTITY_CONTROL: u64 =
    FULLMAG_FDM_STATS_QUANTITY_MAX_TORQUE | FULLMAG_FDM_STATS_QUANTITY_MAX_RHS;

pub const FULLMAG_FDM_STATS_POLICY_ABI_V1: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_stats_policy_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mode: fullmag_fdm_stats_mode,
    pub stride: u32,
    pub quantity_mask: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_llg_checkpoint_info_v1 {
    pub schema_version: u32,
    pub integrator: u32,
    pub precision: u32,
    pub array_mask: u32,
    pub cell_count: u64,
    pub payload_bytes: u64,
    pub step_count: u64,
    pub current_time: f64,
    pub current_dt: f64,
    pub transport_attempt_generation: u64,
    pub fsal_valid: u32,
    pub abm_startup: u32,
    pub abm_last_dt: f64,
    pub adaptive_has_previous_error: u32,
    pub reserved0: u32,
    pub adaptive_previous_error: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_adaptive_tolerance_mode {
    FULLMAG_FDM_ADAPTIVE_MAX_ERROR = 1,
    FULLMAG_FDM_ADAPTIVE_ADVANCED = 2,
}

pub type fullmag_fdm_interrupt_poll_fn = Option<unsafe extern "C" fn(*mut c_void) -> i32>;

// ── Descriptors ──

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_grid_desc {
    pub nx: u32,
    pub ny: u32,
    pub nz: u32,
    pub dx: f64,
    pub dy: f64,
    pub dz: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_material_desc {
    pub saturation_magnetisation: f64,
    pub exchange_stiffness: f64,
    pub damping: f64,
    pub gyromagnetic_ratio: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_complex64 {
    pub re: f64,
    pub im: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_complex32 {
    pub re: f32,
    pub im: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_layer_desc_v2 {
    pub native_grid: fullmag_fdm_grid_desc,
    pub convolution_grid: fullmag_fdm_grid_desc,
    pub transfer_kind: fullmag_fdm_transfer_kind,
    pub layer_index: u32,
    pub z_offset_cells: i32,
    pub material: fullmag_fdm_material_desc,
    pub has_uniaxial_anisotropy: i32,
    pub uniaxial_anisotropy_constant: f64,
    pub uniaxial_anisotropy_k2: f64,
    pub anisotropy_axis: [f64; 3],
    pub has_cubic_anisotropy: i32,
    pub cubic_kc1: f64,
    pub cubic_kc2: f64,
    pub cubic_kc3: f64,
    pub cubic_axis1: [f64; 3],
    pub cubic_axis2: [f64; 3],
    pub initial_magnetization_xyz: *const f64,
    pub initial_magnetization_len: u64,
    pub active_mask: *const u8,
    pub active_mask_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_tensor_kernel_desc_v2 {
    pub fft_grid: fullmag_fdm_grid_desc,
    pub dst_layer: u32,
    pub src_layer: u32,
    pub z_shift_meters: f64,
    pub kernel_xx: *const fullmag_fdm_complex64,
    pub kernel_yy: *const fullmag_fdm_complex64,
    pub kernel_zz: *const fullmag_fdm_complex64,
    pub kernel_xy: *const fullmag_fdm_complex64,
    pub kernel_xz: *const fullmag_fdm_complex64,
    pub kernel_yz: *const fullmag_fdm_complex64,
    pub kernel_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_multilayer_plan_desc_v2 {
    pub kind: fullmag_fdm_plan_kind,
    pub precision: fullmag_fdm_precision,
    pub integrator: fullmag_fdm_integrator,
    pub disable_precession: i32,
    pub enable_exchange: i32,
    pub enable_demag: i32,
    pub has_external_field: i32,
    pub external_field_am: [f64; 3],
    pub has_interfacial_dmi: i32,
    pub dmi_d_interfacial: f64,
    pub has_bulk_dmi: i32,
    pub dmi_d_bulk: f64,
    pub layers: *const fullmag_fdm_layer_desc_v2,
    pub layer_count: u32,
    pub kernels: *const fullmag_fdm_tensor_kernel_desc_v2,
    pub kernel_count: u32,
    pub adaptive_max_error: f64,
    pub adaptive_dt_min: f64,
    pub adaptive_dt_max: f64,
    pub adaptive_headroom: f64,
    pub stats_mode: fullmag_fdm_stats_mode,
    pub stats_stride: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_rotated_interfacial_dmi_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub has_rotated_interfacial_dmi: i32,
    pub reserved0: u32,
    pub dmi_d_rotated_interfacial: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_rotated_interfacial_dmi_layer_v1 {
    pub layer_index: u32,
    pub has_rotated_interfacial_dmi: i32,
    pub reserved0: u32,
    pub dmi_d_rotated_interfacial: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_rotated_interfacial_dmi_layers_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub layers: *const fullmag_fdm_rotated_interfacial_dmi_layer_v1,
    pub entry_count: u32,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_spatial_material_fields_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub anisotropy_axis_xyz: *const f64,
    pub anisotropy_axis_len: u64,
    pub reserved0: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_layer_spatial_material_v1 {
    pub layer_index: u32,
    pub reserved0: u32,
    pub cell_count: u64,
    pub ms_field: *const f64,
    pub a_field: *const f64,
    pub alpha_field: *const f64,
    pub ku1_field: *const f64,
    pub ku2_field: *const f64,
    pub anisotropy_axis_xyz: *const f64,
    pub exchange_face_x_plus: *const f64,
    pub exchange_face_y_plus: *const f64,
    pub exchange_face_z_plus: *const f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_multilayer_spatial_material_fields_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub layers: *const fullmag_fdm_layer_spatial_material_v1,
    pub entry_count: u32,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_curvilinear_dmi_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub has_uniform_normal: u32,
    pub reserved0: u32,
    pub uniform_normal_xyz: [f64; 3],
    pub dmi_vector_xyz: *const f64,
    pub dmi_vector_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_layer_curvilinear_dmi_v1 {
    pub layer_index: u32,
    pub has_uniform_normal: u32,
    pub cell_count: u64,
    pub uniform_normal_xyz: [f64; 3],
    pub dmi_vector_xyz: *const f64,
    pub dmi_vector_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_multilayer_curvilinear_dmi_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub layers: *const fullmag_fdm_layer_curvilinear_dmi_v1,
    pub entry_count: u32,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_multilayer_thermal_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub temperature: f64,
    pub thermal_seed: u64,
    pub flags: u32,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_vdw_thermo_llb_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub has_exchange_stiffness_perp: i32,
    pub has_exchange_normal: i32,
    pub exchange_stiffness_perp: f64,
    pub exchange_normal_xyz: [f64; 3],
    pub a_perp_field: *const f64,
    pub a_perp_field_len: u64,
    pub exchange_normal_xyz_field: *const f64,
    pub exchange_normal_xyz_field_len: u64,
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
    pub ms_field_override: *const f64,
    pub ms_field_override_len: u64,
}

const _: () = {
    assert!(std::mem::size_of::<fullmag_fdm_vdw_thermo_llb_desc_v1>() == 184);
    assert!(std::mem::align_of::<fullmag_fdm_vdw_thermo_llb_desc_v1>() == 8);
};

#[repr(C)]
#[derive(Debug, Clone, Copy)]
#[allow(non_snake_case)]
pub struct fullmag_fdm_plan_desc {
    pub grid: fullmag_fdm_grid_desc,
    pub material: fullmag_fdm_material_desc,
    pub precision: fullmag_fdm_precision,
    pub integrator: fullmag_fdm_integrator,
    pub disable_precession: i32,
    pub enable_exchange: i32,
    pub enable_demag: i32,
    pub has_external_field: i32,
    pub external_field_am: [f64; 3],

    pub ms_field: *const f64,
    pub ms_field_len: u64,
    pub a_field: *const f64,
    pub a_field_len: u64,
    pub alpha_field: *const f64,
    pub alpha_field_len: u64,

    // Uniaxial anisotropy
    pub has_uniaxial_anisotropy: i32,
    pub uniaxial_anisotropy_constant: f64,
    pub uniaxial_anisotropy_k2: f64,
    pub anisotropy_axis: [f64; 3],

    pub ku1_field: *const f64,
    pub ku2_field: *const f64,

    // Cubic anisotropy
    pub has_cubic_anisotropy: i32,
    pub cubic_Kc1: f64,
    pub cubic_Kc2: f64,
    pub cubic_Kc3: f64,
    pub cubic_axis1: [f64; 3],
    pub cubic_axis2: [f64; 3],

    pub kc1_field: *const f64,
    pub kc2_field: *const f64,
    pub kc3_field: *const f64,

    // DMI
    pub has_interfacial_dmi: i32,
    pub dmi_D_interfacial: f64,
    pub has_bulk_dmi: i32,
    pub dmi_D_bulk: f64,
    pub dind_field: *const f64,
    pub dind_field_len: u64,
    pub dbulk_field: *const f64,
    pub dbulk_field_len: u64,

    // Magnetoelastic coupling
    pub has_magnetoelastic: i32,
    pub mel_b1: f64,
    pub mel_b2: f64,
    pub mel_strain: [f64; 6],

    pub temperature: f64,
    pub thermal_seed: u64,

    pub current_density_x: f64,
    pub current_density_y: f64,
    pub current_density_z: f64,
    pub stt_degree: f64,
    pub stt_beta: f64,
    pub zhang_li_formula: fullmag_fdm_zhang_li_formula,

    pub stt_p_x: f64,
    pub stt_p_y: f64,
    pub stt_p_z: f64,
    pub stt_lambda: f64,
    pub stt_epsilon_prime: f64,
    pub stt_free_layer_thickness: f64,
    pub stt_current_sign: f64,
    pub slonczewski_formula: fullmag_fdm_slonczewski_formula,
    pub stt_stack_normal: [f64; 3],
    pub slonczewski_active_mask: *const u8,
    pub slonczewski_active_mask_len: u64,

    // Spin-Orbit Torque (SOT)
    pub has_sot: i32,
    pub sot_formula: fullmag_fdm_prescribed_sot_formula,
    pub sot_je: f64,
    pub sot_xi_dl: f64,
    pub sot_xi_fl: f64,
    pub sot_sigma: [f64; 3],
    pub sot_thickness: f64,
    pub sot_active_mask: *const u8,
    pub sot_active_mask_len: u64,

    // Oersted field (cylindrical conductor)
    pub has_oersted_cylinder: i32,
    pub oersted_current: f64,
    pub oersted_radius: f64,
    pub oersted_center: [f64; 3],
    pub oersted_axis: [f64; 3],
    pub oersted_time_dep_kind: u32,
    pub oersted_time_dep_freq: f64,
    pub oersted_time_dep_phase: f64,
    pub oersted_time_dep_offset: f64,
    pub oersted_time_dep_t_on: f64,
    pub oersted_time_dep_t_off: f64,
    pub oersted_field_xyz: *const f64,
    pub oersted_field_len: u64,

    pub demag_kernel_xx_spectrum: *const f64,
    pub demag_kernel_yy_spectrum: *const f64,
    pub demag_kernel_zz_spectrum: *const f64,
    pub demag_kernel_xy_spectrum: *const f64,
    pub demag_kernel_xz_spectrum: *const f64,
    pub demag_kernel_yz_spectrum: *const f64,
    pub demag_kernel_spectrum_len: u64,
    pub demag_fft_nx: u32,
    pub demag_fft_ny: u32,
    pub demag_fft_nz: u32,
    pub active_mask: *const u8,
    pub active_mask_len: u64,
    pub region_mask: *const u32,
    pub region_mask_len: u64,
    pub exchange_lut: *const f64,
    pub exchange_lut_len: u64,
    pub exchange_pair_default: fullmag_fdm_exchange_pair_mode,
    pub exchange_pairs: *const fullmag_fdm_exchange_pair_desc,
    pub exchange_pair_count: u64,
    // Boundary correction
    pub boundary_correction: fullmag_fdm_boundary_correction,
    pub boundary_phi_floor: f64,
    pub boundary_delta_min: f64,
    pub volume_fraction: *const f64,
    pub volume_fraction_len: u64,
    pub face_link_xp: *const f64,
    pub face_link_xm: *const f64,
    pub face_link_yp: *const f64,
    pub face_link_ym: *const f64,
    pub face_link_zp: *const f64,
    pub face_link_zm: *const f64,
    pub delta_xp: *const f64,
    pub delta_xm: *const f64,
    pub delta_yp: *const f64,
    pub delta_ym: *const f64,
    pub delta_zp: *const f64,
    pub delta_zm: *const f64,
    pub has_demag_boundary_corr: i32,
    pub demag_corr_target_idx: *const i32,
    pub demag_corr_source_idx: *const i32,
    pub demag_corr_tensor: *const f64,
    pub demag_corr_target_count: u32,
    pub demag_corr_stencil_size: u32,
    // Initial magnetization
    pub initial_magnetization_xyz: *const f64,
    pub initial_magnetization_len: u64,
    // Periodic boundary conditions per axis (exchange wrapping)
    pub periodic_x: i32,
    pub periodic_y: i32,
    pub periodic_z: i32,
    // Adaptive step configuration (DP45 only)
    pub adaptive_max_error: f64,
    pub adaptive_dt_min: f64,
    pub adaptive_dt_max: f64,
    pub adaptive_headroom: f64,
    pub stats_mode: fullmag_fdm_stats_mode,
    pub stats_stride: u32,
    /// Nullable append-only frozen-spin mask/reference extension.
    pub frozen_mask: *const u8,
    pub frozen_mask_len: u64,
    pub frozen_reference_xyz: *const f64,
    pub frozen_reference_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_time_policy_desc_v2 {
    pub adaptive_enabled: i32,
    pub adaptive_tolerance_mode: fullmag_fdm_adaptive_tolerance_mode,
    pub adaptive_atol: f64,
    pub adaptive_rtol: f64,
    pub adaptive_dt_min: f64,
    pub adaptive_dt_max: f64,
    pub adaptive_safety: f64,
    pub adaptive_growth_limit: f64,
    pub adaptive_shrink_limit: f64,
    pub has_adaptive_max_spin_rotation: i32,
    pub adaptive_max_spin_rotation: f64,
    pub has_adaptive_norm_tolerance: i32,
    pub adaptive_norm_tolerance: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
#[allow(non_snake_case)]
pub struct fullmag_fdm_plan_desc_v2 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub base: fullmag_fdm_plan_desc,
    pub time_policy: fullmag_fdm_time_policy_desc_v2,
    pub has_rotated_interfacial_dmi: i32,
    pub dmi_D_rotated_interfacial: f64,
    pub exchange_operator_mode: u32,
    pub reserved_exchange_operator: u32,
    pub exchange_face_x_plus: *const f64,
    pub exchange_face_y_plus: *const f64,
    pub exchange_face_z_plus: *const f64,
    pub exchange_face_len: u64,
}

pub const FULLMAG_FDM_HYSTERESIS_STAGE_CONFIG_V1_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_hysteresis_stage_config_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub has_external_field: i32,
    pub disable_precession: i32,
    pub has_time_policy: i32,
    pub reserved0: u32,
    pub external_field_am: [f64; 3],
    pub dt_seconds: f64,
    pub time_policy: fullmag_fdm_time_policy_desc_v2,
}

pub const FULLMAG_FDM_EXCHANGE_OPERATOR_UNIFORM: u32 = 0;
pub const FULLMAG_FDM_EXCHANGE_OPERATOR_FACES: u32 = 1;

pub const FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V2: u32 = 2;
pub const FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V3: u32 = 3;
pub const FULLMAG_FDM_MAX_HOST_MULTIPLIER_DRIVES: u32 = 8;
/// `FULLMAG_TIME_EXPRESSION_VERSION` of `native/include/fullmag_time_expression.h`.
pub const FULLMAG_TIME_EXPRESSION_VERSION: u32 = 1;

pub const FULLMAG_MTJ_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_MTJ_ABI_V1: u32 = 1;
pub const FULLMAG_MTJ_STRUCT_VERSION_V1: u32 = 1;

pub const FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY: u32 = 0;
pub const FULLMAG_MTJ_POINTER_SPACE_DEVICE_READ_ONLY: u32 = 1;

pub const FULLMAG_MTJ_AF_MODEL_STATIC_UNIDIRECTIONAL: u32 = 0;
pub const FULLMAG_MTJ_AF_MODEL_MAURI_DOMAIN_WALL: u32 = 1;
pub const FULLMAG_MTJ_AF_MODEL_GRANULAR_THERMAL_AF: u32 = 2;

pub const FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN: u32 = 0;
pub const FULLMAG_MTJ_BARRIER_VOLUMETRIC_SIGMA: u32 = 1;

pub const FULLMAG_MTJ_REFRESH_PER_RK_STAGE: u32 = 0;
pub const FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR: u32 = 1;
pub const FULLMAG_MTJ_REFRESH_MAG_THRESHOLD: u32 = 2;

pub const FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE: u32 = 0;
pub const FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD: u32 = 1;

pub const FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL: u32 = 0;
pub const FULLMAG_MTJ_CIRCUIT_TWO_TERMINAL_WITH_FL: u32 = 1;
pub const FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA: u32 = 2;

pub const FULLMAG_MTJ_DC_SOURCE_NONE: u32 = 0;
pub const FULLMAG_MTJ_DC_SOURCE_CURRENT: u32 = 1;
pub const FULLMAG_MTJ_DC_SOURCE_VOLTAGE: u32 = 2;

pub const FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_NONE: u32 = 0;
pub const FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z: u32 = 1;

pub const FULLMAG_MTJ_OERSTED_KERNEL_VOLUME_3D: u32 = 0;
pub const FULLMAG_MTJ_OERSTED_KERNEL_LEAD_BOTTOM_2D: u32 = 1;
pub const FULLMAG_MTJ_OERSTED_KERNEL_LEAD_TOP_2D: u32 = 2;

pub type fullmag_mtj_feature_bits_v1 = u64;
pub const FULLMAG_MTJ_FEAT_STRICT_RESIDENCY: u64 = 1u64 << 0;
pub const FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE: u64 = 1u64 << 1;
pub const FULLMAG_MTJ_FEAT_EXCHANGE_BIAS: u64 = 1u64 << 2;
pub const FULLMAG_MTJ_FEAT_IPMA_VCMA: u64 = 1u64 << 3;
pub const FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN: u64 = 1u64 << 4;
pub const FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT: u64 = 1u64 << 5;
pub const FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE: u64 = 1u64 << 6;
pub const FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER: u64 = 1u64 << 7;
pub const FULLMAG_MTJ_FEAT_VORONOI_GRANULAR: u64 = 1u64 << 8;
pub const FULLMAG_MTJ_FEAT_CHECKPOINT_V1: u64 = 1u64 << 9;
pub const FULLMAG_MTJ_KNOWN_FEATURES_V1: u64 = (1u64 << 10) - 1;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct fullmag_abi_prefix_v1 {
    pub abi_version: u32,
    pub struct_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u32,
    pub required_features: u64,
    pub reserved0: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_mtj_interlayer_exchange_desc_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub pair_count: u32,
    pub pointer_space: u32,
    pub reserved1: u64,
    pub lower_cell_or_node_ids: *const u32,
    pub upper_cell_or_node_ids: *const u32,
    pub face_area_m2: *const f64,
    pub j1_j_per_m2: f64,
    pub j2_j_per_m2: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_mtj_exchange_bias_desc_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub af_model: u32,
    pub face_count: u32,
    pub pointer_space: u32,
    pub reserved1: u32,
    pub j_eb_j_per_m2: f64,
    pub k_rot_j_per_m2: f64,
    pub direction_unit: [f64; 3],
    pub af_thickness_m: f64,
    pub af_anisotropy_j_per_m3: f64,
    pub target_cell_or_node_ids: *const u32,
    pub face_area_m2: *const f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_mtj_interfacial_anisotropy_desc_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub face_count: u32,
    pub vcma_enabled: u32,
    pub pointer_space: u32,
    pub reserved1: u32,
    pub k_s_j_per_m2: f64,
    pub vcma_xi_j_per_v_m: f64,
    pub barrier_thickness_m: f64,
    pub normal_unit: [f64; 3],
    pub target_cell_or_node_ids: *const u32,
    pub face_area_m2: *const f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct fullmag_mtj_tunnel_barrier_desc_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub barrier_formulation: u32,
    pub refresh_mode: u32,
    pub reaction_on_reference: u32,
    pub breakdown_policy: u32,
    pub g_p_s_per_m2: f64,
    pub g_ap_s_per_m2: f64,
    pub v_half_v: f64,
    pub bdr_c1_p_per_v: f64,
    pub bdr_c2_p_per_v2: f64,
    pub bdr_c1_ap_per_v: f64,
    pub bdr_c2_ap_per_v2: f64,
    pub torkance_dl_a1: f64,
    pub torkance_dl_a2: f64,
    pub torkance_fl_b0: f64,
    pub torkance_fl_b1: f64,
    pub torkance_fl_b2: f64,
    pub v_breakdown_v: f64,
    pub refresh_epsilon_m: f64,
    pub stack_normal_unit: [f64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct fullmag_mtj_circuit_desc_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub topology: u32,
    pub dc_source_kind: u32,
    pub rf_enabled: u32,
    pub has_r_load: u32,
    pub z0_ohm: f64,
    pub r_series_ohm: f64,
    pub r_shunt_ohm: f64,
    pub c_pad_f: f64,
    pub l_field_line_h: f64,
    pub bias_tee_c_f: f64,
    pub bias_tee_l_h: f64,
    pub r_load_ohm: f64,
    pub dc_bias_si: f64,
    pub rf_v_th_peak_v: f64,
    pub rf_frequency_hz: f64,
    pub rf_phase_rad: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct fullmag_mtj_circuit_stage_state_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub time_s: f64,
    pub v_c_pad_v: f64,
    pub v_c_bias_tee_v: f64,
    pub i_l_bias_tee_a: f64,
    pub i_l_field_line_a: f64,
    pub v_mtj_v: f64,
    pub i_mtj_a: f64,
    pub i_field_line_a: f64,
    pub r_mtj_ohm: f64,
    pub g_mtj_s: f64,
    pub max_barrier_voltage_v: f64,
    pub lockin_v_dc_acc: f64,
    pub lockin_in_phase_acc: f64,
    pub lockin_quad_acc: f64,
    pub lockin_weight_s: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct fullmag_mtj_electrical_observables_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub time_s: f64,
    pub mtj_resistance_ohm: f64,
    pub mtj_conductance_s: f64,
    pub mtj_voltage_v: f64,
    pub mtj_current_a: f64,
    pub mtj_tmr_ratio: f64,
    pub mtj_joule_power_w: f64,
    pub mtj_breakdown_ratio: f64,
    pub spin_diode_rectified_voltage_v: f64,
    pub spin_diode_in_phase_v: f64,
    pub spin_diode_quadrature_v: f64,
    pub spin_diode_sensitivity_v_per_w: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct fullmag_vortex_core_state_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub time_s: f64,
    pub x_core_m: f64,
    pub y_core_m: f64,
    pub core_radius_m: f64,
    pub core_local_energy_j: f64,
    pub polarity: i32,
    pub chirality: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mtj_iec_desc_v1 {
    pub base: fullmag_mtj_interlayer_exchange_desc_v1,
    pub lower_layer_index: u32,
    pub upper_layer_index: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mtj_eb_desc_v1 {
    pub base: fullmag_mtj_exchange_bias_desc_v1,
    pub target_layer_index: u32,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mtj_ipma_desc_v1 {
    pub base: fullmag_mtj_interfacial_anisotropy_desc_v1,
    pub target_layer_index: u32,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct fullmag_mtj_complex64_v1 {
    pub re: f64,
    pub im: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mtj_charge_layer_desc_v1 {
    pub is_magnetic_layer: u32,
    pub magnetic_layer_index: u32,
    pub nx: u32,
    pub ny: u32,
    pub nz: u32,
    pub reserved0: u32,
    pub dx_m: f64,
    pub dy_m: f64,
    pub dz_m: f64,
    pub origin_z_m: f64,
    pub sigma_scalar_spm: f64,
    pub sigma_cell_spm: *const f64,
    pub active_mask: *const u8,
    pub cell_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mtj_tunnel_barrier_desc_v1 {
    pub base: fullmag_mtj_tunnel_barrier_desc_v1,
    pub lower_charge_layer_index: u32,
    pub upper_charge_layer_index: u32,
    pub lower_mag_layer_index: u32,
    pub upper_mag_layer_index: u32,
    pub pair_count: u32,
    pub pointer_space: u32,
    pub enable_stt: u32,
    pub reserved0: u32,
    pub lower_cell_ids: *const u32,
    pub upper_cell_ids: *const u32,
    pub face_area_m2: *const f64,
    pub barrier_thickness_m: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mtj_vcma_binding_v1 {
    pub ipma_index: u32,
    pub tunnel_barrier_index: u32,
    pub face_count: u32,
    pub reserved0: u32,
    pub ipma_to_barrier_face_map: *const u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mtj_oersted_kernel_pair_v1 {
    pub dst_mag_layer: u32,
    pub src_cond_layer: u32,
    pub dst_iz: u32,
    pub src_iz: u32,
    pub fft_nx: u32,
    pub fft_ny: u32,
    pub fft_nz: u32,
    pub kernel_kind: u32,
    pub gx: *const fullmag_mtj_complex64_v1,
    pub gy: *const fullmag_mtj_complex64_v1,
    pub gz: *const fullmag_mtj_complex64_v1,
    pub kernel_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mtj_transport_stack_desc_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub charge_layers: *const fullmag_fdm_mtj_charge_layer_desc_v1,
    pub charge_layer_count: u32,
    pub barrier_count: u32,
    pub barriers: *const fullmag_fdm_mtj_tunnel_barrier_desc_v1,
    pub vcma_bindings: *const fullmag_fdm_mtj_vcma_binding_v1,
    pub vcma_binding_count: u32,
    pub bottom_terminal_layer_index: u32,
    pub top_terminal_layer_index: u32,
    pub bottom_terminal_cell_count: u32,
    pub bottom_terminal_cells: *const u32,
    pub top_terminal_cells: *const u32,
    pub top_terminal_cell_count: u32,
    pub cg_max_iters: u32,
    pub interlayer_contact_resistance_ohm_m2: *const f64,
    pub cg_rel_tol: f64,
    pub flux_balance_tol: f64,
    pub newton_max_iters: u32,
    pub oersted_enabled: u32,
    pub oersted_lead_closure: u32,
    pub oersted_kernel_count: u32,
    pub oersted_kernels: *const fullmag_fdm_mtj_oersted_kernel_pair_v1,
    pub field_line_basis_xyz_per_mag_layer: *const *const f64,
    pub field_line_basis_layer_count: u32,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mtj_circuit_attach_desc_v1 {
    pub base: fullmag_mtj_circuit_desc_v1,
    pub tunnel_barrier_index: u32,
    pub ideal_bias_tee: u32,
    pub lockin_enabled: u32,
    pub newton_max_iters: u32,
    pub newton_tol_v: f64,
    pub lockin_window_start_s: f64,
    pub lockin_window_end_s: f64,
    pub dc_envelope_program: *const f64,
    pub dc_envelope_program_len: u64,
    pub fl_ext_program: *const f64,
    pub fl_ext_program_len: u64,
    pub initial_state: *const fullmag_mtj_circuit_stage_state_v1,
    pub fl_ext_current_a: f64,
    pub v_dc_baseline_v: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct fullmag_fdm_mtj_breakdown_info_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub triggered: u32,
    pub barrier_index: u32,
    pub peak_face_index: u32,
    pub peak_lower_cell: u32,
    pub peak_upper_cell: u32,
    pub reserved0: u32,
    pub time_s: f64,
    pub peak_voltage_v: f64,
    pub v_breakdown_v: f64,
    pub breakdown_ratio: f64,
}

pub const FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED: u32 = 1 << 0;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct fullmag_mtj_vortex_tracker_config_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub target_layer_index: u32,
    pub enabled: u32,
    pub min_abs_mz: f64,
    pub weight_power: f64,
    pub chirality_r_in_m: f64,
    pub local_energy_aperture_m: f64,
    pub origin_x_m: f64,
    pub origin_y_m: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_regional_field_drive_waveform {
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_CONSTANT = 0,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINUSOIDAL = 1,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PULSE = 2,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PIECEWISE_LINEAR = 3,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINC_PULSE = 4,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_HOST_MULTIPLIER = 5,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_regional_field_drive_time_origin {
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL = 0,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_ABSOLUTE = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_regional_field_drive_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub field_xyz: *const f64,
    pub field_len: u64,
    pub waveform: fullmag_fdm_regional_field_drive_waveform,
    pub time_origin: fullmag_fdm_regional_field_drive_time_origin,
    pub stage_start_time_s: f64,
    pub frequency_hz: f64,
    pub phase_rad: f64,
    pub offset: f64,
    pub t_on_s: f64,
    pub t_off_s: f64,
    pub cutoff_hz: f64,
    pub t0_s: f64,
    pub amplitude: f64,
    pub piecewise_points: *const f64,
    pub piecewise_point_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_regional_field_drive_desc_v2 {
    pub drive: fullmag_fdm_regional_field_drive_desc_v1,
    pub waveform_origin_time_s: f64,
}

/// v3: the time program (`fullmag_time_expr.v1`) of a HOST_MULTIPLIER drive.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_regional_field_drive_desc_v3 {
    pub drive: fullmag_fdm_regional_field_drive_desc_v2,
    pub time_program: *const f64,
    pub time_program_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_llg_checkpoint_info_v2 {
    pub schema_version: u32,
    pub struct_size: u32,
    pub integrator: u32,
    pub precision: u32,
    pub requested_backend: u32,
    pub resolved_backend: u32,
    pub executed_backend: u32,
    pub requested_policy: u32,
    pub resolved_policy: u32,
    pub execution_realization: u32,
    pub device_ordinal: i32,
    pub array_mask: u32,
    pub cell_count: u64,
    pub payload_bytes: u64,
    pub step_count: u64,
    pub accepted_step_index: u64,
    pub accepted_state_revision: u64,
    pub current_time: f64,
    pub current_dt: f64,
    pub transport_attempt_generation: u64,
    pub rhs_source_revision: u64,
    pub rhs_field_revision: u64,
    pub rhs_transport_revision: u64,
    pub projection_policy_identity: u64,
    pub fsal_valid: u32,
    pub abm_startup: u32,
    pub abm_last_dt: f64,
    pub adaptive_enabled: u32,
    pub adaptive_has_previous_error: u32,
    pub adaptive_previous_error: f64,
    pub fsal_accepted_state_revision: u64,
    pub fsal_accepted_time_bits: u64,
    pub fsal_accepted_dt_bits: u64,
    pub fsal_source_revision: u64,
    pub fsal_field_revision: u64,
    pub fsal_transport_revision: u64,
    pub fsal_transport_state_identity: u64,
    pub fsal_projection_policy_identity: u64,
    pub fsal_integrator_identity: u32,
    pub fsal_precision_identity: u32,
}

pub const FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V3: u32 = 3;
pub const FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V4: u32 = 4;
pub const FULLMAG_FDM_CHECKPOINT_EXECUTION_IDENTITY_ABI_V3: u32 = 3;
pub const FULLMAG_FDM_WORKSPACE_DEPENDENCY_IDENTITY_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_CHECKPOINT_BACKEND_AUTO: u32 = 2;
pub const FULLMAG_FDM_CHECKPOINT_POLICY_STRICT: u32 = 1;
pub const FULLMAG_FDM_CHECKPOINT_POLICY_EXTENDED: u32 = 2;
pub const FULLMAG_FDM_CHECKPOINT_DEVICE_AUTO: u32 = 1;
pub const FULLMAG_FDM_CHECKPOINT_DEVICE_GPU: u32 = 2;
pub const FULLMAG_FDM_CHECKPOINT_RNG_NONE: u32 = 0;
pub const FULLMAG_FDM_CHECKPOINT_RNG_CURAND_PHILOX4X32_10: u32 = 1;
pub const FULLMAG_FDM_CHECKPOINT_RNG_REALIZATION_DISABLED: u32 = 0;
pub const FULLMAG_FDM_CHECKPOINT_RNG_REALIZATION_CUDA_FP32: u32 = 1;
pub const FULLMAG_FDM_CHECKPOINT_RNG_REALIZATION_CUDA_FP64: u32 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_checkpoint_execution_identity_v3 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub requested_backend: u32,
    pub resolved_backend: u32,
    pub executed_backend: u32,
    pub requested_policy: u32,
    pub resolved_policy: u32,
    pub executed_policy: u32,
    pub requested_realization: u32,
    pub resolved_realization: u32,
    pub executed_realization: u32,
    pub requested_device: u32,
    pub resolved_device: u32,
    pub executed_device: u32,
    pub requested_precision: u32,
    pub resolved_precision: u32,
    pub executed_precision: u32,
    pub requested_integrator: u32,
    pub resolved_integrator: u32,
    pub executed_integrator: u32,
    pub device_ordinal: i32,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_workspace_dependency_identity_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub grid_nx: u32,
    pub grid_ny: u32,
    pub grid_nz: u32,
    pub fft_nx: u32,
    pub fft_ny: u32,
    pub fft_nz: u32,
    pub precision: u32,
    pub integrator: u32,
    pub periodic_axis_mask: u32,
    pub reserved0: u32,
    pub grid_dx: f64,
    pub grid_dy: f64,
    pub grid_dz: f64,
    pub mask_topology_sha256: [u8; 32],
    pub material_layout_sha256: [u8; 32],
    pub spectra_sha256: [u8; 32],
    pub dependency_sha256: [u8; 32],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_llg_checkpoint_info_v3 {
    pub schema_version: u32,
    pub struct_size: u32,
    pub execution_identity: fullmag_fdm_checkpoint_execution_identity_v3,
    pub array_mask: u32,
    pub reserved0: u32,
    pub cell_count: u64,
    pub payload_bytes: u64,
    pub step_count: u64,
    pub accepted_step_index: u64,
    pub accepted_state_revision: u64,
    pub current_time: f64,
    pub current_dt: f64,
    pub thermal_seed: u64,
    pub rng_algorithm: u32,
    pub rng_realization: u32,
    pub transport_attempt_generation: u64,
    pub rhs_source_revision: u64,
    pub rhs_field_revision: u64,
    pub rhs_transport_revision: u64,
    pub projection_policy_identity: u64,
    pub fsal_valid: u32,
    pub abm_startup: u32,
    pub abm_last_dt: f64,
    pub adaptive_enabled: u32,
    pub adaptive_has_previous_error: u32,
    pub adaptive_previous_error: f64,
    pub fsal_accepted_state_revision: u64,
    pub fsal_accepted_time_bits: u64,
    pub fsal_accepted_dt_bits: u64,
    pub fsal_source_revision: u64,
    pub fsal_field_revision: u64,
    pub fsal_transport_revision: u64,
    pub fsal_transport_state_identity: u64,
    pub fsal_projection_policy_identity: u64,
    pub fsal_integrator_identity: u32,
    pub fsal_precision_identity: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_llg_checkpoint_info_v4 {
    pub schema_version: u32,
    pub struct_size: u32,
    pub execution_identity: fullmag_fdm_checkpoint_execution_identity_v3,
    pub workspace_dependency_identity: fullmag_fdm_workspace_dependency_identity_v1,
    pub array_mask: u32,
    pub reserved0: u32,
    pub cell_count: u64,
    pub payload_bytes: u64,
    pub step_count: u64,
    pub accepted_step_index: u64,
    pub accepted_state_revision: u64,
    pub current_time: f64,
    pub current_dt: f64,
    pub thermal_seed: u64,
    pub rng_algorithm: u32,
    pub rng_realization: u32,
    pub transport_attempt_generation: u64,
    pub rhs_source_revision: u64,
    pub rhs_field_revision: u64,
    pub rhs_transport_revision: u64,
    pub projection_policy_identity: u64,
    pub fsal_valid: u32,
    pub abm_startup: u32,
    pub abm_last_dt: f64,
    pub adaptive_enabled: u32,
    pub adaptive_has_previous_error: u32,
    pub adaptive_previous_error: f64,
    pub fsal_accepted_state_revision: u64,
    pub fsal_accepted_time_bits: u64,
    pub fsal_accepted_dt_bits: u64,
    pub fsal_source_revision: u64,
    pub fsal_field_revision: u64,
    pub fsal_transport_revision: u64,
    pub fsal_transport_state_identity: u64,
    pub fsal_projection_policy_identity: u64,
    pub fsal_integrator_identity: u32,
    pub fsal_precision_identity: u32,
}

// ── Step stats ──

#[repr(C)]
#[derive(Debug, Clone, Copy)]
#[allow(non_snake_case)]
pub struct fullmag_fdm_step_stats {
    pub step: u64,
    pub time_seconds: f64,
    pub dt_seconds: f64,
    pub exchange_energy_joules: f64,
    pub demag_energy_joules: f64,
    pub external_energy_joules: f64,
    pub anisotropy_energy_joules: f64,
    pub cubic_energy_joules: f64,
    pub dmi_energy_joules: f64,
    pub total_energy_joules: f64,
    pub max_effective_field_amplitude: f64,
    pub max_demag_field_amplitude: f64,
    pub max_rhs_amplitude: f64,
    pub max_torque_Apm: f64,
    pub suggested_next_dt: f64,
    pub wall_time_ns: u64,
    pub hot_loop_d2h_bytes: u64,
    pub hot_loop_host_sync_count: u64,
    pub hot_loop_control_scalar_d2h_bytes: u64,
    pub hot_loop_control_scalar_host_sync_count: u64,
    pub multilayer_refresh_count: u64,
    pub multilayer_forward_fft_count: u64,
    pub multilayer_inverse_fft_count: u64,
    pub multilayer_pair_accumulation_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_multilayer_layer_scalars_v1 {
    pub e_ex: f64,
    pub e_demag: f64,
    pub e_ext: f64,
    pub e_ani: f64,
    pub e_dmi: f64,
    pub e_rotated_dmi: f64,
    pub e_total: f64,
    pub mx: f64,
    pub my: f64,
    pub mz: f64,
    pub m_weight: f64,
    pub max_torque_apm: f64,
    pub max_rhs_per_s: f64,
    pub max_h_eff: f64,
    pub max_h_demag: f64,
    pub active_cell_count: u64,
}

pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1: usize = 51;
pub type fullmag_fdm_adaptive_attempt_decision_v1 = u32;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_ACCEPTED: fullmag_fdm_adaptive_attempt_decision_v1 = 1;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_RETRY: fullmag_fdm_adaptive_attempt_decision_v1 = 2;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_FAILED: fullmag_fdm_adaptive_attempt_decision_v1 = 3;
pub type fullmag_fdm_adaptive_attempt_reason_v1 = u32;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_WITHIN_TOLERANCE: fullmag_fdm_adaptive_attempt_reason_v1 = 1;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_ERROR_ABOVE_TOLERANCE:
    fullmag_fdm_adaptive_attempt_reason_v1 = 2;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_DT_MIN_EXHAUSTED: fullmag_fdm_adaptive_attempt_reason_v1 = 3;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_INVALID_TIMESTEP: fullmag_fdm_adaptive_attempt_reason_v1 = 4;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_INVALID_CURRENT_ERROR:
    fullmag_fdm_adaptive_attempt_reason_v1 = 5;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_INVALID_PREVIOUS_ERROR:
    fullmag_fdm_adaptive_attempt_reason_v1 = 6;
pub const FULLMAG_FDM_ADAPTIVE_ATTEMPT_RETRY_LIMIT_EXHAUSTED:
    fullmag_fdm_adaptive_attempt_reason_v1 = 7;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_adaptive_attempt_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub attempt_index: u32,
    pub decision: fullmag_fdm_adaptive_attempt_decision_v1,
    pub reason: fullmag_fdm_adaptive_attempt_reason_v1,
    pub reserved0: u32,
    pub dt_attempt_seconds: f64,
    pub normalized_error: f64,
    pub ratio: f64,
    pub dt_next_seconds: f64,
}

pub const FULLMAG_FDM_ADAPTIVE_BATCH_STEP_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_ADAPTIVE_BATCH_STEP_CAPACITY_V1: usize = 64;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_adaptive_batch_step_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub decision: fullmag_fdm_adaptive_attempt_decision_v1,
    pub reason: fullmag_fdm_adaptive_attempt_reason_v1,
    pub step: u64,
    pub time_seconds: f64,
    pub dt_seconds: f64,
    pub suggested_next_dt_seconds: f64,
    pub normalized_error: f64,
    pub rejected_attempts: u32,
    pub reserved0: u32,
}

// ── Device info ──

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_device_info {
    pub name: [c_char; 128],
    pub compute_capability_major: i32,
    pub compute_capability_minor: i32,
    pub driver_version: i32,
    pub runtime_version: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_snapshot_desc {
    pub cell_count: u64,
    pub component_count: u32,
    pub scalar_bytes: u32,
    pub scalar_type: fullmag_fdm_snapshot_scalar_type,
}

// ── Opaque handle ──

#[repr(C)]
pub struct fullmag_fdm_backend {
    _private: [u8; 0],
}

pub type fullmag_fdm_fsal_invalidation_reason = u32;
pub const FULLMAG_FDM_FSAL_INVALIDATION_NONE: fullmag_fdm_fsal_invalidation_reason = 0;
pub const FULLMAG_FDM_FSAL_INVALIDATION_CACHE_EMPTY: fullmag_fdm_fsal_invalidation_reason = 1;
pub const FULLMAG_FDM_FSAL_INVALIDATION_UNKNOWN_IDENTITY: fullmag_fdm_fsal_invalidation_reason = 2;
pub const FULLMAG_FDM_FSAL_INVALIDATION_THERMAL_ACTIVE: fullmag_fdm_fsal_invalidation_reason = 3;
pub const FULLMAG_FDM_FSAL_INVALIDATION_WAVEFORM_DISCONTINUITY:
    fullmag_fdm_fsal_invalidation_reason = 4;
pub const FULLMAG_FDM_FSAL_INVALIDATION_STATE_MISMATCH: fullmag_fdm_fsal_invalidation_reason = 5;
pub const FULLMAG_FDM_FSAL_INVALIDATION_TIME_MISMATCH: fullmag_fdm_fsal_invalidation_reason = 6;
pub const FULLMAG_FDM_FSAL_INVALIDATION_SOURCE_MISMATCH: fullmag_fdm_fsal_invalidation_reason = 7;
pub const FULLMAG_FDM_FSAL_INVALIDATION_FIELD_MISMATCH: fullmag_fdm_fsal_invalidation_reason = 8;
pub const FULLMAG_FDM_FSAL_INVALIDATION_TRANSPORT_STATE_MISMATCH:
    fullmag_fdm_fsal_invalidation_reason = 9;
pub const FULLMAG_FDM_FSAL_INVALIDATION_PROJECTION_MISMATCH: fullmag_fdm_fsal_invalidation_reason =
    10;
pub const FULLMAG_FDM_FSAL_INVALIDATION_REALIZATION_MISMATCH: fullmag_fdm_fsal_invalidation_reason =
    11;
pub const FULLMAG_FDM_FSAL_INVALIDATION_REJECTED_STEP: fullmag_fdm_fsal_invalidation_reason = 12;
pub const FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR: fullmag_fdm_fsal_invalidation_reason = 13;
pub const FULLMAG_FDM_FSAL_INVALIDATION_CHECKPOINT_RESTORE: fullmag_fdm_fsal_invalidation_reason =
    14;
pub const FULLMAG_FDM_FSAL_INVALIDATION_STALE_PUBLICATION: fullmag_fdm_fsal_invalidation_reason =
    15;
pub const FULLMAG_FDM_FSAL_INVALIDATION_REASON_COUNT: usize = 16;

pub const FULLMAG_FDM_FSAL_TELEMETRY_ABI_V1: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_fsal_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub fsal_reused: u32,
    pub fsal_invalidation_reason: fullmag_fdm_fsal_invalidation_reason,
    pub fsal_invalidation_count: u64,
    pub rhs_evaluations_saved: u64,
    pub thermal_rng_draws: u64,
    pub accepted_step_index: u64,
    pub stale_publication_count: u64,
    pub transaction_commit_count: u64,
}

pub const FULLMAG_FDM_FSAL_TELEMETRY_ABI_V2: u32 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_fsal_telemetry_v2 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub fsal_reused: u32,
    pub fsal_invalidation_reason: fullmag_fdm_fsal_invalidation_reason,
    pub fsal_invalidation_count: u64,
    pub rhs_evaluations_saved: u64,
    pub thermal_rng_draws: u64,
    pub accepted_step_index: u64,
    pub stale_publication_count: u64,
    pub transaction_commit_count: u64,
    pub invalidation_reason_counts: [u64; FULLMAG_FDM_FSAL_INVALIDATION_REASON_COUNT],
}

pub const FULLMAG_FDM_STEP_TRANSACTION_TELEMETRY_ABI_V1: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_step_transaction_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub accounting_valid: u32,
    pub reserved0: u32,
    pub capture_count: u64,
    pub rollback_count: u64,
    pub capture_d2d_bytes: u64,
    pub rollback_d2d_bytes: u64,
    pub rollback_latency_total_ns: u64,
    pub rollback_latency_max_ns: u64,
    pub accepted_step_index: u64,
    pub attempt_generation: u64,
    pub thermal_rng_draws: u64,
    pub stale_publication_count: u64,
}

pub const FULLMAG_FDM_ENDPOINT_CACHE_TELEMETRY_ABI_V1: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_endpoint_cache_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub cache_identity_valid: u32,
    pub stats_valid: u32,
    pub accepted_state_revision: u64,
    pub accepted_time_bits: u64,
    pub source_revision: u64,
    pub field_revision: u64,
    pub transport_revision: u64,
    pub projection_policy_identity: u64,
    pub valid_field_mask: u64,
    pub refresh_request_count: u64,
    pub refresh_execution_count: u64,
    pub refresh_cache_hit_count: u64,
    pub invalidation_count: u64,
    pub stats_snapshot_request_count: u64,
    pub stats_snapshot_cache_hit_count: u64,
    pub field_snapshot_request_count: u64,
    pub field_snapshot_latency_total_ns: u64,
    pub field_snapshot_latency_max_ns: u64,
    pub exchange_evaluation_count: u64,
    pub demag_evaluation_count: u64,
    pub demag_forward_fft_count: u64,
    pub demag_inverse_fft_count: u64,
    pub effective_field_evaluation_count: u64,
    pub energy_reduction_count: u64,
    pub last_step_exchange_evaluation_count: u64,
    pub last_step_demag_evaluation_count: u64,
    pub last_step_demag_forward_fft_count: u64,
    pub last_step_demag_inverse_fft_count: u64,
    pub last_step_effective_field_evaluation_count: u64,
    pub last_step_energy_reduction_count: u64,
}

pub const FULLMAG_FDM_ADAPTIVE_EXECUTION_TELEMETRY_ABI_V1: u32 = 1;
pub type fullmag_fdm_adaptive_control_realization_v1 = u32;
pub const FULLMAG_FDM_ADAPTIVE_CONTROL_NOT_APPLICABLE: fullmag_fdm_adaptive_control_realization_v1 =
    0;
pub const FULLMAG_FDM_ADAPTIVE_CONTROL_LEGACY_HOST_READBACK:
    fullmag_fdm_adaptive_control_realization_v1 = 1;
pub const FULLMAG_FDM_ADAPTIVE_CONTROL_CUDA_CONDITIONAL_GRAPH:
    fullmag_fdm_adaptive_control_realization_v1 = 2;
pub const FULLMAG_FDM_ADAPTIVE_CONTROL_CUDA_CONDITIONAL_GRAPH_BATCHED:
    fullmag_fdm_adaptive_control_realization_v1 = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_adaptive_execution_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub realization: fullmag_fdm_adaptive_control_realization_v1,
    pub accounting_valid: u32,
    pub graph_build_count: u64,
    pub graph_launch_count: u64,
    pub terminal_control_d2h_bytes: u64,
    pub terminal_control_host_sync_count: u64,
    pub step_completion_host_sync_count: u64,
    pub stats_none_host_sync_count: u64,
}

pub const FULLMAG_FDM_PRECISION_POLICY_TELEMETRY_ABI_V1: u32 = 1;
pub type fullmag_fdm_precision_policy_realization_v1 = u32;
pub const FULLMAG_FDM_PRECISION_POLICY_FULL_DOUBLE: fullmag_fdm_precision_policy_realization_v1 = 1;
pub const FULLMAG_FDM_PRECISION_POLICY_SINGLE_STORAGE_FP64_REDUCTION:
    fullmag_fdm_precision_policy_realization_v1 = 2;
pub const FULLMAG_FDM_PRECISION_POLICY_METRIC_IDENTITY: u64 = 1 << 0;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_precision_policy_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub accounting_valid: u32,
    pub storage_precision: u32,
    pub compute_precision: u32,
    pub fft_precision: u32,
    pub reduction_precision: u32,
    pub realization: fullmag_fdm_precision_policy_realization_v1,
    pub metric_valid_mask: u64,
}

pub const FULLMAG_FDM_LOCAL_PIPELINE_TELEMETRY_ABI_V1: u32 = 1;
pub type fullmag_fdm_local_pipeline_policy_v1 = u32;
pub const FULLMAG_FDM_LOCAL_PIPELINE_POLICY_AUTO_SAFE: fullmag_fdm_local_pipeline_policy_v1 = 1;
pub type fullmag_fdm_local_pipeline_realization_v1 = u32;
pub const FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_NONE: fullmag_fdm_local_pipeline_realization_v1 =
    0;
pub const FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_DIRECT_FUSED:
    fullmag_fdm_local_pipeline_realization_v1 = 1;
pub const FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_DIRECT_UNFUSED:
    fullmag_fdm_local_pipeline_realization_v1 = 2;
pub const FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_CUDA_GRAPH_FUSED:
    fullmag_fdm_local_pipeline_realization_v1 = 3;
pub const FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_CUDA_GRAPH_UNFUSED:
    fullmag_fdm_local_pipeline_realization_v1 = 4;
pub const FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_MIXED: fullmag_fdm_local_pipeline_realization_v1 =
    5;

pub const FULLMAG_FDM_LOCAL_PIPELINE_METRIC_IDENTITY: u64 = 1 << 0;
pub const FULLMAG_FDM_LOCAL_PIPELINE_METRIC_DIRECT_SUBMISSIONS: u64 = 1 << 1;
pub const FULLMAG_FDM_LOCAL_PIPELINE_METRIC_CAPTURED_NODES: u64 = 1 << 2;
pub const FULLMAG_FDM_LOCAL_PIPELINE_METRIC_GRAPH_LIFECYCLE: u64 = 1 << 3;
pub const FULLMAG_FDM_LOCAL_PIPELINE_METRIC_GRAPH_EXECUTIONS: u64 = 1 << 4;
pub const FULLMAG_FDM_LOCAL_PIPELINE_METRIC_PROFILED_DRAM_BYTES: u64 = 1 << 5;
pub const FULLMAG_FDM_LOCAL_PIPELINE_METRIC_PROFILED_LAUNCH_TIME: u64 = 1 << 6;
pub const FULLMAG_FDM_LOCAL_PIPELINE_METRIC_PROFILED_OCCUPANCY: u64 = 1 << 7;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_local_pipeline_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub requested_policy: fullmag_fdm_local_pipeline_policy_v1,
    pub resolved_realization: fullmag_fdm_local_pipeline_realization_v1,
    pub executed_realization: fullmag_fdm_local_pipeline_realization_v1,
    pub accounting_valid: u32,
    pub precision: fullmag_fdm_precision,
    pub integrator: fullmag_fdm_integrator,
    pub metric_valid_mask: u64,
    pub required_operator_mask: u64,
    pub active_feature_mask: u64,
    pub source_revision: u64,
    pub field_revision: u64,
    pub direct_fused_field_rhs_launch_count: u64,
    pub direct_unfused_effective_field_launch_count: u64,
    pub direct_unfused_rhs_launch_count: u64,
    pub captured_fused_field_rhs_node_count: u64,
    pub captured_unfused_effective_field_node_count: u64,
    pub captured_unfused_rhs_node_count: u64,
    pub graph_build_count: u64,
    pub graph_replay_count: u64,
    pub graph_recapture_count: u64,
    pub graph_attempt_execution_count: u64,
    pub graph_fused_field_rhs_execution_count: u64,
    pub graph_unfused_effective_field_execution_count: u64,
    pub graph_unfused_rhs_execution_count: u64,
    pub profiled_dram_read_bytes: u64,
    pub profiled_dram_write_bytes: u64,
    pub profiled_launch_time_ns: u64,
    pub profiled_achieved_occupancy_permyriad: u64,
}

pub const FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_GPU_WORKSPACE_METRIC_IDENTITY: u64 = 1 << 0;
pub const FULLMAG_FDM_GPU_WORKSPACE_METRIC_ALLOCATIONS: u64 = 1 << 1;
pub const FULLMAG_FDM_GPU_WORKSPACE_METRIC_FFT_PLANS: u64 = 1 << 2;
pub const FULLMAG_FDM_GPU_WORKSPACE_METRIC_FOOTPRINT: u64 = 1 << 3;
pub const FULLMAG_FDM_GPU_WORKSPACE_METRIC_REVISIONS: u64 = 1 << 4;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_gpu_workspace_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub accounting_valid: u32,
    pub setup_complete: u32,
    pub precision: fullmag_fdm_precision,
    pub integrator: fullmag_fdm_integrator,
    pub metric_valid_mask: u64,
    pub workspace_revision: u64,
    pub source_revision: u64,
    pub field_revision: u64,
    pub setup_device_allocation_count: u64,
    pub setup_device_allocation_bytes: u64,
    pub total_device_allocation_count: u64,
    pub total_device_allocation_bytes: u64,
    pub step_device_allocation_count: u64,
    pub step_device_allocation_bytes: u64,
    pub setup_fft_plan_creation_count: u64,
    pub total_fft_plan_creation_count: u64,
    pub step_fft_plan_creation_count: u64,
    pub prepared_fft_workspace_count: u64,
    pub workspace_bytes: u64,
    pub peak_vram_bytes: u64,
    pub observed_step_count: u64,
}

pub const FULLMAG_FDM_ADAPTIVE_NUMERICS_TELEMETRY_ABI_V1: u32 = 1;
pub type fullmag_fdm_embedded_error_semantics_v1 = u32;
pub const FULLMAG_FDM_EMBEDDED_ERROR_PRE_PROJECTION_DIFFERENCE:
    fullmag_fdm_embedded_error_semantics_v1 = 1;
pub type fullmag_fdm_norm_defect_semantics_v1 = u32;
pub const FULLMAG_FDM_NORM_DEFECT_POST_PROJECTION_ABS_UNIT: fullmag_fdm_norm_defect_semantics_v1 =
    1;
pub const FULLMAG_FDM_NORM_DEFECT_PRE_PROJECTION_ABS_UNIT: fullmag_fdm_norm_defect_semantics_v1 =
    2;
pub type fullmag_fdm_spin_rotation_semantics_v1 = u32;
pub const FULLMAG_FDM_SPIN_ROTATION_ATTEMPT_GEODESIC_RADIANS:
    fullmag_fdm_spin_rotation_semantics_v1 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_adaptive_numerics_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub embedded_error_semantics: fullmag_fdm_embedded_error_semantics_v1,
    pub norm_defect_semantics: fullmag_fdm_norm_defect_semantics_v1,
    pub spin_rotation_semantics: fullmag_fdm_spin_rotation_semantics_v1,
    pub accounting_valid: u32,
    pub terminal_observation_count: u64,
    pub decision_comparison_count: u64,
    pub decision_divergence_count: u64,
    pub last_terminal_normalized_error: f64,
    pub last_terminal_max_norm_defect: f64,
    pub last_terminal_max_spin_rotation_radians: f64,
    pub max_attempt_normalized_error: f64,
    pub max_attempt_norm_defect: f64,
    pub max_attempt_spin_rotation_radians: f64,
}

pub const FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2: u32 = 2;
pub type fullmag_fdm_execution_class_v1 = u32;
pub const FULLMAG_FDM_EXECUTION_UNKNOWN: fullmag_fdm_execution_class_v1 = 0;
pub const FULLMAG_FDM_EXECUTION_DEVICE_RESIDENT: fullmag_fdm_execution_class_v1 = 1;
pub const FULLMAG_FDM_EXECUTION_GPU_OPERATOR_HOST_CONTROL: fullmag_fdm_execution_class_v1 = 2;
pub const FULLMAG_FDM_EXECUTION_HYBRID: fullmag_fdm_execution_class_v1 = 3;
pub const FULLMAG_FDM_EXECUTION_CPU: fullmag_fdm_execution_class_v1 = 4;

pub type fullmag_fdm_executed_backend_v1 = u32;
pub const FULLMAG_FDM_EXECUTED_UNKNOWN: fullmag_fdm_executed_backend_v1 = 0;
pub const FULLMAG_FDM_EXECUTED_CUDA_FDM: fullmag_fdm_executed_backend_v1 = 1;

pub type fullmag_fdm_operator_location_v1 = u32;
pub const FULLMAG_FDM_LOCATION_UNKNOWN: fullmag_fdm_operator_location_v1 = 0;
pub const FULLMAG_FDM_LOCATION_DEVICE: fullmag_fdm_operator_location_v1 = 1;
pub const FULLMAG_FDM_LOCATION_HOST: fullmag_fdm_operator_location_v1 = 2;
pub const FULLMAG_FDM_LOCATION_MIXED: fullmag_fdm_operator_location_v1 = 3;
pub const FULLMAG_FDM_LOCATION_HOST_SCALAR: fullmag_fdm_operator_location_v1 = 4;

pub const FULLMAG_FDM_OPERATOR_LLG_INTEGRATOR: u64 = 1 << 0;
pub const FULLMAG_FDM_OPERATOR_EXCHANGE: u64 = 1 << 1;
pub const FULLMAG_FDM_OPERATOR_DEMAG: u64 = 1 << 2;
pub const FULLMAG_FDM_OPERATOR_DMI: u64 = 1 << 3;
pub const FULLMAG_FDM_OPERATOR_ANISOTROPY: u64 = 1 << 4;
pub const FULLMAG_FDM_OPERATOR_REDUCTION: u64 = 1 << 5;
pub const FULLMAG_FDM_OPERATOR_EXTERNAL_FIELD: u64 = 1 << 6;
pub const FULLMAG_FDM_OPERATOR_MASKS: u64 = 1 << 7;
pub const FULLMAG_FDM_OPERATOR_MAGNETOELASTIC: u64 = 1 << 8;
pub const FULLMAG_FDM_OPERATOR_THERMAL: u64 = 1 << 9;
pub const FULLMAG_FDM_OPERATOR_ZHANG_LI_STT: u64 = 1 << 10;
pub const FULLMAG_FDM_OPERATOR_SLONCZEWSKI_STT: u64 = 1 << 11;
pub const FULLMAG_FDM_OPERATOR_SOT: u64 = 1 << 12;
pub const FULLMAG_FDM_OPERATOR_OERSTED: u64 = 1 << 13;
pub const FULLMAG_FDM_OPERATOR_BOUNDARY_CORRECTION: u64 = 1 << 14;
pub const FULLMAG_FDM_OPERATOR_MULTILAYER_TRANSFER: u64 = 1 << 15;
pub const FULLMAG_FDM_OPERATOR_MULTILAYER_INTERACTIONS: u64 = 1 << 16;
pub const FULLMAG_FDM_OPERATOR_MULTILAYER_DEMAG: u64 = 1 << 17;
pub const FULLMAG_FDM_OPERATOR_GPU_TRANSPORT: u64 = 1 << 18;
pub const FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_VERLET: u64 = 1 << 19;
pub const FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_IMEX_Z: u64 = 1 << 20;
pub const FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE: u64 = 1 << 21;
pub const FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE: u64 = 1 << 22;
pub const FULLMAG_FDM_OPERATOR_PIEZO_GAUSS_SOLVE: u64 = 1 << 23;
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_execution_receipt_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub execution_class: fullmag_fdm_execution_class_v1,
    pub executed_backend: fullmag_fdm_executed_backend_v1,
    pub device_ordinal: i32,
    // Raw integer discriminants are intentional: receipt validation must be
    // able to reject unknown native values without constructing an invalid
    // Rust enum.
    pub precision: u32,
    pub integrator: u32,
    pub reserved0: u32,
    pub required_operator_mask: u64,
    pub device_operator_mask: u64,
    pub host_operator_mask: u64,
    pub reduction_location: fullmag_fdm_operator_location_v1,
    pub control_location: fullmag_fdm_operator_location_v1,
    pub fallback_count: u64,
    pub setup_full_vector_h2d_count: u64,
    pub setup_full_vector_h2d_bytes: u64,
    pub hot_loop_full_vector_h2d_count: u64,
    pub hot_loop_full_vector_h2d_bytes: u64,
    pub hot_loop_full_vector_d2h_count: u64,
    pub hot_loop_full_vector_d2h_bytes: u64,
    pub hot_loop_host_compute_count: u64,
    pub hot_loop_host_sync_count: u64,
    pub hot_loop_control_scalar_d2h_bytes: u64,
    pub hot_loop_control_scalar_host_sync_count: u64,
    pub setup_full_vector_d2h_count: u64,
    pub setup_full_vector_d2h_bytes: u64,
    pub observation_full_vector_h2d_count: u64,
    pub observation_full_vector_h2d_bytes: u64,
    pub observation_full_vector_d2h_count: u64,
    pub observation_full_vector_d2h_bytes: u64,
    pub accounting_valid: u32,
    pub reserved1: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_execution_receipt_v2 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub execution_class: fullmag_fdm_execution_class_v1,
    pub executed_backend: fullmag_fdm_executed_backend_v1,
    pub device_ordinal: i32,
    pub precision: u32,
    pub integrator: u32,
    pub reserved0: u32,
    pub required_operator_mask: u64,
    pub device_operator_mask: u64,
    pub host_operator_mask: u64,
    pub resolved_unknown_operator_mask: u64,
    pub executed_device_operator_mask: u64,
    pub executed_host_operator_mask: u64,
    pub executed_unknown_operator_mask: u64,
    pub reduction_location: fullmag_fdm_operator_location_v1,
    pub control_location: fullmag_fdm_operator_location_v1,
    pub fallback_count: u64,
    pub setup_full_vector_h2d_count: u64,
    pub setup_full_vector_h2d_bytes: u64,
    pub hot_loop_full_vector_h2d_count: u64,
    pub hot_loop_full_vector_h2d_bytes: u64,
    pub hot_loop_full_vector_d2h_count: u64,
    pub hot_loop_full_vector_d2h_bytes: u64,
    pub hot_loop_host_compute_count: u64,
    pub hot_loop_host_sync_count: u64,
    pub hot_loop_control_scalar_d2h_bytes: u64,
    pub hot_loop_control_scalar_host_sync_count: u64,
    pub setup_full_vector_d2h_count: u64,
    pub setup_full_vector_d2h_bytes: u64,
    pub observation_full_vector_h2d_count: u64,
    pub observation_full_vector_h2d_bytes: u64,
    pub observation_full_vector_d2h_count: u64,
    pub observation_full_vector_d2h_bytes: u64,
    pub accounting_valid: u32,
    pub reserved1: u32,
}

#[cfg(test)]
mod execution_receipt_v1_layout_tests {
    use super::*;

    #[test]
    fn c_and_rust_receipt_layout_is_exact() {
        include!(concat!(
            env!("OUT_DIR"),
            "/execution_receipt_v1_layout_assertions.rs"
        ));
    }

    #[test]
    fn c_and_rust_receipt_values_are_exact() {
        include!(concat!(
            env!("OUT_DIR"),
            "/execution_receipt_v1_value_assertions.rs"
        ));
    }
}

#[cfg(test)]
mod execution_receipt_v2_layout_tests {
    use super::*;

    #[test]
    fn c_and_rust_receipt_v2_layout_is_exact() {
        include!(concat!(
            env!("OUT_DIR"),
            "/execution_receipt_v2_layout_assertions.rs"
        ));
    }
}

#[repr(C)]
pub struct fullmag_fdm_plan_ingestion_v2 {
    _private: [u8; 0],
}

#[repr(C)]
pub struct fullmag_fdm_field_snapshot {
    _private: [u8; 0],
}

#[repr(C)]
pub struct fullmag_fdm_preview_snapshot {
    _private: [u8; 0],
}

// ── FDM CPU steady charge + one-way spin transport ABI v1 ──

pub const FULLMAG_FDM_CPU_TRANSPORT_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY: usize = 64;
pub const FULLMAG_FDM_CPU_TRANSPORT_ERROR_CAPACITY: usize = 512;
pub const FULLMAG_FDM_CPU_TRANSPORT_OK: i32 = 0;
pub const FULLMAG_FDM_CPU_TRANSPORT_ERR_NULL: i32 = -100;
pub const FULLMAG_FDM_CPU_TRANSPORT_ERR_ABI: i32 = -101;
pub const FULLMAG_FDM_CPU_TRANSPORT_ERR_INVALID: i32 = -102;
pub const FULLMAG_FDM_CPU_TRANSPORT_ERR_BUFFER: i32 = -103;
pub const FULLMAG_FDM_CPU_TRANSPORT_ERR_UNSUPPORTED: i32 = -104;
pub const FULLMAG_FDM_CPU_TRANSPORT_ERR_CONVERGENCE: i32 = -105;
pub const FULLMAG_FDM_CPU_TRANSPORT_ERR_BALANCE: i32 = -106;
pub const FULLMAG_FDM_CPU_TRANSPORT_ERR_NUMERICAL: i32 = -107;
pub const FULLMAG_FDM_CPU_TRANSPORT_ERR_INTERNAL: i32 = -108;
pub const FULLMAG_FDM_CPU_TRANSPORT_DEVICE_CPU: u32 = 1;
pub const FULLMAG_FDM_CPU_TRANSPORT_DEVICE_GPU: u32 = 2;
pub const FULLMAG_FDM_CPU_TRANSPORT_PRECISION_F32: u32 = 1;
pub const FULLMAG_FDM_CPU_TRANSPORT_PRECISION_F64: u32 = 2;
pub const FULLMAG_FDM_CPU_CHARGE_BC_UNSET: u32 = 0;
pub const FULLMAG_FDM_CPU_CHARGE_BC_INSULATING: u32 = 1;
pub const FULLMAG_FDM_CPU_CHARGE_BC_VOLTAGE: u32 = 2;
pub const FULLMAG_FDM_CPU_CHARGE_BC_TOTAL_CURRENT: u32 = 3;
pub const FULLMAG_FDM_CPU_CHARGE_BC_SPECIFIED_OUTWARD_CURRENT_DENSITY: u32 = 4;
pub const FULLMAG_FDM_CPU_CHARGE_GAUGE_NONE: u32 = 0;
pub const FULLMAG_FDM_CPU_CHARGE_GAUGE_ZERO_MEAN: u32 = 1;
pub const FULLMAG_FDM_CPU_SPIN_BC_UNSET: u32 = 0;
pub const FULLMAG_FDM_CPU_SPIN_BC_INSULATING: u32 = 1;
pub const FULLMAG_FDM_CPU_SPIN_BC_SINK: u32 = 2;
pub const FULLMAG_FDM_CPU_SPIN_BC_SPECIFIED_POTENTIAL: u32 = 3;
pub const FULLMAG_FDM_CPU_SPIN_BC_SPECIFIED_OUTWARD_FLUX: u32 = 4;
pub const FULLMAG_FDM_CPU_SPIN_BC_PERIODIC: u32 = 5;
pub const FULLMAG_FDM_CPU_SPIN_INTERFACE_TRANSPARENT: u32 = 0;
pub const FULLMAG_FDM_CPU_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2: u32 = 1;
pub const FULLMAG_FDM_CPU_SPIN_INTERFACE_SML_RESERVOIR_V2: u32 = 2;
pub const FULLMAG_FDM_CPU_OERSTED_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY: usize = 96;
pub const FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY: usize = 80;
pub const FULLMAG_FDM_CPU_OERSTED_ERROR_CAPACITY: usize = 512;
pub const FULLMAG_FDM_CPU_OERSTED_OK: i32 = 0;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_NULL: i32 = -200;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_ABI: i32 = -201;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_INVALID: i32 = -202;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_BUFFER: i32 = -203;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_PERIODIC: i32 = -204;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_MISSING_CERTIFICATE: i32 = -205;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_STALE_CERTIFICATE: i32 = -206;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_OPEN_CIRCUIT: i32 = -207;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_CLOSURE: i32 = -208;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_NUMERICAL: i32 = -209;
pub const FULLMAG_FDM_CPU_OERSTED_ERR_INTERNAL: i32 = -210;
pub const FULLMAG_FDM_CPU_OERSTED_BOUNDARY_OPEN: u32 = 0;
pub const FULLMAG_FDM_CPU_OERSTED_BOUNDARY_PERIODIC: u32 = 1;
pub const FULLMAG_FDM_CPU_OERSTED_CLOSURE_CLOSED_GEOMETRY: u32 = 0;
pub const FULLMAG_FDM_CPU_OERSTED_CLOSURE_CERTIFIED_IMPORT: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_transport_grid_v1 {
    pub nx: u64,
    pub ny: u64,
    pub nz: u64,
    pub dx_m: f64,
    pub dy_m: f64,
    pub dz_m: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_f64_buffer_v1 {
    pub data: *mut f64,
    pub capacity: u64,
    pub length: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_charge_boundary_v1 {
    pub kind: u32,
    pub reserved: u32,
    pub value: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_spin_boundary_v1 {
    pub kind: u32,
    pub reserved: u32,
    pub potential_v: [f64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_specified_current_face_v1 {
    pub axis: u32,
    pub outward_normal_sign: i32,
    pub face_index: u64,
    pub adjacent_cell: u64,
    pub area_m2: f64,
    pub outward_current_density_a_per_m2: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_impressed_potential_jump_face_v1 {
    pub source_cut_index: u64,
    pub axis: u32,
    pub normal_sign: i32,
    pub negative_cell: u64,
    pub positive_cell: u64,
    pub potential_jump_v: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_transport_interface_v1 {
    pub interface_id: u64,
    pub axis: u32,
    pub kind: u32,
    pub negative_cell: u64,
    pub positive_cell: u64,
    pub from_cell: u64,
    pub to_cell: u64,
    pub g_up_s_per_m2: f64,
    pub g_down_s_per_m2: f64,
    pub g_r_s_per_m2: f64,
    pub g_i_s_per_m2: f64,
    pub magnetization: [f64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_charge_interface_observation_v1 {
    pub interface_id: u64,
    pub axis: u32,
    pub reserved: u32,
    pub negative_cell: u64,
    pub positive_cell: u64,
    pub from_cell: u64,
    pub to_cell: u64,
    pub g_up_s_per_m2: f64,
    pub g_down_s_per_m2: f64,
    pub from_potential_trace_v: f64,
    pub to_potential_trace_v: f64,
    pub delta_potential_trace_v: f64,
    pub from_to_current_density_a_per_m2: f64,
    pub global_face_current_density_a_per_m2: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_charge_interface_observation_buffer_v1 {
    pub data: *mut fullmag_fdm_cpu_charge_interface_observation_v1,
    pub capacity: u64,
    pub length: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_spin_interface_observation_v1 {
    pub interface_id: u64,
    pub axis: u32,
    pub reserved: u32,
    pub negative_cell: u64,
    pub positive_cell: u64,
    pub from_cell: u64,
    pub to_cell: u64,
    pub incoming_longitudinal_a_per_m2: [f64; 3],
    pub backflow_longitudinal_a_per_m2: [f64; 3],
    pub absorbed_transverse_a_per_m2: [f64; 3],
    pub negative_cell_flux_positive_axis_a_per_m2: [f64; 3],
    pub positive_cell_flux_positive_axis_a_per_m2: [f64; 3],
    pub from_side_outgoing_a_per_m2: [f64; 3],
    pub to_side_transmitted_a_per_m2: [f64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_spin_interface_observation_buffer_v1 {
    pub data: *mut fullmag_fdm_cpu_spin_interface_observation_v1,
    pub capacity: u64,
    pub length: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_spin_reaction_lengths_v1 {
    pub spin_flip_m: f64,
    pub exchange_m: f64,
    pub dephasing_m: f64,
}

#[repr(C)]
pub struct fullmag_fdm_cpu_charge_snapshot_v1 {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_transport_abi_layout_field_v1 {
    pub field_name: *const c_char,
    pub offset: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_transport_abi_layout_record_v1 {
    pub record_name: *const c_char,
    pub size: u64,
    pub alignment: u64,
    pub field_count: u64,
    pub fields: *const fullmag_fdm_cpu_transport_abi_layout_field_v1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_transport_abi_layout_manifest_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u64,
    pub record_count: u64,
    pub records: *const fullmag_fdm_cpu_transport_abi_layout_record_v1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_charge_request_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u64,
    pub grid: fullmag_fdm_cpu_transport_grid_v1,
    pub device: u32,
    pub precision: u32,
    pub conductivity_s_per_m: *const f64,
    pub conductivity_len: u64,
    pub active_cells: *const u8,
    pub active_cells_len: u64,
    pub boundaries: [fullmag_fdm_cpu_charge_boundary_v1; 6],
    pub specified_current_faces: *const fullmag_fdm_cpu_specified_current_face_v1,
    pub specified_current_face_count: u64,
    pub interfaces: *const fullmag_fdm_cpu_transport_interface_v1,
    pub interface_count: u64,
    pub gauge: u32,
    pub reserved0: u32,
    pub relative_tolerance: f64,
    pub absolute_tolerance_a_per_m3: f64,
    pub max_iterations: u64,
    pub api_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub operator_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub solver_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub residual_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub impressed_potential_jump_faces: *const fullmag_fdm_cpu_impressed_potential_jump_face_v1,
    pub impressed_potential_jump_face_count: u64,
}

#[repr(C)]
#[derive(Debug)]
/// Raw caller-allocated result whose accepted snapshot is a unique owner.
///
/// A successful result must not be copied. Pass its address to spin solve only
/// while it remains alive, then call `fullmag_fdm_cpu_charge_result_destroy_v1`
/// exactly as the owner teardown. Destroying an empty/full-size result is safe
/// and repeated destruction is idempotent. Safe Rust intentionally cannot
/// duplicate this record:
///
/// ```compile_fail
/// use fullmag_fdm_sys::fullmag_fdm_cpu_charge_result_v1;
///
/// let result = unsafe { std::mem::zeroed::<fullmag_fdm_cpu_charge_result_v1>() };
/// let copied = result;
/// let _use_after_move = result;
/// let _ = copied;
/// ```
///
/// ```compile_fail
/// use fullmag_fdm_sys::fullmag_fdm_cpu_charge_result_v1;
///
/// let result = unsafe { std::mem::zeroed::<fullmag_fdm_cpu_charge_result_v1>() };
/// let _duplicate_owner = result.clone();
/// ```
pub struct fullmag_fdm_cpu_charge_result_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u64,
    pub status: i32,
    pub reserved0: u32,
    pub potential_v: fullmag_fdm_cpu_f64_buffer_v1,
    pub jc_x_a_per_m2: fullmag_fdm_cpu_f64_buffer_v1,
    pub jc_y_a_per_m2: fullmag_fdm_cpu_f64_buffer_v1,
    pub jc_z_a_per_m2: fullmag_fdm_cpu_f64_buffer_v1,
    pub jc_cell_xyz_a_per_m2: fullmag_fdm_cpu_f64_buffer_v1,
    pub interface_observations: fullmag_fdm_cpu_charge_interface_observation_buffer_v1,
    pub iterations: u64,
    pub algebraic_residual_l2_a_per_m3: f64,
    pub recomputed_algebraic_residual_l2_a_per_m3: f64,
    pub physical_balance_integrated_l2_a: f64,
    pub max_cell_current_imbalance_a: f64,
    pub max_abs_divergence_a_per_m3: f64,
    pub boundary_outward_current_a: [f64; 6],
    pub net_boundary_current_a: f64,
    pub accepted_snapshot_identity: u64,
    pub accepted_snapshot: *mut fullmag_fdm_cpu_charge_snapshot_v1,
    pub api_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub operator_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub interface_operator_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub solver_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub residual_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub runtime_owner: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub error_message: [c_char; FULLMAG_FDM_CPU_TRANSPORT_ERROR_CAPACITY],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_steady_spin_request_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u64,
    pub grid: fullmag_fdm_cpu_transport_grid_v1,
    pub device: u32,
    pub precision: u32,
    pub spin_conductivity_s_per_m: *const f64,
    pub spin_conductivity_len: u64,
    pub polarization: *const f64,
    pub polarization_len: u64,
    pub spin_hall_angle: *const f64,
    pub spin_hall_angle_len: u64,
    pub magnetization_xyz: *const f64,
    pub magnetization_xyz_len: u64,
    pub reactions: *const fullmag_fdm_cpu_spin_reaction_lengths_v1,
    pub reaction_count: u64,
    pub active_cells: *const u8,
    pub active_cells_len: u64,
    pub region_ids: *const u32,
    pub region_id_count: u64,
    pub boundaries: [fullmag_fdm_cpu_spin_boundary_v1; 6],
    pub interfaces: *const fullmag_fdm_cpu_transport_interface_v1,
    pub interface_count: u64,
    pub torque_target_cells: *const u8,
    pub torque_target_cells_len: u64,
    pub saturation_magnetization_a_per_m: *const f64,
    pub saturation_magnetization_len: u64,
    pub gamma_e_rad_per_s_t: f64,
    pub relative_tolerance: f64,
    pub absolute_tolerance_a: f64,
    pub local_relative_tolerance: f64,
    pub local_absolute_tolerance_a_per_m3: f64,
    pub max_iterations: u64,
    pub gmres_restart: u64,
    pub api_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub formula_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub operator_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub electric_reconstruction_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub solver_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub residual_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub local_residual_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub interface_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub torque_operator_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_steady_spin_result_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u64,
    pub status: i32,
    pub reserved0: u32,
    pub spin_potential_xyz_v: fullmag_fdm_cpu_f64_buffer_v1,
    pub q_x_xyz_a_per_m2: fullmag_fdm_cpu_f64_buffer_v1,
    pub q_y_xyz_a_per_m2: fullmag_fdm_cpu_f64_buffer_v1,
    pub q_z_xyz_a_per_m2: fullmag_fdm_cpu_f64_buffer_v1,
    pub q_cell_ia_a_per_m2: fullmag_fdm_cpu_f64_buffer_v1,
    pub reaction_spin_flip_xyz_a_per_m3: fullmag_fdm_cpu_f64_buffer_v1,
    pub reaction_exchange_xyz_a_per_m3: fullmag_fdm_cpu_f64_buffer_v1,
    pub reaction_dephasing_xyz_a_per_m3: fullmag_fdm_cpu_f64_buffer_v1,
    pub reaction_total_xyz_a_per_m3: fullmag_fdm_cpu_f64_buffer_v1,
    pub transport_torque_xyz_per_s: fullmag_fdm_cpu_f64_buffer_v1,
    pub interface_observations: fullmag_fdm_cpu_spin_interface_observation_buffer_v1,
    pub iterations: u64,
    pub gmres_restart: u64,
    pub initial_rhs_integrated_l2_a: f64,
    pub recursive_residual_integrated_l2_a: f64,
    pub recomputed_balance_integrated_l2_a: f64,
    pub balance_tolerance_integrated_l2_a: f64,
    pub boundary_outward_current_a: [f64; 18],
    pub global_balance_closure_a: [f64; 3],
    pub relative_global_balance: f64,
    pub max_abs_residual_a_per_m3: f64,
    pub api_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub formula_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub operator_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub electric_reconstruction_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub solver_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub residual_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub local_residual_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub interface_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub torque_operator_version: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub runtime_owner: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub convergence_reason: [c_char; FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY],
    pub error_message: [c_char; FULLMAG_FDM_CPU_TRANSPORT_ERROR_CAPACITY],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_oersted_const_f64_buffer_v1 {
    pub data: *const f64,
    pub length: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_oersted_const_u64_buffer_v1 {
    pub data: *const u64,
    pub length: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_oersted_const_i8_buffer_v1 {
    pub data: *const i8,
    pub length: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_oersted_source_cut_v1 {
    pub stable_id: *const c_char,
    pub component_label: u64,
    pub ordered_internal_face_ids: fullmag_fdm_cpu_oersted_const_u64_buffer_v1,
    pub ordered_normals: fullmag_fdm_cpu_oersted_const_i8_buffer_v1,
    pub drive_id: *const c_char,
    pub drive_kind: *const c_char,
    pub drive_value: f64,
    pub drive_si_unit: *const c_char,
    pub revision: u64,
    pub digest: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_oersted_certificate_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u64,
    pub closure_kind: u32,
    pub global_continuity_passed: u32,
    pub exterior_flux_passed: u32,
    pub component_flux_passed: u32,
    pub return_path_complete: u32,
    pub reserved0: u32,
    pub revision: u64,
    pub version: *const c_char,
    pub digest: *const c_char,
    pub geometry_digest: *const c_char,
    pub conductor_mask_revision: u64,
    pub conductor_mask_digest: *const c_char,
    pub face_current_revision: u64,
    pub face_current_digest: *const c_char,
    pub component_labels: fullmag_fdm_cpu_oersted_const_u64_buffer_v1,
    pub component_count: u64,
    pub divergence_tolerance_a_per_m3: f64,
    pub exterior_current_tolerance_a: f64,
    pub measured_max_abs_divergence_a_per_m3: f64,
    pub measured_component_exterior_current_a: fullmag_fdm_cpu_oersted_const_f64_buffer_v1,
    pub source_cuts: *const fullmag_fdm_cpu_oersted_source_cut_v1,
    pub source_cut_count: u64,
    pub imported_certification_method: *const c_char,
    pub imported_field_digest: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_oersted_request_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u64,
    pub grid: fullmag_fdm_cpu_transport_grid_v1,
    pub origin_m: [f64; 3],
    pub boundaries: [u32; 3],
    pub reserved0: u32,
    pub conductor_mask: *const u8,
    pub conductor_mask_len: u64,
    pub target_mask: *const u8,
    pub target_mask_len: u64,
    pub jc_x_a_per_m2: fullmag_fdm_cpu_oersted_const_f64_buffer_v1,
    pub jc_y_a_per_m2: fullmag_fdm_cpu_oersted_const_f64_buffer_v1,
    pub jc_z_a_per_m2: fullmag_fdm_cpu_oersted_const_f64_buffer_v1,
    pub geometry_revision: u64,
    pub geometry_digest: *const c_char,
    pub conductor_mask_revision: u64,
    pub conductor_mask_digest: *const c_char,
    pub target_mask_revision: u64,
    pub target_mask_digest: *const c_char,
    pub face_current_revision: u64,
    pub face_current_digest: *const c_char,
    pub source_identity: *const c_char,
    pub envelope_revision: u64,
    pub envelope_digest: *const c_char,
    pub stage_identity: u64,
    pub evaluation_time_s: f64,
    pub evaluated_envelope_multiplier: f64,
    pub trusted_snapshot_revision: u64,
    pub trusted_snapshot_digest: *const c_char,
    pub certificate: *const fullmag_fdm_cpu_oersted_certificate_v1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_oersted_result_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u64,
    pub status: i32,
    pub reserved0: u32,
    pub field_xyz_a_per_m: fullmag_fdm_cpu_f64_buffer_v1,
    pub face_current_revision: u64,
    pub certificate_revision: u64,
    pub trusted_snapshot_revision: u64,
    pub envelope_revision: u64,
    pub stage_identity: u64,
    pub evaluation_time_s: f64,
    pub evaluated_envelope_multiplier: f64,
    pub plan_build_count: u64,
    pub kernel_build_count: u64,
    pub numerical_buffer_allocation_count: u64,
    pub resolved_field_hit_count: u64,
    pub resolved_field_miss_count: u64,
    pub resolved_field_invalidation_count: u64,
    pub trusted_fast_path_hit_count: u64,
    pub resolved_field_reused: u32,
    pub diagnostics_available: u32,
    pub divergence_current_rms_a_per_m3: f64,
    pub divergence_field_rms_a_per_m2: f64,
    pub curl_h_minus_j_rms_a_per_m2: f64,
    pub api_version: [c_char; FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY],
    pub formula_version: [c_char; FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY],
    pub reconstruction_version: [c_char; FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY],
    pub operator_version: [c_char; FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY],
    pub realization_version: [c_char; FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY],
    pub engine_version: [c_char; FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY],
    pub certificate_version: [c_char; FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY],
    pub face_current_digest: [c_char; FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY],
    pub certificate_digest: [c_char; FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY],
    pub trusted_snapshot_digest: [c_char; FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY],
    pub resolved_field_cache_key_digest: [c_char; FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY],
    pub kernel_plan_cache_key_digest: [c_char; FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY],
    pub source_identity: [c_char; FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY],
    pub error_message: [c_char; FULLMAG_FDM_CPU_OERSTED_ERROR_CAPACITY],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_cpu_oersted_abi_layout_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub reserved_flags: u64,
    pub source_cut_size: u64,
    pub source_cut_alignment: u64,
    pub certificate_size: u64,
    pub certificate_alignment: u64,
    pub request_size: u64,
    pub request_alignment: u64,
    pub result_size: u64,
    pub result_alignment: u64,
}

// ── Functions ──

#[cfg_attr(not(feature = "build-native"), allow(dead_code))]
extern "C" {
    pub fn fullmag_fdm_is_available() -> i32;

    pub fn fullmag_fdm_set_thread_cuda_device(ordinal: i32);

    pub fn fullmag_fdm_capability_bits_v1() -> u64;

    pub fn fullmag_fdm_backend_create(
        plan: *const fullmag_fdm_plan_desc,
    ) -> *mut fullmag_fdm_backend;

    pub fn fullmag_fdm_backend_create_time_policy_v2(
        plan: *const fullmag_fdm_plan_desc_v2,
    ) -> *mut fullmag_fdm_backend;

    pub fn fullmag_fdm_plan_ingestion_v2_create_checked(
        plan: *const fullmag_fdm_plan_desc_v2,
        out_ingestion: *mut *mut fullmag_fdm_plan_ingestion_v2,
    ) -> i32;

    pub fn fullmag_fdm_plan_ingestion_v2_receipt(
        ingestion: *const fullmag_fdm_plan_ingestion_v2,
        out_receipt: *mut fullmag_fdm_plan_desc_v2,
    ) -> i32;

    pub fn fullmag_fdm_plan_ingestion_v2_receipt_sized(
        ingestion: *const fullmag_fdm_plan_ingestion_v2,
        out_receipt: *mut fullmag_fdm_plan_desc_v2,
        out_receipt_size: u32,
    ) -> i32;

    pub fn fullmag_fdm_plan_ingestion_v2_destroy(ingestion: *mut fullmag_fdm_plan_ingestion_v2);

    pub fn fullmag_fdm_backend_create_time_policy_v2_checked(
        plan: *const fullmag_fdm_plan_desc_v2,
        out_handle: *mut *mut fullmag_fdm_backend,
    ) -> i32;

    pub fn fullmag_fdm_backend_create_time_policy_v2_without_async_preview_checked(
        plan: *const fullmag_fdm_plan_desc_v2,
        out_handle: *mut *mut fullmag_fdm_backend,
    ) -> i32;

    pub fn fullmag_fdm_backend_create_v3_checked(
        plan: *const fullmag_fdm_plan_desc_v2,
        vdw_ext: *const fullmag_fdm_vdw_thermo_llb_desc_v1,
        out_handle: *mut *mut fullmag_fdm_backend,
    ) -> i32;

    pub fn fullmag_fdm_backend_create_v3_without_async_preview_checked(
        plan: *const fullmag_fdm_plan_desc_v2,
        vdw_ext: *const fullmag_fdm_vdw_thermo_llb_desc_v1,
        out_handle: *mut *mut fullmag_fdm_backend,
    ) -> i32;

    pub fn fullmag_fdm_backend_create_static_probe_v1_checked(
        plan: *const fullmag_fdm_plan_desc_v2,
        out_handle: *mut *mut fullmag_fdm_backend,
    ) -> i32;

    pub fn fullmag_fdm_backend_create_v2(
        plan: *const fullmag_fdm_multilayer_plan_desc_v2,
    ) -> *mut fullmag_fdm_backend;

    pub fn fullmag_fdm_backend_set_multilayer_xy_periodic_v1(
        handle: *mut fullmag_fdm_backend,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_multilayer_layer_volume_transfer_v1(
        handle: *mut fullmag_fdm_backend,
        layer_index: u32,
        push_offsets: *const u64,
        push_indices: *const u64,
        push_weights: *const f64,
        push_cell_count: u64,
        push_entry_count: u64,
        pull_offsets: *const u64,
        pull_indices: *const u64,
        pull_weights: *const f64,
        pull_cell_count: u64,
        pull_entry_count: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_rotated_interfacial_dmi_v1(
        handle: *mut fullmag_fdm_backend,
        descriptor: *const fullmag_fdm_rotated_interfacial_dmi_desc_v1,
    ) -> i32;
    pub fn fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
        handle: *mut fullmag_fdm_backend,
        descriptor: *const fullmag_fdm_rotated_interfacial_dmi_layers_desc_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_spatial_material_fields_v1(
        handle: *mut fullmag_fdm_backend,
        descriptor: *const fullmag_fdm_spatial_material_fields_desc_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(
        handle: *mut fullmag_fdm_backend,
        descriptor: *const fullmag_fdm_multilayer_spatial_material_fields_desc_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_curvilinear_dmi_v1(
        handle: *mut fullmag_fdm_backend,
        descriptor: *const fullmag_fdm_curvilinear_dmi_desc_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_multilayer_curvilinear_dmi_v1(
        handle: *mut fullmag_fdm_backend,
        descriptor: *const fullmag_fdm_multilayer_curvilinear_dmi_desc_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_vdw_thermo_llb_v1(
        handle: *mut fullmag_fdm_backend,
        descriptor: *const fullmag_fdm_vdw_thermo_llb_desc_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_multilayer_thermal_v1(
        handle: *mut fullmag_fdm_backend,
        descriptor: *const fullmag_fdm_multilayer_thermal_desc_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_multilayer_mtj_v1(
        handle: *mut fullmag_fdm_backend,
        iecs: *const fullmag_fdm_mtj_iec_desc_v1,
        iec_count: u32,
        ebs: *const fullmag_fdm_mtj_eb_desc_v1,
        eb_count: u32,
        ipmas: *const fullmag_fdm_mtj_ipma_desc_v1,
        ipma_count: u32,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_multilayer_mtj_v2(
        handle: *mut fullmag_fdm_backend,
        iecs: *const fullmag_fdm_mtj_iec_desc_v1,
        iec_count: u32,
        ebs: *const fullmag_fdm_mtj_eb_desc_v1,
        eb_count: u32,
        ipmas: *const fullmag_fdm_mtj_ipma_desc_v1,
        ipma_count: u32,
        iec_pair_count: u64,
        iec_j1_j_per_m2: *const f64,
        iec_j2_j_per_m2: *const f64,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_multilayer_mtj_transport_v1(
        handle: *mut fullmag_fdm_backend,
        desc: *const fullmag_fdm_mtj_transport_stack_desc_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_multilayer_mtj_circuit_v1(
        handle: *mut fullmag_fdm_backend,
        desc: *const fullmag_fdm_mtj_circuit_attach_desc_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_reconfigure_multilayer_mtj_circuit_v1(
        handle: *mut fullmag_fdm_backend,
        desc: *const fullmag_fdm_mtj_circuit_attach_desc_v1,
        external_field_am_opt: *const f64,
        reset_lockin: i32,
        reset_reactive_state: i32,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_multilayer_mtj_electrical_v1(
        handle: *mut fullmag_fdm_backend,
        out_stage_state: *mut fullmag_mtj_circuit_stage_state_v1,
        out_observables: *mut fullmag_mtj_electrical_observables_v1,
        out_breakdown: *mut fullmag_fdm_mtj_breakdown_info_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_multilayer_mtj_circuit_state_v1(
        handle: *mut fullmag_fdm_backend,
        state: *const fullmag_mtj_circuit_stage_state_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_copy_layer_h_oersted_f64(
        handle: *mut fullmag_fdm_backend,
        layer_index: u32,
        out_xyz: *mut f64,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_configure_mtj_observables_v1(
        handle: *mut fullmag_fdm_backend,
        config: *const fullmag_mtj_vortex_tracker_config_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_snapshot_mtj_observables_v1(
        handle: *mut fullmag_fdm_backend,
        out_electrical: *mut fullmag_mtj_electrical_observables_v1,
        out_vortex: *mut fullmag_vortex_core_state_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_stats_policy_v1(
        handle: *mut fullmag_fdm_backend,
        policy: *const fullmag_fdm_stats_policy_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_static_external_field_f64(
        handle: *mut fullmag_fdm_backend,
        field_xyz: *const f64,
        field_len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_reconfigure_hysteresis_stage_v1(
        handle: *mut fullmag_fdm_backend,
        config: *const fullmag_fdm_hysteresis_stage_config_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_uniform_damping_v1(
        handle: *mut fullmag_fdm_backend,
        alpha: f64,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_multilayer_layer_damping_v1(
        handle: *mut fullmag_fdm_backend,
        alphas: *const f64,
        layer_count: u32,
    ) -> i32;

    pub fn fullmag_fdm_backend_supervisor_alloc_ring_v1(
        handle: *mut fullmag_fdm_backend,
        slot_count: u32,
    ) -> i32;

    pub fn fullmag_fdm_backend_supervisor_save_slot_v1(
        handle: *mut fullmag_fdm_backend,
        slot: u32,
    ) -> i32;

    pub fn fullmag_fdm_backend_supervisor_restore_slot_v1(
        handle: *mut fullmag_fdm_backend,
        slot: u32,
    ) -> i32;

    pub fn fullmag_fdm_backend_supervisor_perturb_v1(
        handle: *mut fullmag_fdm_backend,
        angle_rad: f64,
        mode_flags: u32,
        seed: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_supervisor_prepare_thermal_v1(
        handle: *mut fullmag_fdm_backend,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_thermal_interval_offset_v1(
        handle: *mut fullmag_fdm_backend, interval_offset: u64,
    ) -> i32;
    pub fn fullmag_fdm_backend_set_thermal_v1(
        handle: *mut fullmag_fdm_backend,
        temperature_k: f64,
        thermal_seed: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_integrator_v1(
        handle: *mut fullmag_fdm_backend,
        integrator: fullmag_fdm_integrator,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_regional_field_drives_v1(
        handle: *mut fullmag_fdm_backend,
        drives: *const fullmag_fdm_regional_field_drive_desc_v1,
        drive_count: u32,
    ) -> i32;
    pub fn fullmag_fdm_backend_set_regional_field_drives_v2(
        handle: *mut fullmag_fdm_backend,
        drives: *const fullmag_fdm_regional_field_drive_desc_v2,
        drive_count: u32,
    ) -> i32;
    pub fn fullmag_fdm_backend_set_regional_field_drives_v3(
        handle: *mut fullmag_fdm_backend,
        drives: *const fullmag_fdm_regional_field_drive_desc_v3,
        drive_count: u32,
    ) -> i32;
    pub fn fullmag_fdm_time_expression_eval_v1(code: *const f64, len: u64, t_s: f64) -> f64;

    pub fn fullmag_fdm_backend_step(
        handle: *mut fullmag_fdm_backend,
        dt_seconds: f64,
        out_stats: *mut fullmag_fdm_step_stats,
    ) -> i32;

    pub fn fullmag_fdm_backend_step_rk45_single_stage_end_v1(
        handle: *mut fullmag_fdm_backend,
        proposed_dt_seconds: f64,
        stage_end_time_seconds: f64,
        out_stats: *mut fullmag_fdm_step_stats,
    ) -> i32;

    pub fn fullmag_fdm_backend_step_adaptive_batch_v1(
        handle: *mut fullmag_fdm_backend,
        initial_dt_seconds: f64,
        target_time_seconds: f64,
        max_steps: u32,
        out_steps: *mut fullmag_fdm_adaptive_batch_step_v1,
        capacity: u32,
        out_count: *mut u32,
    ) -> i32;

    pub fn fullmag_fdm_backend_step_rk45_stage_end_v1(
        handle: *mut fullmag_fdm_backend,
        proposed_dt_seconds: f64,
        stage_end_time_seconds: f64,
        out_step: *mut fullmag_fdm_adaptive_batch_step_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_copy_adaptive_attempts_v1(
        handle: *mut fullmag_fdm_backend,
        out_attempts: *mut fullmag_fdm_adaptive_attempt_v1,
        capacity: u32,
        out_count: *mut u32,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_fsal_telemetry_v1(
        handle: *mut fullmag_fdm_backend,
        out_telemetry: *mut fullmag_fdm_fsal_telemetry_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_fsal_telemetry_v2(
        handle: *mut fullmag_fdm_backend,
        out_telemetry: *mut fullmag_fdm_fsal_telemetry_v2,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_step_transaction_telemetry_v1(
        handle: *mut fullmag_fdm_backend,
        out_telemetry: *mut fullmag_fdm_step_transaction_telemetry_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_endpoint_cache_telemetry_v1(
        handle: *mut fullmag_fdm_backend,
        out_telemetry: *mut fullmag_fdm_endpoint_cache_telemetry_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_interrupt_poll(
        handle: *mut fullmag_fdm_backend,
        poll_fn: fullmag_fdm_interrupt_poll_fn,
        user_data: *mut c_void,
    ) -> i32;

    pub fn fullmag_fdm_backend_copy_field_f64(
        handle: *mut fullmag_fdm_backend,
        observable: fullmag_fdm_observable,
        out_xyz: *mut f64,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_copy_field_f32(
        handle: *mut fullmag_fdm_backend,
        observable: fullmag_fdm_observable,
        out_xyz: *mut f32,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_copy_scalar_field_f64(
        handle: *mut fullmag_fdm_backend,
        observable: fullmag_fdm_observable,
        out_values: *mut f64,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_copy_scalar_field_f32(
        handle: *mut fullmag_fdm_backend,
        observable: fullmag_fdm_observable,
        out_values: *mut f32,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_copy_layer_field_f64(
        handle: *mut fullmag_fdm_backend,
        layer_index: u32,
        observable: fullmag_fdm_observable,
        out_xyz: *mut f64,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_copy_layer_field_f32(
        handle: *mut fullmag_fdm_backend,
        layer_index: u32,
        observable: fullmag_fdm_observable,
        out_xyz: *mut f32,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_copy_field_preview_f64(
        handle: *mut fullmag_fdm_backend,
        observable: fullmag_fdm_observable,
        preview_nx: u32,
        preview_ny: u32,
        preview_nz: u32,
        z_origin: u32,
        z_stride: u32,
        out_xyz: *mut f64,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_copy_field_preview_f32(
        handle: *mut fullmag_fdm_backend,
        observable: fullmag_fdm_observable,
        preview_nx: u32,
        preview_ny: u32,
        preview_nz: u32,
        z_origin: u32,
        z_stride: u32,
        out_xyz: *mut f32,
        out_len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_begin_field_snapshot(
        handle: *mut fullmag_fdm_backend,
        observable: fullmag_fdm_observable,
    ) -> *mut fullmag_fdm_field_snapshot;

    pub fn fullmag_fdm_backend_begin_preview_snapshot(
        handle: *mut fullmag_fdm_backend,
        observable: fullmag_fdm_observable,
        preview_nx: u32,
        preview_ny: u32,
        preview_nz: u32,
        z_origin: u32,
        z_stride: u32,
    ) -> *mut fullmag_fdm_preview_snapshot;

    pub fn fullmag_fdm_field_snapshot_wait(
        snapshot: *mut fullmag_fdm_field_snapshot,
        out_data: *mut *const std::ffi::c_void,
        out_len_bytes: *mut u64,
        out_desc: *mut fullmag_fdm_snapshot_desc,
    ) -> i32;

    pub fn fullmag_fdm_preview_snapshot_wait(
        snapshot: *mut fullmag_fdm_preview_snapshot,
        out_data: *mut *const std::ffi::c_void,
        out_len_bytes: *mut u64,
        out_desc: *mut fullmag_fdm_snapshot_desc,
    ) -> i32;

    pub fn fullmag_fdm_field_snapshot_destroy(snapshot: *mut fullmag_fdm_field_snapshot);

    pub fn fullmag_fdm_preview_snapshot_destroy(snapshot: *mut fullmag_fdm_preview_snapshot);

    pub fn fullmag_fdm_backend_upload_magnetization_f64(
        handle: *mut fullmag_fdm_backend,
        m_xyz: *const f64,
        len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_upload_magnetization_f32(
        handle: *mut fullmag_fdm_backend,
        m_xyz: *const f32,
        len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_query_size_v1(
        handle: *mut fullmag_fdm_backend,
        out_required_bytes: *mut u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_export_v1(
        handle: *mut fullmag_fdm_backend,
        destination: *mut c_void,
        exact_capacity: u64,
        out_info: *mut fullmag_fdm_llg_checkpoint_info_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_import_v1(
        handle: *mut fullmag_fdm_backend,
        source: *const c_void,
        exact_bytes: u64,
        expected_info: *const fullmag_fdm_llg_checkpoint_info_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_upload_layer_magnetization_f64(
        handle: *mut fullmag_fdm_backend,
        layer_index: u32,
        m_xyz: *const f64,
        len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_upload_layer_magnetization_f32(
        handle: *mut fullmag_fdm_backend,
        layer_index: u32,
        m_xyz: *const f32,
        len: u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_multilayer_bb(
        handle: *mut fullmag_fdm_backend, op: u32, lambda: f64,
        layer_scalars: *mut f64, scalar_count: u64,
    ) -> ::std::os::raw::c_int;

    pub fn fullmag_fdm_multilayer_snapshot_scalars_v1(
        handle: *mut fullmag_fdm_backend,
        out_layers: *mut fullmag_fdm_multilayer_layer_scalars_v1,
        layer_count: u32,
    ) -> i32;

    pub fn fullmag_fdm_multilayer_snapshot_scalars_v2(
        handle: *mut fullmag_fdm_backend,
        out_layers: *mut fullmag_fdm_multilayer_layer_scalars_v1,
        layer_count: u32,
        out_e_mel: *mut f64,
    ) -> i32;

    pub fn fullmag_fdm_backend_single_layer_bb_v1(
        handle: *mut fullmag_fdm_backend, op: u32, lambda: f64,
        out_scalars: *mut f64, scalar_count: u64,
    ) -> ::std::os::raw::c_int;

    pub fn fullmag_fdm_backend_refresh_multilayer_demag(handle: *mut fullmag_fdm_backend) -> i32;

    pub fn fullmag_fdm_backend_refresh_observables(handle: *mut fullmag_fdm_backend) -> i32;

    pub fn fullmag_fdm_backend_refresh_demag_observable(handle: *mut fullmag_fdm_backend) -> i32;

    pub fn fullmag_fdm_backend_snapshot_stats(
        handle: *mut fullmag_fdm_backend,
        out_stats: *mut fullmag_fdm_step_stats,
    ) -> i32;

    pub fn fullmag_fdm_backend_average_magnetization_f64(
        handle: *mut fullmag_fdm_backend,
        out_avg_m: *mut f64,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_device_info(
        handle: *mut fullmag_fdm_backend,
        out_info: *mut fullmag_fdm_device_info,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_query_size_v2(
        handle: *mut fullmag_fdm_backend,
        out_required_bytes: *mut u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_export_v2(
        handle: *mut fullmag_fdm_backend,
        destination: *mut c_void,
        exact_capacity: u64,
        out_info: *mut fullmag_fdm_llg_checkpoint_info_v2,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_import_v2(
        handle: *mut fullmag_fdm_backend,
        source: *const c_void,
        exact_bytes: u64,
        expected_info: *const fullmag_fdm_llg_checkpoint_info_v2,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_checkpoint_execution_identity_v3(
        handle: *mut fullmag_fdm_backend,
        identity: *const fullmag_fdm_checkpoint_execution_identity_v3,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_workspace_dependency_identity_v1(
        handle: *mut fullmag_fdm_backend,
        out_identity: *mut fullmag_fdm_workspace_dependency_identity_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_query_size_v3(
        handle: *mut fullmag_fdm_backend,
        out_required_bytes: *mut u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_export_v3(
        handle: *mut fullmag_fdm_backend,
        destination: *mut c_void,
        exact_capacity: u64,
        out_info: *mut fullmag_fdm_llg_checkpoint_info_v3,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_import_v3(
        handle: *mut fullmag_fdm_backend,
        source: *const c_void,
        exact_bytes: u64,
        expected_info: *const fullmag_fdm_llg_checkpoint_info_v3,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_query_size_v4(
        handle: *mut fullmag_fdm_backend,
        out_required_bytes: *mut u64,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_export_v4(
        handle: *mut fullmag_fdm_backend,
        destination: *mut c_void,
        exact_capacity: u64,
        out_info: *mut fullmag_fdm_llg_checkpoint_info_v4,
    ) -> i32;

    pub fn fullmag_fdm_backend_llg_checkpoint_import_v4(
        handle: *mut fullmag_fdm_backend,
        source: *const c_void,
        exact_bytes: u64,
        expected_info: *const fullmag_fdm_llg_checkpoint_info_v4,
    ) -> i32;

    pub fn fullmag_fdm_backend_execution_receipt_v1(
        handle: *mut fullmag_fdm_backend,
        out_receipt: *mut fullmag_fdm_execution_receipt_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_execution_receipt_v2(
        handle: *mut fullmag_fdm_backend,
        out_receipt: *mut fullmag_fdm_execution_receipt_v2,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_cuda_wait_mode_provenance_v1(
        handle: *mut fullmag_fdm_backend,
        out_provenance: *mut fullmag_cuda_wait_mode_provenance_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_adaptive_execution_telemetry_v1(
        handle: *mut fullmag_fdm_backend,
        out_telemetry: *mut fullmag_fdm_adaptive_execution_telemetry_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_precision_policy_telemetry_v1(
        handle: *mut fullmag_fdm_backend,
        out_telemetry: *mut fullmag_fdm_precision_policy_telemetry_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_local_pipeline_telemetry_v1(
        handle: *mut fullmag_fdm_backend,
        out_telemetry: *mut fullmag_fdm_local_pipeline_telemetry_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(
        handle: *mut fullmag_fdm_backend,
        out_telemetry: *mut fullmag_fdm_gpu_workspace_telemetry_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_adaptive_numerics_telemetry_v1(
        handle: *mut fullmag_fdm_backend,
        out_telemetry: *mut fullmag_fdm_adaptive_numerics_telemetry_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_set_slonczewski_time_expression_v1(
        handle: *mut fullmag_fdm_backend,
        program: *const f64,
        program_words: u64,
        stage_origin_s: f64,
        events_s: *const f64,
        event_count: u64,
    ) -> i32;
    pub fn fullmag_fdm_backend_last_error(handle: *mut fullmag_fdm_backend) -> *const c_char;

    pub fn fullmag_fdm_backend_destroy(handle: *mut fullmag_fdm_backend);

    pub fn fullmag_fdm_cpu_transport_is_available_v1() -> i32;
    pub fn fullmag_fdm_cpu_transport_abi_layout_manifest_get_v1(
    ) -> *const fullmag_fdm_cpu_transport_abi_layout_manifest_v1;
    pub fn fullmag_fdm_cpu_charge_solve_v1(
        request: *const fullmag_fdm_cpu_charge_request_v1,
        result: *mut fullmag_fdm_cpu_charge_result_v1,
    ) -> i32;
    pub fn fullmag_fdm_cpu_steady_spin_solve_v1(
        request: *const fullmag_fdm_cpu_steady_spin_request_v1,
        charge: *const fullmag_fdm_cpu_charge_result_v1,
        result: *mut fullmag_fdm_cpu_steady_spin_result_v1,
    ) -> i32;
    pub fn fullmag_fdm_cpu_charge_result_destroy_v1(result: *mut fullmag_fdm_cpu_charge_result_v1);
    pub fn fullmag_fdm_cpu_oersted_abi_layout_get_v1(
    ) -> *const fullmag_fdm_cpu_oersted_abi_layout_v1;
    pub fn fullmag_fdm_cpu_oersted_abi_layout_manifest_get_v1(
    ) -> *const fullmag_fdm_cpu_transport_abi_layout_manifest_v1;
    pub fn fullmag_fdm_cpu_oersted_solve_v1(
        request: *const fullmag_fdm_cpu_oersted_request_v1,
        result: *mut fullmag_fdm_cpu_oersted_result_v1,
    ) -> i32;
}

// ── Append-only FDM Elastodynamics, Floquet 1D & CPU HPC ABI v1 ──

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_mech_mode {
    FULLMAG_FDM_MECH_MODE_DISABLED = 0,
    FULLMAG_FDM_MECH_MODE_PRESCRIBED = 1,
    FULLMAG_FDM_MECH_MODE_QUASISTATIC = 2,
    FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC = 3,
    FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI = 4,
    FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT = 5,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_mech_layout {
    FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS = 1,
    FULLMAG_FDM_MECH_LAYOUT_LEBEDEV_4GRID = 2,
    FULLMAG_FDM_MECH_LAYOUT_PLANE_STRESS_2D = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_mech_linear_solver {
    FULLMAG_FDM_LINEAR_SOLVER_AUTO = 0,
    FULLMAG_FDM_LINEAR_SOLVER_DIRECT_CUDSS_MKL = 1,
    FULLMAG_FDM_LINEAR_SOLVER_SPECTRAL_Z_PCG = 2,
    FULLMAG_FDM_LINEAR_SOLVER_GEOMETRIC_MG = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_elastic_material_v1 {
    pub density_kg_m3: f64,
    pub c_voigt_upper_pa: [f64; 21],
    pub eta_voigt_upper_pas: [f64; 21],
    pub rayleigh_gamma_inv_s: f64,
    pub b_mel_sym_pa: [f64; 6],
    pub crystal_rot_row_major: [f64; 9],
    pub symmetry_class: u32,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum fullmag_fdm_mech_bc_kind {
    FULLMAG_FDM_MECH_BC_TRACTION_FREE = 0,
    FULLMAG_FDM_MECH_BC_CLAMPED = 1,
    FULLMAG_FDM_MECH_BC_ROLLER_SYM = 2,
    FULLMAG_FDM_MECH_BC_PERIODIC = 3,
    FULLMAG_FDM_MECH_BC_TRACTION_DRIVE = 4,
    FULLMAG_FDM_MECH_BC_SPONGE_ABL = 5,
    FULLMAG_FDM_MECH_BC_ADE_CFS_PML = 6,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mech_bc_desc_v1 {
    pub face_id: u32,
    pub kind: fullmag_fdm_mech_bc_kind,
    pub absorber_cells: u32,
    pub drive_expr_id: u32,
    pub target_reflection: f64,
    pub cfs_f0_hz: f64,
    pub prescribed_value: [f64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_acoustic_drive_desc_v1 {
    pub drive_kind: u32,
    pub face_id: u32,
    pub geometry_params: [f64; 8],
    pub waveform_params: [f64; 8],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_mech_checkpoint_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub pitched_element_count: u64,
    pub u_xyz_host: *mut c_void,
    pub v_xyz_host: *mut c_void,
    pub pml_psi_host: *mut c_void,
    pub pml_psi_bytes: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_elastodynamics_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mode: fullmag_fdm_mech_mode,
    pub layout: fullmag_fdm_mech_layout,
    pub linear_solver: fullmag_fdm_mech_linear_solver,
    pub mech_grid: fullmag_fdm_grid_desc,
    pub mag_subgrid_offset: [u32; 3],
    pub include_rotational_mel: u32,
    pub hht_alpha: f64,
    pub cfl_safety: f64,
    pub linear_tol: f64,
    pub adaptive_u_atol_m: f64,
    pub adaptive_u_rtol: f64,
    pub thermal_temperature_k: f64,
    pub thermal_rng_seed: u64,
    pub linear_max_iter: u32,
    pub material_count: u32,
    pub materials: *const fullmag_fdm_elastic_material_v1,
    pub domain_mask: *const u8,
    pub material_id: *const u8,
    pub cell_count: u64,
    pub boundary_conditions: *const fullmag_fdm_mech_bc_desc_v1,
    pub boundary_condition_count: u32,
    pub acoustic_drive_count: u32,
    pub acoustic_drives: *const fullmag_fdm_acoustic_drive_desc_v1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_floquet_1d_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub elastodynamics: *const fullmag_fdm_elastodynamics_desc_v1,
    pub m0_layers_xyz: *const f64,
    pub u0_layers_xyz: *const f64,
    pub k_xy_rad_per_m: *const f64,
    pub gyromagnetic_ratio: f64,
    pub gilbert_alpha: f64,
    pub external_field_a_per_m: [f64; 3],
    pub nz_mag: u32,
    pub nz_mech: u32,
    pub k_point_count: u32,
    pub requested_mode_count: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_floquet_1d_result_v1 {
    pub out_omega_re_rad_s: *mut f64,
    pub out_omega_im_rad_s: *mut f64,
    pub out_hybridization_chi_ph: *mut f64,
    pub out_eigenvectors_re_im: *mut f64,
}

#[repr(C)]
pub struct fullmag_fdm_cpu_hpc_backend {
    _private: [u8; 0],
}

include!(concat!(
    env!("OUT_DIR"),
    "/elastodynamics_abi_v1_layout_assertions.rs"
));

extern "C" {
    pub fn fullmag_fdm_context_bind_elastodynamics_v1(
        handle: *mut fullmag_fdm_backend,
        desc: *const fullmag_fdm_elastodynamics_desc_v1,
    ) -> i32;
    pub fn fullmag_fdm_get_mech_checkpoint_v1(
        handle: *const fullmag_fdm_backend,
        out_ckpt: *mut fullmag_fdm_mech_checkpoint_v1,
    ) -> i32;
    pub fn fullmag_fdm_set_mech_checkpoint_v1(
        handle: *mut fullmag_fdm_backend,
        ckpt: *const fullmag_fdm_mech_checkpoint_v1,
    ) -> i32;
    pub fn fullmag_fdm_solve_floquet_1d_v1(
        desc: *const fullmag_fdm_floquet_1d_desc_v1,
        out: *mut fullmag_fdm_floquet_1d_result_v1,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_backend_create_v1(
        desc: *const fullmag_fdm_elastodynamics_desc_v1,
        out_handle: *mut *mut fullmag_fdm_cpu_hpc_backend,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_solve_quasistatic_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        m_soa: *const f64,
        out_u_soa: *mut f64,
        out_rel_residual: *mut f64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_step_elastodynamics_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        m_start_soa: *const f64,
        dm_dt_soa: *const f64,
        t0_s: f64,
        dt_stage_s: f64,
        out_h_mel_soa: *mut f64,
        out_eta_u: *mut f64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_backend_destroy_v1(handle: *mut fullmag_fdm_cpu_hpc_backend);
}

pub const FULLMAG_FDM_MECH_FIELD_U: u32 = 0;
pub const FULLMAG_FDM_MECH_FIELD_U_DOT: u32 = 1;
pub const FULLMAG_FDM_MECH_FIELD_EPS: u32 = 2;
pub const FULLMAG_FDM_MECH_FIELD_SIGMA: u32 = 3;
pub const FULLMAG_FDM_MECH_FIELD_EDEN_EL: u32 = 4;
pub const FULLMAG_FDM_MECH_FIELD_EDEN_MEL: u32 = 5;
pub const FULLMAG_FDM_MECH_FIELD_EDEN_KIN_EL: u32 = 6;
pub const FULLMAG_FDM_MECH_FIELD_OMEGA_ROT: u32 = 7;
pub const FULLMAG_FDM_MECH_FIELD_SIGMA_ROT: u32 = 8;
pub const FULLMAG_FDM_MECH_FIELD_H_MEL: u32 = 9;
pub const FULLMAG_FDM_MECH_FIELD_EDEN_MEL_SAMPLE: u32 = 10;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_drive_face_entry_v1 {
    pub axis: u8,
    pub pad0: u8,
    pub pad1: u16,
    pub drive_idx: u32,
    pub face_idx: u32,
    pub pad2: u32,
    pub re_force_n: f64,
    pub im_force_n: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_drive_ghost_entry_v1 {
    pub drive_idx: u32,
    pub ghost_idx: u32,
    pub re_tp: f64,
    pub im_tp: f64,
    pub re_tq: f64,
    pub im_tq: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_drive_cell_entry_v1 {
    pub drive_idx: u32,
    pub cell_idx: u32,
    pub peak_iso_stress_pa: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_drive_meta_v1 {
    pub kind: u32,
    pub env_kind: u32,
    pub interp_mode: u32,
    pub extrap_mode: u32,
    pub frequency_hz: f64,
    pub phase_rad: f64,
    pub t0_s: f64,
    pub tau_rise_s: f64,
    pub tau_cool_s: f64,
    pub env_p0: f64,
    pub env_p1: f64,
    pub env_p2: f64,
    pub env_p3: f64,
    pub table_offset: u32,
    pub table_count: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_elastodynamics_ext_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mech_origin_m: [f64; 3],
    pub mag_subgrid_offset: [u32; 3],
    pub solver_override: u32,
    pub dt_mech_s: f64,
    pub periodic_override: [u8; 3],
    pub has_periodic_override: u8,
    pub plane_stress_2d: u8,
    pub include_rotation: u8,
    pub thermal_bath: u8,
    pub pad0: u8,
    pub temperature_k: f64,
    pub thermal_seed: u64,
    pub material_id_u16: *const u16,
    pub theta_cell_override: *const f64,
    pub mat_ms: *const f64,
    pub mat_beta_k: *const f64,
    pub mat_alpha_z: *const f64,
    pub mat_alpha_kv_z: *const f64,
    pub mat_delta_kc1_ms: *const f64,
    pub mat_theta_c: *const f64,
    pub mat_crystal_rot: *const f64,
    pub mat_mel_law_kind: *const u8,
    pub mat_b3: *const f64,
    pub mat_b4: *const f64,
    pub mat_iso_b: *const f64,
    pub mat_include_rotation: *const u8,
    pub mat_is_ferromagnet: *const u8,
    pub mat_aniso_ref_stress_free: *const u8,
    pub mat_thermal_bath: *const u8,
    pub mat_ku1: *const f64,
    pub mat_ku2: *const f64,
    pub mat_u_axis: *const f64,
    pub mat_kc1: *const f64,
    pub mat_kc2: *const f64,
    pub mat_kc3: *const f64,
    pub mat_c1: *const f64,
    pub mat_c2: *const f64,
    pub mat_c3: *const f64,
    pub mat_has_uniaxial: *const u8,
    pub mat_has_cubic: *const u8,
    pub bc_kind_override: *const u32,
    pub bc_pml_width_m: *const f64,
    pub bc_vec_values: *const f64,
    pub bc_impedance_vals: *const f64,
    pub bc_faces_mask: *const u8,
    pub bc_owner_material_id: *const u32,
    pub abl_face_x: *const f64,
    pub abl_face_y: *const f64,
    pub abl_face_z: *const f64,
    pub static_cell_stress_voigt: *const f64,
    pub static_face_force_x: *const f64,
    pub static_face_force_y: *const f64,
    pub static_face_force_z: *const f64,
    pub push_entry_count: u32,
    pub pull_layer_count: u32,
    pub push_offsets: *const u32,
    pub push_layer_idx: *const u32,
    pub push_mag_cell: *const u32,
    pub push_weights: *const f64,
    pub pull_offsets: *const *const u32,
    pub pull_mech_cell: *const *const u32,
    pub pull_weights: *const *const f64,
    pub pull_layer_cell_counts: *const u64,
    pub drive_meta_count: u32,
    pub drive_table_count: u32,
    pub drive_face_count: u32,
    pub drive_ghost_count: u32,
    pub drive_cell_count: u32,
    pub pad1: u32,
    pub drive_meta: *const fullmag_fdm_drive_meta_v1,
    pub drive_table_t: *const f64,
    pub drive_table_v: *const f64,
    pub drive_face_entries: *const fullmag_fdm_drive_face_entry_v1,
    pub drive_ghost_entries: *const fullmag_fdm_drive_ghost_entry_v1,
    pub drive_cell_entries: *const fullmag_fdm_drive_cell_entry_v1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_magnetic_sample_v1 {
    pub cell_weight: f64,
    pub ms: f64,
    pub ku1: f64,
    pub u_axis: [f64; 3],
    pub kc1: f64,
    pub c1: [f64; 3],
    pub c2: [f64; 3],
    pub c3: [f64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_elastodynamics_magnetic_ext_v2 {
    pub base: fullmag_fdm_elastodynamics_ext_desc_v1,
    pub sample_count: u64,
    pub cell_offsets: *const u32,
    pub samples: *const fullmag_fdm_magnetic_sample_v1,
}


extern "C" {
    pub fn fullmag_fdm_context_set_prescribed_mel_v2(
        handle: *mut fullmag_fdm_backend, layer: u32, coefficients: *const f64, count: u64,
    ) -> i32;
    pub fn fullmag_fdm_context_bind_elastodynamics_ext_v1(
        handle: *mut fullmag_fdm_backend,
        desc: *const fullmag_fdm_elastodynamics_desc_v1,
        ext: *const fullmag_fdm_elastodynamics_ext_desc_v1,
    ) -> i32;
    pub fn fullmag_fdm_backend_last_quasistatic_load_potential_v1(
        handle: *const fullmag_fdm_backend,
        out_load_potential_j: *mut f64,
    ) -> i32;
    pub fn fullmag_fdm_backend_get_mech_scalars_v1(
        handle: *const fullmag_fdm_backend,
        out_e_el: *mut f64,
        out_e_kin_el: *mut f64,
        out_e_mel: *mut f64,
        out_residual_norm: *mut f64,
        out_max_disp_m: *mut f64,
        out_max_strain: *mut f64,
    ) -> i32;
    pub fn fullmag_fdm_backend_copy_mech_field_f64_v1(
        handle: *const fullmag_fdm_backend,
        field_id: u32,
        out_host: *mut f64,
        out_len: u64,
    ) -> i32;
    pub fn fullmag_fdm_backend_solve_mech_quasistatic_v1(
        handle: *mut fullmag_fdm_backend,
        time_s: f64,
    ) -> i32;
    pub fn fullmag_fdm_context_create_elastic_only_v1(
        precision: u32,
        out_handle: *mut *mut fullmag_fdm_backend,
    ) -> i32;
    pub fn fullmag_fdm_backend_step_mech_only_v1(
        handle: *mut fullmag_fdm_backend,
        start_time_s: f64,
        dt_s: f64,
    ) -> i32;
    pub fn fullmag_fdm_gpu_mechanics_probe_v1(
        case_name: *const c_char,
        out_json: *mut c_char,
        out_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_backend_create_ext_v1(
        desc: *const fullmag_fdm_elastodynamics_desc_v1,
        ext: *const fullmag_fdm_elastodynamics_ext_desc_v1,
        out_handle: *mut *mut fullmag_fdm_cpu_hpc_backend,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_solve_quasistatic_at_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        m_mech_aos: *const f64,
        time_s: f64,
        out_rel_residual: *mut f64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_quasistatic_load_potential_j_v1(
        handle: *const fullmag_fdm_cpu_hpc_backend,
        out_load_potential_j: *mut f64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_solve_quasistatic_at_v2(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        m_mech_aos: *const f64,
        time_s: f64,
        out_rel_residual: *mut f64,
        out_error: *mut *const c_char,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_advance_stage_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        t_start_s: f64,
        dt_stage_s: f64,
        m_start_aos: *const f64,
        m_end_aos: *const f64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_advance_hermite_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        t_start_s: f64,
        h_step_s: f64,
        m0_aos: *const f64,
        h_dm0_aos: *const f64,
        m1_aos: *const f64,
        h_dm1_aos: *const f64,
        atol_u: f64,
        rtol_u: f64,
        out_eta_u: *mut f64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_eval_h_mel_and_energies_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        m_mech_aos: *const f64,
        time_s: f64,
        out_h_mel_aos: *mut f64,
        out_e_el: *mut f64,
        out_e_kin_el: *mut f64,
        out_e_mel: *mut f64,
        out_residual_norm: *mut f64,
        out_max_disp_m: *mut f64,
        out_max_strain: *mut f64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_snapshot_save_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_snapshot_restore_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_copy_mech_field_f64_v1(
        handle: *const fullmag_fdm_cpu_hpc_backend,
        field_id: u32,
        out_host: *mut f64,
        out_len: u64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_get_runtime_info_v1(
        handle: *const fullmag_fdm_cpu_hpc_backend,
        out_json: *mut c_char,
        out_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_run_mpi_parity_check_v1(
        handle: *const fullmag_fdm_cpu_hpc_backend,
        m_mech_aos: *const f64,
        n_steps: u32,
        dt_sub_s: f64,
        out_json: *mut c_char,
        out_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_probe_v1(
        case_name: *const c_char,
        out_json: *mut c_char,
        out_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_advance_hermite_stages_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        t_start_s: f64,
        h_step_s: f64,
        stage_nodes: *const f64,
        stage_node_count: u32,
        m0_aos: *const f64,
        h_dm0_aos: *const f64,
        m1_aos: *const f64,
        h_dm1_aos: *const f64,
        atol_u: f64,
        rtol_u: f64,
        out_eta_u: *mut f64,
    ) -> i32;
    pub fn fullmag_fdm_solve_floquet_1d_ext_v1(
        desc: *const fullmag_fdm_floquet_1d_ext_desc_v1,
        out: *mut fullmag_fdm_floquet_1d_ext_result_v1,
        err_buf: *mut c_char,
        err_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_solve_harmonic_balance_3d_v1(
        desc: *const fullmag_fdm_harmonic_balance_3d_desc_v1,
        out: *mut fullmag_fdm_harmonic_balance_3d_result_v1,
        err_buf: *mut c_char,
        err_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_solve_harmonic_balance_3d_fields_v1(
        desc: *const fullmag_fdm_harmonic_balance_3d_desc_v1,
        out: *mut fullmag_fdm_harmonic_balance_3d_result_v1,
        out_u_cell_re_im: *mut f64,
        u_double_count: u64,
        err_buf: *mut c_char,
        err_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_solve_harmonic_balance_3d_tensors_v1(
        desc: *const fullmag_fdm_harmonic_balance_3d_desc_v1,
        out: *mut fullmag_fdm_harmonic_balance_3d_result_v1,
        out_u_cell_re_im: *mut f64,
        u_double_count: u64,
        out_strain: *mut f64,
        out_stress: *mut f64,
        tensor_double_count: u64,
        err_buf: *mut c_char,
        err_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_spectral_probe_v1(
        case_name: *const c_char,
        out_json: *mut c_char,
        out_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_context_set_elastodynamics_v21_physics_v1(
        handle: *mut fullmag_fdm_backend,
        desc: *const fullmag_fdm_elastodynamics_v21_physics_desc_v1,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_set_v21_physics_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        desc: *const fullmag_fdm_elastodynamics_v21_physics_desc_v1,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_set_dm_dt_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        dm_dt_mech_aos: *const f64,
        len: u64,
    ) -> i32;
    pub fn fullmag_fdm_solve_floquet_1d_v21_v1(
        desc: *const fullmag_fdm_floquet_1d_ext_desc_v1,
        v21: *const fullmag_fdm_spectral_v21_physics_desc_v1,
        out: *mut fullmag_fdm_floquet_1d_ext_result_v1,
        err_buf: *mut c_char,
        err_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_solve_harmonic_balance_3d_v21_v1(
        desc: *const fullmag_fdm_harmonic_balance_3d_desc_v1,
        v21: *const fullmag_fdm_spectral_v21_physics_desc_v1,
        out: *mut fullmag_fdm_harmonic_balance_3d_result_v1,
        out_u_cell_re_im: *mut f64,
        u_double_count: u64,
        out_strain: *mut f64,
        out_stress: *mut f64,
        tensor_double_count: u64,
        err_buf: *mut c_char,
        err_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_context_set_elastodynamics_v22_v1(
        handle: *mut fullmag_fdm_backend,
        desc: *const fullmag_fdm_elastodynamics_v22_desc_v1,
    ) -> i32;
    pub fn fullmag_fdm_context_get_elastodynamics_v22_telemetry_v1(
        handle: *const fullmag_fdm_backend,
        out_telemetry: *mut fullmag_fdm_elastodynamics_v22_telemetry_v1,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_set_v22_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        desc: *const fullmag_fdm_elastodynamics_v22_desc_v1,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_get_v22_telemetry_v1(
        handle: *const fullmag_fdm_cpu_hpc_backend,
        out_telemetry: *mut fullmag_fdm_elastodynamics_v22_telemetry_v1,
    ) -> i32;
    pub fn fullmag_fdm_solve_floquet_1d_v22_v1(
        desc: *const fullmag_fdm_floquet_1d_ext_desc_v1,
        v21: *const fullmag_fdm_spectral_v21_physics_desc_v1,
        v22: *const fullmag_fdm_spectral_v22_interfaces_desc_v1,
        out: *mut fullmag_fdm_floquet_1d_ext_result_v1,
        err_buf: *mut c_char,
        err_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_solve_harmonic_balance_3d_v22_v1(
        desc: *const fullmag_fdm_harmonic_balance_3d_desc_v1,
        v21: *const fullmag_fdm_spectral_v21_physics_desc_v1,
        v22: *const fullmag_fdm_spectral_v22_interfaces_desc_v1,
        out: *mut fullmag_fdm_harmonic_balance_3d_result_v1,
        out_u_cell_re_im: *mut f64,
        u_double_count: u64,
        out_strain: *mut f64,
        out_stress: *mut f64,
        tensor_double_count: u64,
        err_buf: *mut c_char,
        err_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_context_set_piezo_v1(
        handle: *mut fullmag_fdm_backend,
        desc: *const fullmag_fdm_piezo_desc_v1,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_set_piezo_v1(
        handle: *mut fullmag_fdm_cpu_hpc_backend,
        desc: *const fullmag_fdm_piezo_desc_v1,
    ) -> i32;
    pub fn fullmag_fdm_backend_get_piezo_scalars_v1(
        handle: *const fullmag_fdm_backend,
        out_scalars: *mut fullmag_fdm_piezo_scalars_v1,
    ) -> i32;
    pub fn fullmag_fdm_cpu_hpc_get_piezo_scalars_v1(
        handle: *const fullmag_fdm_cpu_hpc_backend,
        out_scalars: *mut fullmag_fdm_piezo_scalars_v1,
    ) -> i32;
    pub fn fullmag_fdm_solve_floquet_1d_piezo_v1(
        desc: *const fullmag_fdm_floquet_1d_ext_desc_v1,
        piezo: *const fullmag_fdm_floquet_1d_piezo_desc_v1,
        out: *mut fullmag_fdm_floquet_1d_ext_result_v1,
        err_buf: *mut c_char,
        err_cap: u64,
    ) -> i32;
    pub fn fullmag_fdm_solve_harmonic_balance_3d_piezo_v1(
        desc: *const fullmag_fdm_harmonic_balance_3d_desc_v1,
        piezo: *const fullmag_fdm_piezo_desc_v1,
        out: *mut fullmag_fdm_harmonic_balance_3d_result_v1,
        out_u_cell_re_im: *mut f64,
        u_double_count: u64,
        out_phi_e_re_im: *mut f64,
        phi_e_double_count: u64,
        out_strain: *mut f64,
        out_stress: *mut f64,
        tensor_double_count: u64,
        err_buf: *mut c_char,
        err_cap: u64,
    ) -> i32;
}

pub const FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_MECH_FIELD_OMEGA_LAT_DOT: u32 = 11;
pub const FULLMAG_FDM_MECH_FIELD_SIGMA_EDH: u32 = 12;
pub const FULLMAG_FDM_MECH_FIELD_PRESSURE: u32 = 13;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_elastodynamics_v21_physics_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub material_count: u32,
    pub use_mixed_up_incompressible: u32,
    pub mat_include_barnett_gyromagnetic: *const u8,
    pub mat_include_shape_rotation: *const u8,
    pub mat_shape_normal_xyz: *const f64,
    pub mat_gamma0_m_a_s: *const f64,
    pub mat_alpha_llg: *const f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_spectral_v21_physics_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub entry_count: u32,
    pub reserved0: u32,
    pub include_barnett_gyromagnetic: *const u8,
    pub include_shape_rotation: *const u8,
    pub shape_normal_xyz: *const f64,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fdm_elastodynamics_v21_physics_desc_v1>() == 56);
    assert!(std::mem::align_of::<fullmag_fdm_elastodynamics_v21_physics_desc_v1>() == 8);
    assert!(
        std::mem::offset_of!(
            fullmag_fdm_elastodynamics_v21_physics_desc_v1,
            mat_include_barnett_gyromagnetic
        ) == 16
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fdm_elastodynamics_v21_physics_desc_v1,
            mat_alpha_llg
        ) == 48
    );
    assert!(std::mem::size_of::<fullmag_fdm_spectral_v21_physics_desc_v1>() == 40);
    assert!(std::mem::align_of::<fullmag_fdm_spectral_v21_physics_desc_v1>() == 8);
    assert!(
        std::mem::offset_of!(
            fullmag_fdm_spectral_v21_physics_desc_v1,
            include_barnett_gyromagnetic
        ) == 16
    );
    assert!(
        std::mem::offset_of!(fullmag_fdm_spectral_v21_physics_desc_v1, shape_normal_xyz) == 32
    );
};

pub const FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_KINEMATICS_SMALL_STRAIN: u32 = 0;
pub const FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE: u32 = 1;
pub const FULLMAG_FDM_CONSTITUTIVE_SVK: u32 = 0;
pub const FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN: u32 = 1;
pub const FULLMAG_FDM_MECH_FIELD_GL_STRAIN: u32 = 14;
pub const FULLMAG_FDM_MECH_FIELD_PK2_STRESS: u32 = 15;
pub const FULLMAG_FDM_MECH_FIELD_PK1_STRESS: u32 = 16;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_schoenberg_interface_v1 {
    pub material_id_a: u32,
    pub material_id_b: u32,
    pub axis: u32,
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
pub struct fullmag_fdm_elastodynamics_v22_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub kinematics: u32,
    pub newton_max_iterations: u32,
    pub load_steps: u32,
    pub material_count: u32,
    pub newton_rtol: f64,
    pub newton_atol: f64,
    pub mat_kinematics: *const u32,
    pub mat_constitutive_model: *const u32,
    pub interfaces: *const fullmag_fdm_schoenberg_interface_v1,
    pub interface_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_elastodynamics_v22_telemetry_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub green_lagrange_active: u32,
    pub schoenberg_interface_count: u32,
    pub last_newton_iterations: u32,
    pub total_newton_iterations: u32,
    pub last_newton_rel_residual: f64,
    pub interface_energy_j: f64,
    pub min_deformation_jacobian: f64,
    pub max_green_lagrange_strain: f64,
}

impl Default for fullmag_fdm_elastodynamics_v22_telemetry_v1 {
    fn default() -> Self {
        Self {
            abi_version: FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1,
            struct_size: std::mem::size_of::<Self>() as u32,
            green_lagrange_active: 0,
            schoenberg_interface_count: 0,
            last_newton_iterations: 0,
            total_newton_iterations: 0,
            last_newton_rel_residual: 0.0,
            interface_energy_j: 0.0,
            min_deformation_jacobian: 1.0,
            max_green_lagrange_strain: 0.0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_spectral_v22_interfaces_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub interface_count: u32,
    pub reserved0: u32,
    pub interfaces: *const fullmag_fdm_schoenberg_interface_v1,
    pub floquet_layer_z_index: *const u32,
}

pub const FULLMAG_FDM_MECH_FIELD_PHI_E: u32 = 17;
pub const FULLMAG_FDM_MECH_FIELD_E_FIELD: u32 = 18;
pub const FULLMAG_FDM_MECH_FIELD_D_FIELD: u32 = 19;

pub const FULLMAG_FDM_ELECTRIC_BC_OPEN_CIRCUIT: u32 = 0;
pub const FULLMAG_FDM_ELECTRIC_BC_GROUNDED: u32 = 1;
pub const FULLMAG_FDM_ELECTRIC_BC_DIRICHLET_POTENTIAL: u32 = 2;
pub const FULLMAG_FDM_ELECTRIC_BC_FLOATING_ELECTRODE: u32 = 3;
pub const FULLMAG_FDM_ELECTRIC_BC_IDT_VOLTAGE: u32 = 4;
pub const FULLMAG_FDM_ELECTRIC_BC_VACUUM_HALFSPACE: u32 = 5;

pub const FULLMAG_FDM_PIEZO_GAUSS_SOLVER_AUTO: u32 = 0;
pub const FULLMAG_FDM_PIEZO_GAUSS_SOLVER_DIRECT: u32 = 1;
pub const FULLMAG_FDM_PIEZO_GAUSS_SOLVER_PCG: u32 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_piezo_material_v1 {
    pub piezo_active: u32,
    pub reserved0: u32,
    pub e_voigt_lab_c_m2: [f64; 18],
    pub epsilon_s_lab_upper: [f64; 6],
    pub free_charge_density_c_m3: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_electric_bc_desc_v1 {
    pub kind: u32,
    pub face_mask: u32,
    pub material_id: u32,
    pub electrode_index: u32,
    pub finger_pairs: u32,
    pub bipolar: u32,
    pub env_kind: u32,
    pub env_table_offset: u32,
    pub env_table_count: u32,
    pub env_interp_extrap: u32,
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
pub struct fullmag_fdm_piezo_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub material_count: u32,
    pub electric_bc_count: u32,
    pub floating_electrode_count: u32,
    pub gauss_solver_policy: u32,
    pub gauss_rel_tol: f64,
    pub gauss_abs_tol: f64,
    pub materials: *const fullmag_fdm_piezo_material_v1,
    pub electric_bcs: *const fullmag_fdm_electric_bc_desc_v1,
    pub env_times_s: *const f64,
    pub env_values: *const f64,
    pub env_table_len: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_piezo_scalars_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub piezo_active: u32,
    pub reserved0: u32,
    pub e_elec_j: f64,
    pub h_piezo_j: f64,
    pub gauss_residual_norm: f64,
    pub max_abs_phi_e_v: f64,
}

impl Default for fullmag_fdm_piezo_scalars_v1 {
    fn default() -> Self {
        Self {
            abi_version: FULLMAG_FDM_PIEZOELECTRIC_ABI_V1,
            struct_size: std::mem::size_of::<Self>() as u32,
            piezo_active: 0,
            reserved0: 0,
            e_elec_j: 0.0,
            h_piezo_j: 0.0,
            gauss_residual_norm: 0.0,
            max_abs_phi_e_v: 0.0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_floquet_1d_piezo_layer_v1 {
    pub piezo_active: u32,
    pub reserved0: u32,
    pub e_voigt_lab_c_m2: [f64; 18],
    pub epsilon_s_lab_upper: [f64; 6],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_floquet_1d_piezo_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub layer_count: u32,
    pub electric_bc_z_minus: u32,
    pub electric_bc_z_plus: u32,
    pub reserved0: u32,
    pub layers: *const fullmag_fdm_floquet_1d_piezo_layer_v1,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<fullmag_fdm_schoenberg_interface_v1>() == 232);
    assert!(std::mem::align_of::<fullmag_fdm_schoenberg_interface_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fdm_schoenberg_interface_v1, normal_lab) == 16);
    assert!(
        std::mem::offset_of!(fullmag_fdm_schoenberg_interface_v1, k_principal_pa_per_m) == 88
    );
    assert!(
        std::mem::offset_of!(fullmag_fdm_schoenberg_interface_v1, k_lab_upper6_pa_per_m) == 136
    );
    assert!(
        std::mem::offset_of!(fullmag_fdm_schoenberg_interface_v1, d_lab_upper6_pa_s_per_m) == 184
    );

    assert!(std::mem::size_of::<fullmag_fdm_elastodynamics_v22_desc_v1>() == 72);
    assert!(std::mem::align_of::<fullmag_fdm_elastodynamics_v22_desc_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fdm_elastodynamics_v22_desc_v1, newton_rtol) == 24);
    assert!(std::mem::offset_of!(fullmag_fdm_elastodynamics_v22_desc_v1, mat_kinematics) == 40);
    assert!(std::mem::offset_of!(fullmag_fdm_elastodynamics_v22_desc_v1, interfaces) == 56);
    assert!(std::mem::offset_of!(fullmag_fdm_elastodynamics_v22_desc_v1, interface_count) == 64);

    assert!(std::mem::size_of::<fullmag_fdm_elastodynamics_v22_telemetry_v1>() == 56);
    assert!(std::mem::align_of::<fullmag_fdm_elastodynamics_v22_telemetry_v1>() == 8);
    assert!(
        std::mem::offset_of!(
            fullmag_fdm_elastodynamics_v22_telemetry_v1,
            last_newton_rel_residual
        ) == 24
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fdm_elastodynamics_v22_telemetry_v1,
            max_green_lagrange_strain
        ) == 48
    );

    assert!(std::mem::size_of::<fullmag_fdm_spectral_v22_interfaces_desc_v1>() == 32);
    assert!(std::mem::align_of::<fullmag_fdm_spectral_v22_interfaces_desc_v1>() == 8);
    assert!(
        std::mem::offset_of!(fullmag_fdm_spectral_v22_interfaces_desc_v1, interfaces) == 16
    );
    assert!(
        std::mem::offset_of!(
            fullmag_fdm_spectral_v22_interfaces_desc_v1,
            floquet_layer_z_index
        ) == 24
    );

    assert!(std::mem::size_of::<fullmag_fdm_piezo_material_v1>() == 208);
    assert!(std::mem::align_of::<fullmag_fdm_piezo_material_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fdm_piezo_material_v1, e_voigt_lab_c_m2) == 8);
    assert!(std::mem::offset_of!(fullmag_fdm_piezo_material_v1, epsilon_s_lab_upper) == 152);
    assert!(std::mem::offset_of!(fullmag_fdm_piezo_material_v1, free_charge_density_c_m3) == 200);

    assert!(std::mem::size_of::<fullmag_fdm_electric_bc_desc_v1>() == 192);
    assert!(std::mem::align_of::<fullmag_fdm_electric_bc_desc_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fdm_electric_bc_desc_v1, voltage_v) == 40);
    assert!(std::mem::offset_of!(fullmag_fdm_electric_bc_desc_v1, total_charge_c) == 64);
    assert!(std::mem::offset_of!(fullmag_fdm_electric_bc_desc_v1, pitch_m) == 120);
    assert!(std::mem::offset_of!(fullmag_fdm_electric_bc_desc_v1, env_params) == 160);

    assert!(std::mem::size_of::<fullmag_fdm_piezo_desc_v1>() == 80);
    assert!(std::mem::align_of::<fullmag_fdm_piezo_desc_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fdm_piezo_desc_v1, gauss_rel_tol) == 24);
    assert!(std::mem::offset_of!(fullmag_fdm_piezo_desc_v1, materials) == 40);
    assert!(std::mem::offset_of!(fullmag_fdm_piezo_desc_v1, env_table_len) == 72);

    assert!(std::mem::size_of::<fullmag_fdm_piezo_scalars_v1>() == 48);
    assert!(std::mem::align_of::<fullmag_fdm_piezo_scalars_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fdm_piezo_scalars_v1, e_elec_j) == 16);
    assert!(std::mem::offset_of!(fullmag_fdm_piezo_scalars_v1, max_abs_phi_e_v) == 40);

    assert!(std::mem::size_of::<fullmag_fdm_floquet_1d_piezo_layer_v1>() == 200);
    assert!(std::mem::align_of::<fullmag_fdm_floquet_1d_piezo_layer_v1>() == 8);
    assert!(
        std::mem::offset_of!(fullmag_fdm_floquet_1d_piezo_layer_v1, epsilon_s_lab_upper) == 152
    );

    assert!(std::mem::size_of::<fullmag_fdm_floquet_1d_piezo_desc_v1>() == 32);
    assert!(std::mem::align_of::<fullmag_fdm_floquet_1d_piezo_desc_v1>() == 8);
    assert!(std::mem::offset_of!(fullmag_fdm_floquet_1d_piezo_desc_v1, layers) == 24);
};

pub const FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_HARMONIC_BALANCE_3D_ABI_V1: u32 = 1;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_floquet_1d_layer_v1 {
    pub m0: [f64; 3],
    pub eps0_voigt: [f64; 6],
    pub rot0_xyz: [f64; 3],
    pub ms_a_m: f64,
    pub aex_j_m: f64,
    pub aex_z_plus: f64,
    pub alpha_llg: f64,
    pub h_ext: [f64; 3],
    pub ku1_j_m3: f64,
    pub ku2_j_m3: f64,
    pub anis_u: [f64; 3],
    pub kc1_j_m3: f64,
    pub kc2_j_m3: f64,
    pub kc3_j_m3: f64,
    pub cubic_c1: [f64; 3],
    pub cubic_c2: [f64; 3],
    pub cubic_c3: [f64; 3],
    pub c_voigt_lab: [f64; 36],
    pub eta_kv_voigt_lab: [f64; 36],
    pub rho_kg_m3: f64,
    pub eta_mass_1_s: f64,
    pub beta_k_s: f64,
    pub b1_pa: f64,
    pub b2_pa: f64,
    pub b3_pa: f64,
    pub b4_pa: f64,
    pub iso_b_pa: f64,
    pub delta_kc1_ms_j_m3: f64,
    pub crystal_rot_row_major: [f64; 9],
    pub mel_law_kind: u32,
    pub is_ferromagnet: u32,
    pub include_rotation: u32,
    pub aniso_ref_stress_free: u32,
    pub has_uniaxial: u32,
    pub has_cubic: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_floquet_1d_ext_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub nz: u32,
    pub use_gpu: u32,
    pub include_demag: u32,
    pub include_exchange: u32,
    pub include_mechanics: u32,
    pub periodic_z: u32,
    pub bc_z_minus: u32,
    pub bc_z_plus: u32,
    pub target_kind: u32,
    pub requested_mode_count: u32,
    pub k_point_count: u32,
    pub include_k_rot_uu: u32,
    pub dx_m: f64,
    pub dy_m: f64,
    pub dz_m: f64,
    pub gamma0_m_a_s: f64,
    pub lk_impedance_z_minus: [f64; 3],
    pub lk_impedance_z_plus: [f64; 3],
    pub target_omega_rad_s: f64,
    pub omega_min_rad_s: f64,
    pub omega_max_rad_s: f64,
    pub modal_residual_tol: f64,
    pub layers: *const fullmag_fdm_floquet_1d_layer_v1,
    pub k_vectors_rad_per_m: *const f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_floquet_1d_ext_result_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub capacity_modes_per_k: u32,
    pub mode_stride_doubles: u32,
    pub out_omega_re_rad_s: *mut f64,
    pub out_omega_im_rad_s: *mut f64,
    pub out_chi_ph: *mut f64,
    pub out_eps_q: *mut f64,
    pub out_eps_u: *mut f64,
    pub out_eps_v: *mut f64,
    pub out_max_block_residual: *mut f64,
    pub out_branch_id: *mut u32,
    pub out_modes_found_per_k: *mut u32,
    pub out_modes_q_u_re_im: *mut f64,
    pub out_used_gpu: u32,
    pub out_n_q_dof: u32,
    pub out_n_u_dof: u32,
    pub out_total_modes_found: u32,
    pub out_raw_si_scale_ratio: f64,
    pub out_scaled_scale_ratio: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_harmonic_balance_3d_desc_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub mech_desc: *const fullmag_fdm_elastodynamics_desc_v1,
    pub mech_ext: *const fullmag_fdm_elastodynamics_ext_desc_v1,
    pub use_gpu: u32,
    pub include_demag: u32,
    pub include_exchange: u32,
    pub include_mechanics: u32,
    pub include_mag_damping: u32,
    pub include_mech_damping: u32,
    pub freq_count: u32,
    pub pad0: u32,
    pub gamma0_m_a_s: f64,
    pub k_vector_rad_per_m: [f64; 3],
    pub h_ext_a_m: [f64; 3],
    pub h_rf_re_a_m: [f64; 3],
    pub h_rf_im_a_m: [f64; 3],
    pub m0_aos: *const f64,
    pub u0_cell_aos: *const f64,
    pub ms_cell: *const f64,
    pub aex_cell: *const f64,
    pub alpha_cell: *const f64,
    pub h_ext_cell_aos: *const f64,
    pub h_rf_cell_re_im: *const f64,
    pub ku1_cell: *const f64,
    pub ku2_cell: *const f64,
    pub anis_u_cell_aos: *const f64,
    pub kc1_cell: *const f64,
    pub kc2_cell: *const f64,
    pub kc3_cell: *const f64,
    pub cubic_c1_cell_aos: *const f64,
    pub cubic_c2_cell_aos: *const f64,
    pub cubic_c3_cell_aos: *const f64,
    pub frequencies_hz: *const f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_harmonic_balance_3d_desc_susceptibility_v1 {
    pub base: fullmag_fdm_harmonic_balance_3d_desc_v1,
    pub out_susceptibility: *mut f64,
    pub susceptibility_double_count: u64,
}

impl fullmag_fdm_harmonic_balance_3d_desc_susceptibility_v1 {
    /// Advertise the v1 prefix alone when the optional susceptibility output is empty.
    pub fn with_output(
        mut base: fullmag_fdm_harmonic_balance_3d_desc_v1,
        output: &mut [[f64; 22]],
    ) -> Self {
        base.struct_size = if output.is_empty() {
            std::mem::size_of::<fullmag_fdm_harmonic_balance_3d_desc_v1>()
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

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_harmonic_balance_3d_result_v1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub freq_count: u32,
    pub n_cells: u32,
    pub out_m_complex_re_im: *mut f64,
    pub out_q_complex_re_im: *mut f64,
    pub out_mean_delta_u_re_im: *mut f64,
    pub out_disp_amplitude_m: *mut f64,
    pub out_absorbed_power_w: *mut f64,
    pub out_eps_q: *mut f64,
    pub out_eps_u: *mut f64,
    pub out_max_block_residual: *mut f64,
    pub out_cudss_npivots_total: u64,
    pub out_used_gpu: u32,
    pub out_n_q_dof: u32,
    pub out_n_u_dof: u32,
    pub out_n_ghost_dof: u32,
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;
    use std::mem::{align_of, offset_of, size_of};

    use super::*;

    #[test]
    fn susceptibility_abi_v1_preserves_the_original_descriptor_for_existing_requests() {
        use std::mem::{offset_of, size_of};
        type Base = fullmag_fdm_harmonic_balance_3d_desc_v1;
        type Extended = fullmag_fdm_harmonic_balance_3d_desc_susceptibility_v1;
        assert_eq!(offset_of!(Extended, base), 0);
        assert_eq!(offset_of!(Extended, out_susceptibility), size_of::<Base>());
        #[cfg(target_pointer_width = "64")]
        assert_eq!((size_of::<Base>(), size_of::<Extended>()), (296, 312));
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

    #[test]
    fn stats_policy_v1_has_frozen_layout_and_ffi_symbol() {
        assert_eq!(size_of::<fullmag_fdm_stats_policy_v1>(), 24);
        assert_eq!(align_of::<fullmag_fdm_stats_policy_v1>(), 8);
        assert_eq!(offset_of!(fullmag_fdm_stats_policy_v1, quantity_mask), 16);
        let _setter: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_stats_policy_v1,
        ) -> i32 = fullmag_fdm_backend_set_stats_policy_v1;
    }

    #[test]
    fn regional_field_drive_v1_has_append_only_layout_and_ffi_symbol() {
        assert_eq!(FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V1, 1);
        assert_eq!(size_of::<fullmag_fdm_regional_field_drive_desc_v1>(), 120);
        assert_eq!(align_of::<fullmag_fdm_regional_field_drive_desc_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_regional_field_drive_desc_v1, field_xyz),
            8
        );
        assert_eq!(
            offset_of!(fullmag_fdm_regional_field_drive_desc_v1, piecewise_points),
            104
        );
        let _symbol: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_regional_field_drive_desc_v1,
            u32,
        ) -> i32 = fullmag_fdm_backend_set_regional_field_drives_v1;
    }

    #[test]
    fn regional_field_drive_v2_keeps_v1_stride_and_adds_waveform_origin() {
        assert_eq!(FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V2, 2);
        assert_eq!(size_of::<fullmag_fdm_regional_field_drive_desc_v1>(), 120);
        assert_eq!(size_of::<fullmag_fdm_regional_field_drive_desc_v2>(), 128);
        assert_eq!(
            offset_of!(fullmag_fdm_regional_field_drive_desc_v2, waveform_origin_time_s),
            120
        );
        let _symbol: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_regional_field_drive_desc_v2,
            u32,
        ) -> i32 = fullmag_fdm_backend_set_regional_field_drives_v2;
    }

    #[test]
    fn regional_field_drive_v3_appends_the_time_program() {
        assert_eq!(FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V3, 3);
        assert_eq!(size_of::<fullmag_fdm_regional_field_drive_desc_v3>(), 144);
        assert_eq!(
            offset_of!(fullmag_fdm_regional_field_drive_desc_v3, time_program),
            128
        );
        assert_eq!(
            fullmag_fdm_regional_field_drive_waveform::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_HOST_MULTIPLIER
                as u32,
            5
        );
        let _symbol: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_regional_field_drive_desc_v3,
            u32,
        ) -> i32 = fullmag_fdm_backend_set_regional_field_drives_v3;
        let _eval: unsafe extern "C" fn(*const f64, u64, f64) -> f64 =
            fullmag_fdm_time_expression_eval_v1;
    }

    #[test]
    fn adaptive_execution_telemetry_v1_has_stable_layout() {
        assert_eq!(size_of::<fullmag_fdm_adaptive_execution_telemetry_v1>(), 64);
        assert_eq!(align_of::<fullmag_fdm_adaptive_execution_telemetry_v1>(), 8);
    }

    #[test]
    fn precision_policy_telemetry_v1_has_stable_layout_and_ffi_symbol() {
        assert_eq!(size_of::<fullmag_fdm_precision_policy_telemetry_v1>(), 40);
        assert_eq!(align_of::<fullmag_fdm_precision_policy_telemetry_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_precision_policy_telemetry_v1, storage_precision),
            12
        );
        assert_eq!(
            offset_of!(fullmag_fdm_precision_policy_telemetry_v1, metric_valid_mask),
            32
        );
        let _symbol: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_precision_policy_telemetry_v1,
        ) -> i32 = fullmag_fdm_backend_get_precision_policy_telemetry_v1;
    }

    #[test]
    fn local_pipeline_telemetry_v1_has_stable_layout_and_ffi_symbol() {
        assert_eq!(size_of::<fullmag_fdm_local_pipeline_telemetry_v1>(), 208);
        assert_eq!(align_of::<fullmag_fdm_local_pipeline_telemetry_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_local_pipeline_telemetry_v1, metric_valid_mask),
            32
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_local_pipeline_telemetry_v1,
                graph_attempt_execution_count
            ),
            144
        );
        let _symbol: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_local_pipeline_telemetry_v1,
        ) -> i32 = fullmag_fdm_backend_get_local_pipeline_telemetry_v1;
    }

    #[test]
    fn gpu_workspace_telemetry_v1_has_stable_layout_and_ffi_symbol() {
        assert_eq!(size_of::<fullmag_fdm_gpu_workspace_telemetry_v1>(), 160);
        assert_eq!(align_of::<fullmag_fdm_gpu_workspace_telemetry_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_gpu_workspace_telemetry_v1, metric_valid_mask),
            24
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_gpu_workspace_telemetry_v1,
                setup_device_allocation_count
            ),
            56
        );
        assert_eq!(
            offset_of!(fullmag_fdm_gpu_workspace_telemetry_v1, observed_step_count),
            152
        );
        let _symbol: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_gpu_workspace_telemetry_v1,
        ) -> i32 = fullmag_fdm_backend_get_gpu_workspace_telemetry_v1;
    }

    #[test]
    fn adaptive_numerics_telemetry_v1_has_stable_layout_and_ffi_symbol() {
        assert_eq!(size_of::<fullmag_fdm_adaptive_numerics_telemetry_v1>(), 96);
        assert_eq!(align_of::<fullmag_fdm_adaptive_numerics_telemetry_v1>(), 8);
        assert_eq!(
            offset_of!(
                fullmag_fdm_adaptive_numerics_telemetry_v1,
                terminal_observation_count
            ),
            24
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_adaptive_numerics_telemetry_v1,
                last_terminal_normalized_error
            ),
            48
        );
        let _symbol: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_adaptive_numerics_telemetry_v1,
        ) -> i32 = fullmag_fdm_backend_get_adaptive_numerics_telemetry_v1;
    }

    fn layout_record<'a>(
        records: &'a [fullmag_fdm_cpu_transport_abi_layout_record_v1],
        index: usize,
        expected_name: &str,
    ) -> &'a fullmag_fdm_cpu_transport_abi_layout_record_v1 {
        let record = &records[index];
        let actual_name = unsafe { CStr::from_ptr(record.record_name) }
            .to_str()
            .expect("layout record names must be UTF-8");
        assert_eq!(actual_name, expected_name);
        record
    }

    macro_rules! assert_layout_record {
        ($records:expr, $index:expr, $name:literal, $type:ty, [$($field:ident),+ $(,)?]) => {{
            let record = layout_record($records, $index, $name);
            assert_eq!(record.size, size_of::<$type>() as u64, "{} size", $name);
            assert_eq!(record.alignment, align_of::<$type>() as u64, "{} alignment", $name);
            let expected = [$( (stringify!($field), offset_of!($type, $field) as u64) ),+];
            assert_eq!(record.field_count, expected.len() as u64, "{} field count", $name);
            let fields = unsafe {
                std::slice::from_raw_parts(record.fields, record.field_count as usize)
            };
            for (field, (expected_name, expected_offset)) in fields.iter().zip(expected) {
                let actual_name = unsafe { CStr::from_ptr(field.field_name) }
                    .to_str()
                    .expect("layout field names must be UTF-8");
                assert_eq!(actual_name, expected_name, "{} field name", $name);
                assert_eq!(field.offset, expected_offset, "{}.{expected_name} offset", $name);
            }
        }};
    }

    #[test]
    fn cpu_transport_abi_layout_manifest_matches_every_rust_record_field() {
        let manifest = unsafe { fullmag_fdm_cpu_transport_abi_layout_manifest_get_v1() };
        assert!(!manifest.is_null());
        let manifest = unsafe { &*manifest };
        assert_eq!(manifest.abi_version, FULLMAG_FDM_CPU_TRANSPORT_ABI_V1);
        assert_eq!(
            manifest.struct_size as usize,
            size_of::<fullmag_fdm_cpu_transport_abi_layout_manifest_v1>()
        );
        assert_eq!(manifest.reserved_flags, 0);
        let records =
            unsafe { std::slice::from_raw_parts(manifest.records, manifest.record_count as usize) };
        assert_eq!(records.len(), 19);

        assert_layout_record!(
            records,
            0,
            "fullmag_fdm_cpu_transport_grid_v1",
            fullmag_fdm_cpu_transport_grid_v1,
            [nx, ny, nz, dx_m, dy_m, dz_m]
        );
        assert_layout_record!(
            records,
            1,
            "fullmag_fdm_cpu_f64_buffer_v1",
            fullmag_fdm_cpu_f64_buffer_v1,
            [data, capacity, length]
        );
        assert_layout_record!(
            records,
            2,
            "fullmag_fdm_cpu_charge_boundary_v1",
            fullmag_fdm_cpu_charge_boundary_v1,
            [kind, reserved, value]
        );
        assert_layout_record!(
            records,
            3,
            "fullmag_fdm_cpu_spin_boundary_v1",
            fullmag_fdm_cpu_spin_boundary_v1,
            [kind, reserved, potential_v]
        );
        assert_layout_record!(
            records,
            4,
            "fullmag_fdm_cpu_specified_current_face_v1",
            fullmag_fdm_cpu_specified_current_face_v1,
            [
                axis,
                outward_normal_sign,
                face_index,
                adjacent_cell,
                area_m2,
                outward_current_density_a_per_m2
            ]
        );
        assert_layout_record!(
            records,
            5,
            "fullmag_fdm_cpu_transport_interface_v1",
            fullmag_fdm_cpu_transport_interface_v1,
            [
                interface_id,
                axis,
                kind,
                negative_cell,
                positive_cell,
                from_cell,
                to_cell,
                g_up_s_per_m2,
                g_down_s_per_m2,
                g_r_s_per_m2,
                g_i_s_per_m2,
                magnetization
            ]
        );
        assert_layout_record!(
            records,
            6,
            "fullmag_fdm_cpu_charge_interface_observation_v1",
            fullmag_fdm_cpu_charge_interface_observation_v1,
            [
                interface_id,
                axis,
                reserved,
                negative_cell,
                positive_cell,
                from_cell,
                to_cell,
                g_up_s_per_m2,
                g_down_s_per_m2,
                from_potential_trace_v,
                to_potential_trace_v,
                delta_potential_trace_v,
                from_to_current_density_a_per_m2,
                global_face_current_density_a_per_m2
            ]
        );
        assert_layout_record!(
            records,
            7,
            "fullmag_fdm_cpu_charge_interface_observation_buffer_v1",
            fullmag_fdm_cpu_charge_interface_observation_buffer_v1,
            [data, capacity, length]
        );
        assert_layout_record!(
            records,
            8,
            "fullmag_fdm_cpu_spin_interface_observation_v1",
            fullmag_fdm_cpu_spin_interface_observation_v1,
            [
                interface_id,
                axis,
                reserved,
                negative_cell,
                positive_cell,
                from_cell,
                to_cell,
                incoming_longitudinal_a_per_m2,
                backflow_longitudinal_a_per_m2,
                absorbed_transverse_a_per_m2,
                negative_cell_flux_positive_axis_a_per_m2,
                positive_cell_flux_positive_axis_a_per_m2,
                from_side_outgoing_a_per_m2,
                to_side_transmitted_a_per_m2
            ]
        );
        assert_layout_record!(
            records,
            9,
            "fullmag_fdm_cpu_spin_interface_observation_buffer_v1",
            fullmag_fdm_cpu_spin_interface_observation_buffer_v1,
            [data, capacity, length]
        );
        assert_layout_record!(
            records,
            10,
            "fullmag_fdm_cpu_spin_reaction_lengths_v1",
            fullmag_fdm_cpu_spin_reaction_lengths_v1,
            [spin_flip_m, exchange_m, dephasing_m]
        );
        assert_layout_record!(
            records,
            11,
            "fullmag_fdm_cpu_charge_request_v1",
            fullmag_fdm_cpu_charge_request_v1,
            [
                abi_version,
                struct_size,
                reserved_flags,
                grid,
                device,
                precision,
                conductivity_s_per_m,
                conductivity_len,
                active_cells,
                active_cells_len,
                boundaries,
                specified_current_faces,
                specified_current_face_count,
                interfaces,
                interface_count,
                gauge,
                reserved0,
                relative_tolerance,
                absolute_tolerance_a_per_m3,
                max_iterations,
                api_version,
                operator_version,
                solver_version,
                residual_version,
                impressed_potential_jump_faces,
                impressed_potential_jump_face_count
            ]
        );
        assert_layout_record!(
            records,
            12,
            "fullmag_fdm_cpu_charge_result_v1",
            fullmag_fdm_cpu_charge_result_v1,
            [
                abi_version,
                struct_size,
                reserved_flags,
                status,
                reserved0,
                potential_v,
                jc_x_a_per_m2,
                jc_y_a_per_m2,
                jc_z_a_per_m2,
                jc_cell_xyz_a_per_m2,
                interface_observations,
                iterations,
                algebraic_residual_l2_a_per_m3,
                recomputed_algebraic_residual_l2_a_per_m3,
                physical_balance_integrated_l2_a,
                max_cell_current_imbalance_a,
                max_abs_divergence_a_per_m3,
                boundary_outward_current_a,
                net_boundary_current_a,
                accepted_snapshot_identity,
                accepted_snapshot,
                api_version,
                operator_version,
                interface_operator_version,
                solver_version,
                residual_version,
                runtime_owner,
                error_message
            ]
        );
        assert_layout_record!(
            records,
            13,
            "fullmag_fdm_cpu_steady_spin_request_v1",
            fullmag_fdm_cpu_steady_spin_request_v1,
            [
                abi_version,
                struct_size,
                reserved_flags,
                grid,
                device,
                precision,
                spin_conductivity_s_per_m,
                spin_conductivity_len,
                polarization,
                polarization_len,
                spin_hall_angle,
                spin_hall_angle_len,
                magnetization_xyz,
                magnetization_xyz_len,
                reactions,
                reaction_count,
                active_cells,
                active_cells_len,
                region_ids,
                region_id_count,
                boundaries,
                interfaces,
                interface_count,
                torque_target_cells,
                torque_target_cells_len,
                saturation_magnetization_a_per_m,
                saturation_magnetization_len,
                gamma_e_rad_per_s_t,
                relative_tolerance,
                absolute_tolerance_a,
                local_relative_tolerance,
                local_absolute_tolerance_a_per_m3,
                max_iterations,
                gmres_restart,
                api_version,
                formula_version,
                operator_version,
                electric_reconstruction_version,
                solver_version,
                residual_version,
                local_residual_version,
                interface_version,
                torque_operator_version
            ]
        );
        assert_layout_record!(
            records,
            14,
            "fullmag_fdm_cpu_steady_spin_result_v1",
            fullmag_fdm_cpu_steady_spin_result_v1,
            [
                abi_version,
                struct_size,
                reserved_flags,
                status,
                reserved0,
                spin_potential_xyz_v,
                q_x_xyz_a_per_m2,
                q_y_xyz_a_per_m2,
                q_z_xyz_a_per_m2,
                q_cell_ia_a_per_m2,
                reaction_spin_flip_xyz_a_per_m3,
                reaction_exchange_xyz_a_per_m3,
                reaction_dephasing_xyz_a_per_m3,
                reaction_total_xyz_a_per_m3,
                transport_torque_xyz_per_s,
                interface_observations,
                iterations,
                gmres_restart,
                initial_rhs_integrated_l2_a,
                recursive_residual_integrated_l2_a,
                recomputed_balance_integrated_l2_a,
                balance_tolerance_integrated_l2_a,
                boundary_outward_current_a,
                global_balance_closure_a,
                relative_global_balance,
                max_abs_residual_a_per_m3,
                api_version,
                formula_version,
                operator_version,
                electric_reconstruction_version,
                solver_version,
                residual_version,
                local_residual_version,
                interface_version,
                torque_operator_version,
                runtime_owner,
                convergence_reason,
                error_message
            ]
        );
        assert_layout_record!(
            records,
            15,
            "fullmag_fdm_cpu_transport_abi_layout_field_v1",
            fullmag_fdm_cpu_transport_abi_layout_field_v1,
            [field_name, offset]
        );
        assert_layout_record!(
            records,
            16,
            "fullmag_fdm_cpu_transport_abi_layout_record_v1",
            fullmag_fdm_cpu_transport_abi_layout_record_v1,
            [record_name, size, alignment, field_count, fields]
        );
        assert_layout_record!(
            records,
            17,
            "fullmag_fdm_cpu_transport_abi_layout_manifest_v1",
            fullmag_fdm_cpu_transport_abi_layout_manifest_v1,
            [
                abi_version,
                struct_size,
                reserved_flags,
                record_count,
                records
            ]
        );
        assert_layout_record!(
            records,
            18,
            "fullmag_fdm_cpu_impressed_potential_jump_face_v1",
            fullmag_fdm_cpu_impressed_potential_jump_face_v1,
            [
                source_cut_index,
                axis,
                normal_sign,
                negative_cell,
                positive_cell,
                potential_jump_v
            ]
        );
    }

    #[test]
    fn step_stats_abi_carries_hot_loop_scalar_readback_audit() {
        let stats = fullmag_fdm_step_stats {
            step: 1,
            time_seconds: 0.0,
            dt_seconds: 1.0e-12,
            exchange_energy_joules: 0.0,
            demag_energy_joules: 0.0,
            external_energy_joules: 0.0,
            anisotropy_energy_joules: 0.0,
            cubic_energy_joules: 0.0,
            dmi_energy_joules: 0.0,
            total_energy_joules: 0.0,
            max_effective_field_amplitude: 0.0,
            max_demag_field_amplitude: 0.0,
            max_rhs_amplitude: 0.0,
            max_torque_Apm: 0.0,
            suggested_next_dt: 0.0,
            wall_time_ns: 0,
            hot_loop_d2h_bytes: 24,
            hot_loop_host_sync_count: 1,
            hot_loop_control_scalar_d2h_bytes: 24,
            hot_loop_control_scalar_host_sync_count: 1,
            multilayer_refresh_count: 1,
            multilayer_forward_fft_count: 3,
            multilayer_inverse_fft_count: 3,
            multilayer_pair_accumulation_count: 9,
        };

        assert_eq!(stats.hot_loop_d2h_bytes, 24);
        assert_eq!(stats.hot_loop_host_sync_count, 1);
        assert_eq!(stats.hot_loop_control_scalar_d2h_bytes, 24);
        assert_eq!(stats.hot_loop_control_scalar_host_sync_count, 1);
        assert_eq!(stats.multilayer_refresh_count, 1);
        assert_eq!(stats.multilayer_forward_fft_count, 3);
        assert_eq!(stats.multilayer_inverse_fft_count, 3);
        assert_eq!(stats.multilayer_pair_accumulation_count, 9);
    }

    #[test]
    fn adaptive_attempt_v1_is_a_fixed_batched_trace_record() {
        assert_eq!(size_of::<fullmag_fdm_adaptive_attempt_v1>(), 56);
        assert_eq!(offset_of!(fullmag_fdm_adaptive_attempt_v1, abi_version), 0);
        assert_eq!(
            offset_of!(fullmag_fdm_adaptive_attempt_v1, attempt_index),
            8
        );
        assert_eq!(
            offset_of!(fullmag_fdm_adaptive_attempt_v1, dt_attempt_seconds),
            24
        );
        assert_eq!(
            offset_of!(fullmag_fdm_adaptive_attempt_v1, dt_next_seconds),
            48
        );
        assert_eq!(FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1, 51);
        let _copy: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_adaptive_attempt_v1,
            u32,
            *mut u32,
        ) -> i32 = fullmag_fdm_backend_copy_adaptive_attempts_v1;
    }

    #[test]
    fn adaptive_batch_step_v1_has_stable_layout_and_ffi_symbol() {
        assert_eq!(
            FULLMAG_FDM_ADAPTIVE_CONTROL_CUDA_CONDITIONAL_GRAPH_BATCHED,
            3
        );
        assert_eq!(size_of::<fullmag_fdm_adaptive_batch_step_v1>(), 64);
        assert_eq!(offset_of!(fullmag_fdm_adaptive_batch_step_v1, step), 16);
        assert_eq!(
            offset_of!(fullmag_fdm_adaptive_batch_step_v1, time_seconds),
            24
        );
        assert_eq!(
            offset_of!(fullmag_fdm_adaptive_batch_step_v1, rejected_attempts),
            56
        );
        assert_eq!(FULLMAG_FDM_ADAPTIVE_BATCH_STEP_CAPACITY_V1, 64);
        let _step: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            f64,
            f64,
            u32,
            *mut fullmag_fdm_adaptive_batch_step_v1,
            u32,
            *mut u32,
        ) -> i32 = fullmag_fdm_backend_step_adaptive_batch_v1;
        let _single_endpoint: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            f64,
            f64,
            *mut fullmag_fdm_step_stats,
        ) -> i32 = fullmag_fdm_backend_step_rk45_single_stage_end_v1;
        let _endpoint: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            f64,
            f64,
            *mut fullmag_fdm_adaptive_batch_step_v1,
        ) -> i32 = fullmag_fdm_backend_step_rk45_stage_end_v1;
    }

    #[test]
    fn fsal_telemetry_v1_is_separate_from_frozen_step_stats_layout() {
        assert_eq!(size_of::<fullmag_fdm_step_stats>(), 192);
        assert_eq!(
            offset_of!(fullmag_fdm_step_stats, multilayer_pair_accumulation_count),
            184
        );
        assert_eq!(size_of::<fullmag_fdm_fsal_telemetry_v1>(), 64);
        assert_eq!(offset_of!(fullmag_fdm_fsal_telemetry_v1, abi_version), 0);
        assert_eq!(offset_of!(fullmag_fdm_fsal_telemetry_v1, struct_size), 4);
        assert_eq!(
            offset_of!(fullmag_fdm_fsal_telemetry_v1, transaction_commit_count),
            56
        );
        let _query: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_fsal_telemetry_v1,
        ) -> i32 = fullmag_fdm_backend_get_fsal_telemetry_v1;
    }

    #[test]
    fn fsal_telemetry_v2_appends_typed_reason_counts() {
        assert_eq!(size_of::<fullmag_fdm_fsal_telemetry_v2>(), 192);
        assert_eq!(offset_of!(fullmag_fdm_fsal_telemetry_v2, abi_version), 0);
        assert_eq!(offset_of!(fullmag_fdm_fsal_telemetry_v2, struct_size), 4);
        assert_eq!(
            offset_of!(fullmag_fdm_fsal_telemetry_v2, invalidation_reason_counts),
            64
        );
        let _query: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_fsal_telemetry_v2,
        ) -> i32 = fullmag_fdm_backend_get_fsal_telemetry_v2;
    }

    #[test]
    fn step_transaction_telemetry_v1_has_frozen_layout_and_ffi_symbol() {
        assert_eq!(size_of::<fullmag_fdm_step_transaction_telemetry_v1>(), 96);
        assert_eq!(
            offset_of!(fullmag_fdm_step_transaction_telemetry_v1, capture_count),
            16
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_step_transaction_telemetry_v1,
                stale_publication_count
            ),
            88
        );
        let _query: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_step_transaction_telemetry_v1,
        ) -> i32 = fullmag_fdm_backend_get_step_transaction_telemetry_v1;
    }

    #[test]
    fn endpoint_cache_telemetry_v1_has_frozen_layout_and_ffi_symbol() {
        assert_eq!(size_of::<fullmag_fdm_endpoint_cache_telemetry_v1>(), 240);
        assert_eq!(align_of::<fullmag_fdm_endpoint_cache_telemetry_v1>(), 8);
        assert_eq!(
            offset_of!(
                fullmag_fdm_endpoint_cache_telemetry_v1,
                accepted_state_revision
            ),
            16
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_endpoint_cache_telemetry_v1,
                last_step_energy_reduction_count
            ),
            232
        );
        let _query: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_endpoint_cache_telemetry_v1,
        ) -> i32 = fullmag_fdm_backend_get_endpoint_cache_telemetry_v1;
    }

    #[test]
    fn cpu_oersted_append_only_layout_matches_native_manifest() {
        let layout = unsafe { fullmag_fdm_cpu_oersted_abi_layout_get_v1() };
        assert!(!layout.is_null());
        let layout = unsafe { &*layout };
        assert_eq!(layout.abi_version, FULLMAG_FDM_CPU_OERSTED_ABI_V1);
        assert_eq!(
            layout.struct_size as usize,
            size_of::<fullmag_fdm_cpu_oersted_abi_layout_v1>()
        );
        assert_eq!(layout.reserved_flags, 0);
        assert_eq!(
            (layout.source_cut_size, layout.source_cut_alignment),
            (
                size_of::<fullmag_fdm_cpu_oersted_source_cut_v1>() as u64,
                align_of::<fullmag_fdm_cpu_oersted_source_cut_v1>() as u64
            )
        );
        assert_eq!(
            (layout.certificate_size, layout.certificate_alignment),
            (
                size_of::<fullmag_fdm_cpu_oersted_certificate_v1>() as u64,
                align_of::<fullmag_fdm_cpu_oersted_certificate_v1>() as u64
            )
        );
        assert_eq!(
            (layout.request_size, layout.request_alignment),
            (
                size_of::<fullmag_fdm_cpu_oersted_request_v1>() as u64,
                align_of::<fullmag_fdm_cpu_oersted_request_v1>() as u64
            )
        );
        assert_eq!(
            (layout.result_size, layout.result_alignment),
            (
                size_of::<fullmag_fdm_cpu_oersted_result_v1>() as u64,
                align_of::<fullmag_fdm_cpu_oersted_result_v1>() as u64
            )
        );

        let manifest = unsafe { fullmag_fdm_cpu_oersted_abi_layout_manifest_get_v1() };
        assert!(!manifest.is_null());
        let manifest = unsafe { &*manifest };
        assert_eq!(manifest.abi_version, FULLMAG_FDM_CPU_OERSTED_ABI_V1);
        assert_eq!(manifest.reserved_flags, 0);
        let records =
            unsafe { std::slice::from_raw_parts(manifest.records, manifest.record_count as usize) };
        assert_eq!(records.len(), 8);
        assert_layout_record!(
            records,
            0,
            "fullmag_fdm_cpu_oersted_const_f64_buffer_v1",
            fullmag_fdm_cpu_oersted_const_f64_buffer_v1,
            [data, length]
        );
        assert_layout_record!(
            records,
            1,
            "fullmag_fdm_cpu_oersted_const_u64_buffer_v1",
            fullmag_fdm_cpu_oersted_const_u64_buffer_v1,
            [data, length]
        );
        assert_layout_record!(
            records,
            2,
            "fullmag_fdm_cpu_oersted_const_i8_buffer_v1",
            fullmag_fdm_cpu_oersted_const_i8_buffer_v1,
            [data, length]
        );
        assert_layout_record!(
            records,
            3,
            "fullmag_fdm_cpu_oersted_source_cut_v1",
            fullmag_fdm_cpu_oersted_source_cut_v1,
            [
                stable_id,
                component_label,
                ordered_internal_face_ids,
                ordered_normals,
                drive_id,
                drive_kind,
                drive_value,
                drive_si_unit,
                revision,
                digest
            ]
        );
        assert_layout_record!(
            records,
            4,
            "fullmag_fdm_cpu_oersted_certificate_v1",
            fullmag_fdm_cpu_oersted_certificate_v1,
            [
                abi_version,
                struct_size,
                reserved_flags,
                closure_kind,
                global_continuity_passed,
                exterior_flux_passed,
                component_flux_passed,
                return_path_complete,
                reserved0,
                revision,
                version,
                digest,
                geometry_digest,
                conductor_mask_revision,
                conductor_mask_digest,
                face_current_revision,
                face_current_digest,
                component_labels,
                component_count,
                divergence_tolerance_a_per_m3,
                exterior_current_tolerance_a,
                measured_max_abs_divergence_a_per_m3,
                measured_component_exterior_current_a,
                source_cuts,
                source_cut_count,
                imported_certification_method,
                imported_field_digest
            ]
        );
        assert_layout_record!(
            records,
            5,
            "fullmag_fdm_cpu_oersted_request_v1",
            fullmag_fdm_cpu_oersted_request_v1,
            [
                abi_version,
                struct_size,
                reserved_flags,
                grid,
                origin_m,
                boundaries,
                reserved0,
                conductor_mask,
                conductor_mask_len,
                target_mask,
                target_mask_len,
                jc_x_a_per_m2,
                jc_y_a_per_m2,
                jc_z_a_per_m2,
                geometry_revision,
                geometry_digest,
                conductor_mask_revision,
                conductor_mask_digest,
                target_mask_revision,
                target_mask_digest,
                face_current_revision,
                face_current_digest,
                source_identity,
                envelope_revision,
                envelope_digest,
                stage_identity,
                evaluation_time_s,
                evaluated_envelope_multiplier,
                trusted_snapshot_revision,
                trusted_snapshot_digest,
                certificate
            ]
        );
        assert_layout_record!(
            records,
            6,
            "fullmag_fdm_cpu_oersted_result_v1",
            fullmag_fdm_cpu_oersted_result_v1,
            [
                abi_version,
                struct_size,
                reserved_flags,
                status,
                reserved0,
                field_xyz_a_per_m,
                face_current_revision,
                certificate_revision,
                trusted_snapshot_revision,
                envelope_revision,
                stage_identity,
                evaluation_time_s,
                evaluated_envelope_multiplier,
                plan_build_count,
                kernel_build_count,
                numerical_buffer_allocation_count,
                resolved_field_hit_count,
                resolved_field_miss_count,
                resolved_field_invalidation_count,
                trusted_fast_path_hit_count,
                resolved_field_reused,
                diagnostics_available,
                divergence_current_rms_a_per_m3,
                divergence_field_rms_a_per_m2,
                curl_h_minus_j_rms_a_per_m2,
                api_version,
                formula_version,
                reconstruction_version,
                operator_version,
                realization_version,
                engine_version,
                certificate_version,
                face_current_digest,
                certificate_digest,
                trusted_snapshot_digest,
                resolved_field_cache_key_digest,
                kernel_plan_cache_key_digest,
                source_identity,
                error_message
            ]
        );
        assert_layout_record!(
            records,
            7,
            "fullmag_fdm_cpu_oersted_abi_layout_v1",
            fullmag_fdm_cpu_oersted_abi_layout_v1,
            [
                abi_version,
                struct_size,
                reserved_flags,
                source_cut_size,
                source_cut_alignment,
                certificate_size,
                certificate_alignment,
                request_size,
                request_alignment,
                result_size,
                result_alignment
            ]
        );
    }

    #[test]
    fn llg_checkpoint_info_v1_matches_the_frozen_c_layout() {
        assert_eq!(size_of::<fullmag_fdm_llg_checkpoint_info_v1>(), 96);
        assert_eq!(align_of::<fullmag_fdm_llg_checkpoint_info_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v1, schema_version),
            0
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v1, cell_count),
            16
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v1, current_time),
            40
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_llg_checkpoint_info_v1,
                transport_attempt_generation
            ),
            56
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v1, abm_last_dt),
            72
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v1, adaptive_previous_error),
            88
        );
    }

    #[test]
    fn llg_checkpoint_info_v2_matches_the_exact_execution_layout() {
        assert_eq!(FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V2, 2);
        assert_eq!(size_of::<fullmag_fdm_llg_checkpoint_info_v2>(), 248);
        assert_eq!(align_of::<fullmag_fdm_llg_checkpoint_info_v2>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v2, device_ordinal),
            40
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v2, cell_count),
            48
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v2, accepted_step_index),
            72
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v2, current_time),
            88
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v2, rhs_source_revision),
            112
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v2, abm_last_dt),
            152
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v2, adaptive_previous_error),
            168
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_llg_checkpoint_info_v2,
                fsal_accepted_state_revision
            ),
            176
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v2, fsal_integrator_identity),
            240
        );
    }

    #[test]
    fn llg_checkpoint_info_v3_matches_the_exact_execution_and_rng_layout() {
        assert_eq!(FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V3, 3);
        assert_eq!(
            size_of::<fullmag_fdm_checkpoint_execution_identity_v3>(),
            88
        );
        assert_eq!(
            align_of::<fullmag_fdm_checkpoint_execution_identity_v3>(),
            4
        );
        assert_eq!(
            offset_of!(fullmag_fdm_checkpoint_execution_identity_v3, device_ordinal),
            80
        );
        assert_eq!(size_of::<fullmag_fdm_llg_checkpoint_info_v3>(), 320);
        assert_eq!(align_of::<fullmag_fdm_llg_checkpoint_info_v3>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v3, execution_identity),
            8
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v3, cell_count),
            104
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v3, thermal_seed),
            160
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v3, rng_algorithm),
            168
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v3, fsal_valid),
            216
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_llg_checkpoint_info_v3,
                fsal_accepted_state_revision
            ),
            248
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v3, fsal_integrator_identity),
            312
        );
    }

    #[test]
    fn llg_checkpoint_info_v4_binds_the_workspace_dependency_layout() {
        assert_eq!(FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V4, 4);
        assert_eq!(FULLMAG_FDM_WORKSPACE_DEPENDENCY_IDENTITY_ABI_V1, 1);
        assert_eq!(
            size_of::<fullmag_fdm_workspace_dependency_identity_v1>(),
            200
        );
        assert_eq!(
            align_of::<fullmag_fdm_workspace_dependency_identity_v1>(),
            8
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_workspace_dependency_identity_v1,
                mask_topology_sha256
            ),
            72
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_workspace_dependency_identity_v1,
                dependency_sha256
            ),
            168
        );
        assert_eq!(size_of::<fullmag_fdm_llg_checkpoint_info_v4>(), 520);
        assert_eq!(align_of::<fullmag_fdm_llg_checkpoint_info_v4>(), 8);
        assert_eq!(
            offset_of!(
                fullmag_fdm_llg_checkpoint_info_v4,
                workspace_dependency_identity
            ),
            96
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v4, array_mask),
            296
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v4, cell_count),
            304
        );
        assert_eq!(
            offset_of!(fullmag_fdm_llg_checkpoint_info_v4, fsal_integrator_identity),
            512
        );
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_workspace_dependency_identity_v1,
        ) -> i32 = fullmag_fdm_backend_get_workspace_dependency_identity_v1;
        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend, *mut u64) -> i32 =
            fullmag_fdm_backend_llg_checkpoint_query_size_v4;
    }

    #[test]
    fn frozen_spins_v1_is_an_append_only_nullable_plan_extension() {
        assert_eq!(FULLMAG_FDM_FROZEN_SPINS_ABI_V1, 1);
        assert_eq!(FULLMAG_FDM_CAPABILITY_FROZEN_SPINS_V1, 1_u64 << 0);
        assert!(
            offset_of!(fullmag_fdm_plan_desc, frozen_mask)
                > offset_of!(fullmag_fdm_plan_desc, stats_stride)
        );
        assert!(
            offset_of!(fullmag_fdm_plan_desc, frozen_reference_xyz)
                > offset_of!(fullmag_fdm_plan_desc, frozen_mask_len)
        );
        assert!(
            offset_of!(fullmag_fdm_plan_desc, frozen_reference_len)
                > offset_of!(fullmag_fdm_plan_desc, frozen_reference_xyz)
        );
    }

    #[test]
    fn multilayer_layer_scalars_v1_has_frozen_layout_and_ffi_symbol() {
        assert_eq!(size_of::<fullmag_fdm_multilayer_layer_scalars_v1>(), 128);
        assert_eq!(align_of::<fullmag_fdm_multilayer_layer_scalars_v1>(), 8);
        assert_eq!(offset_of!(fullmag_fdm_multilayer_layer_scalars_v1, e_ex), 0);
        assert_eq!(
            offset_of!(fullmag_fdm_multilayer_layer_scalars_v1, e_total),
            48
        );
        assert_eq!(offset_of!(fullmag_fdm_multilayer_layer_scalars_v1, mx), 56);
        assert_eq!(
            offset_of!(fullmag_fdm_multilayer_layer_scalars_v1, max_torque_apm),
            88
        );
        assert_eq!(
            offset_of!(fullmag_fdm_multilayer_layer_scalars_v1, active_cell_count),
            120
        );
        let _snapshot: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_fdm_multilayer_layer_scalars_v1,
            u32,
        ) -> i32 = fullmag_fdm_multilayer_snapshot_scalars_v1;
        let _with_mel: unsafe extern "C" fn(
            *mut fullmag_fdm_backend, *mut fullmag_fdm_multilayer_layer_scalars_v1, u32, *mut f64,
        ) -> i32 = fullmag_fdm_multilayer_snapshot_scalars_v2;
    }

    #[test]
    fn hysteresis_stage_config_v1_layout_is_explicitly_packed() {
        assert_eq!(FULLMAG_FDM_HYSTERESIS_STAGE_CONFIG_V1_ABI_VERSION, 1);
        assert_eq!(align_of::<fullmag_fdm_hysteresis_stage_config_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_hysteresis_stage_config_v1, abi_version),
            0
        );
        assert_eq!(
            offset_of!(fullmag_fdm_hysteresis_stage_config_v1, struct_size),
            4
        );
        assert_eq!(
            offset_of!(fullmag_fdm_hysteresis_stage_config_v1, has_external_field),
            8
        );
        assert_eq!(
            offset_of!(fullmag_fdm_hysteresis_stage_config_v1, disable_precession),
            12
        );
        assert_eq!(
            offset_of!(fullmag_fdm_hysteresis_stage_config_v1, has_time_policy),
            16
        );
        assert_eq!(
            offset_of!(fullmag_fdm_hysteresis_stage_config_v1, reserved0),
            20
        );
        assert_eq!(
            offset_of!(fullmag_fdm_hysteresis_stage_config_v1, external_field_am),
            24
        );
        assert_eq!(
            offset_of!(fullmag_fdm_hysteresis_stage_config_v1, dt_seconds),
            48
        );
        assert_eq!(
            offset_of!(fullmag_fdm_hysteresis_stage_config_v1, time_policy),
            56
        );
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_hysteresis_stage_config_v1,
        ) -> i32 = fullmag_fdm_backend_reconfigure_hysteresis_stage_v1;
        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend, f64) -> i32 =
            fullmag_fdm_backend_set_uniform_damping_v1;
        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend, *const f64, u32) -> i32 =
            fullmag_fdm_backend_set_multilayer_layer_damping_v1;
    }

    #[test]
    fn mtj_multilayer_abi_v1_layouts_match_c() {
        assert_eq!(FULLMAG_MTJ_ABI_V1, 1);
        assert_eq!(FULLMAG_FDM_MTJ_ABI_V1, 1);
        assert_eq!(FULLMAG_MTJ_STRUCT_VERSION_V1, 1);
        assert_eq!(size_of::<fullmag_abi_prefix_v1>(), 32);
        assert_eq!(align_of::<fullmag_abi_prefix_v1>(), 8);
        assert_eq!(size_of::<fullmag_mtj_interlayer_exchange_desc_v1>(), 88);
        assert_eq!(size_of::<fullmag_mtj_exchange_bias_desc_v1>(), 120);
        assert_eq!(size_of::<fullmag_mtj_interfacial_anisotropy_desc_v1>(), 112);
        assert_eq!(size_of::<fullmag_mtj_tunnel_barrier_desc_v1>(), 184);
        assert_eq!(size_of::<fullmag_mtj_circuit_desc_v1>(), 144);
        assert_eq!(size_of::<fullmag_mtj_circuit_stage_state_v1>(), 152);
        assert_eq!(size_of::<fullmag_mtj_electrical_observables_v1>(), 128);
        assert_eq!(size_of::<fullmag_vortex_core_state_v1>(), 80);
        assert_eq!(size_of::<fullmag_fdm_mtj_iec_desc_v1>(), 96);
        assert_eq!(size_of::<fullmag_fdm_mtj_eb_desc_v1>(), 128);
        assert_eq!(size_of::<fullmag_fdm_mtj_ipma_desc_v1>(), 120);
        assert_eq!(offset_of!(fullmag_fdm_mtj_iec_desc_v1, lower_layer_index), 88);
        assert_eq!(offset_of!(fullmag_fdm_mtj_iec_desc_v1, upper_layer_index), 92);
        assert_eq!(offset_of!(fullmag_fdm_mtj_eb_desc_v1, target_layer_index), 120);
        assert_eq!(offset_of!(fullmag_fdm_mtj_ipma_desc_v1, target_layer_index), 112);
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_mtj_iec_desc_v1,
            u32,
            *const fullmag_fdm_mtj_eb_desc_v1,
            u32,
            *const fullmag_fdm_mtj_ipma_desc_v1,
            u32,
        ) -> i32 = fullmag_fdm_backend_set_multilayer_mtj_v1;
    }

    #[test]
    fn mtj_m12_transport_circuit_abi_v1_layouts_match_c() {
        assert_eq!(FULLMAG_FDM_ERR_MTJ_BREAKDOWN, -7);
        assert_eq!(FULLMAG_FDM_ERR_MTJ_NUMERICAL, -8);
        assert_eq!(FULLMAG_FDM_CAPABILITY_MTJ_TRANSPORT_CIRCUIT_V1, 1_u64 << 2);

        assert_eq!(size_of::<fullmag_mtj_complex64_v1>(), 16);
        assert_eq!(align_of::<fullmag_mtj_complex64_v1>(), 8);
        assert_eq!(size_of::<fullmag_fdm_mtj_charge_layer_desc_v1>(), 88);
        assert_eq!(align_of::<fullmag_fdm_mtj_charge_layer_desc_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_charge_layer_desc_v1, dx_m),
            24
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_charge_layer_desc_v1, sigma_cell_spm),
            64
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_charge_layer_desc_v1, cell_count),
            80
        );

        assert_eq!(size_of::<fullmag_fdm_mtj_tunnel_barrier_desc_v1>(), 248);
        assert_eq!(align_of::<fullmag_fdm_mtj_tunnel_barrier_desc_v1>(), 8);
        assert_eq!(
            offset_of!(
                fullmag_fdm_mtj_tunnel_barrier_desc_v1,
                lower_charge_layer_index
            ),
            184
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_tunnel_barrier_desc_v1, lower_cell_ids),
            216
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_tunnel_barrier_desc_v1, barrier_thickness_m),
            240
        );

        assert_eq!(size_of::<fullmag_fdm_mtj_vcma_binding_v1>(), 24);
        assert_eq!(align_of::<fullmag_fdm_mtj_vcma_binding_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_vcma_binding_v1, ipma_to_barrier_face_map),
            16
        );

        assert_eq!(size_of::<fullmag_fdm_mtj_oersted_kernel_pair_v1>(), 64);
        assert_eq!(align_of::<fullmag_fdm_mtj_oersted_kernel_pair_v1>(), 8);
        assert_eq!(offset_of!(fullmag_fdm_mtj_oersted_kernel_pair_v1, dst_iz), 8);
        assert_eq!(offset_of!(fullmag_fdm_mtj_oersted_kernel_pair_v1, gx), 32);
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_oersted_kernel_pair_v1, kernel_len),
            56
        );

        assert_eq!(size_of::<fullmag_fdm_mtj_transport_stack_desc_v1>(), 168);
        assert_eq!(align_of::<fullmag_fdm_mtj_transport_stack_desc_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_transport_stack_desc_v1, charge_layers),
            32
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_transport_stack_desc_v1, barriers),
            48
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_mtj_transport_stack_desc_v1,
                bottom_terminal_cells
            ),
            80
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_transport_stack_desc_v1, cg_rel_tol),
            112
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_transport_stack_desc_v1, oersted_kernels),
            144
        );
        assert_eq!(
            offset_of!(
                fullmag_fdm_mtj_transport_stack_desc_v1,
                field_line_basis_xyz_per_mag_layer
            ),
            152
        );

        assert_eq!(size_of::<fullmag_fdm_mtj_circuit_attach_desc_v1>(), 240);
        assert_eq!(align_of::<fullmag_fdm_mtj_circuit_attach_desc_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_circuit_attach_desc_v1, tunnel_barrier_index),
            144
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_circuit_attach_desc_v1, newton_tol_v),
            160
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_circuit_attach_desc_v1, dc_envelope_program),
            184
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_circuit_attach_desc_v1, initial_state),
            216
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_circuit_attach_desc_v1, fl_ext_current_a),
            224
        );
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_circuit_attach_desc_v1, v_dc_baseline_v),
            232
        );

        assert_eq!(size_of::<fullmag_fdm_mtj_breakdown_info_v1>(), 88);
        assert_eq!(align_of::<fullmag_fdm_mtj_breakdown_info_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_breakdown_info_v1, triggered),
            32
        );
        assert_eq!(offset_of!(fullmag_fdm_mtj_breakdown_info_v1, time_s), 56);
        assert_eq!(
            offset_of!(fullmag_fdm_mtj_breakdown_info_v1, breakdown_ratio),
            80
        );

        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_mtj_transport_stack_desc_v1,
        ) -> i32 = fullmag_fdm_backend_set_multilayer_mtj_transport_v1;
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_mtj_circuit_attach_desc_v1,
        ) -> i32 = fullmag_fdm_backend_set_multilayer_mtj_circuit_v1;
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_mtj_circuit_attach_desc_v1,
            *const f64,
            i32,
            i32,
        ) -> i32 = fullmag_fdm_backend_reconfigure_multilayer_mtj_circuit_v1;
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_mtj_circuit_stage_state_v1,
            *mut fullmag_mtj_electrical_observables_v1,
            *mut fullmag_fdm_mtj_breakdown_info_v1,
        ) -> i32 = fullmag_fdm_backend_get_multilayer_mtj_electrical_v1;
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_mtj_circuit_stage_state_v1,
        ) -> i32 = fullmag_fdm_backend_set_multilayer_mtj_circuit_state_v1;
        assert_eq!(size_of::<fullmag_mtj_vortex_tracker_config_v1>(), 88);
        assert_eq!(align_of::<fullmag_mtj_vortex_tracker_config_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_mtj_vortex_tracker_config_v1, target_layer_index),
            32
        );
        assert_eq!(
            offset_of!(fullmag_mtj_vortex_tracker_config_v1, enabled),
            36
        );
        assert_eq!(
            offset_of!(fullmag_mtj_vortex_tracker_config_v1, min_abs_mz),
            40
        );
        assert_eq!(
            offset_of!(fullmag_mtj_vortex_tracker_config_v1, weight_power),
            48
        );
        assert_eq!(
            offset_of!(fullmag_mtj_vortex_tracker_config_v1, chirality_r_in_m),
            56
        );
        assert_eq!(
            offset_of!(
                fullmag_mtj_vortex_tracker_config_v1,
                local_energy_aperture_m
            ),
            64
        );
        assert_eq!(
            offset_of!(fullmag_mtj_vortex_tracker_config_v1, origin_x_m),
            72
        );
        assert_eq!(
            offset_of!(fullmag_mtj_vortex_tracker_config_v1, origin_y_m),
            80
        );
        assert_eq!(FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED, 1);

        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_mtj_vortex_tracker_config_v1,
        ) -> i32 = fullmag_fdm_backend_configure_mtj_observables_v1;
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *mut fullmag_mtj_electrical_observables_v1,
            *mut fullmag_vortex_core_state_v1,
        ) -> i32 = fullmag_fdm_backend_snapshot_mtj_observables_v1;

        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend, u32, *mut f64, u64) -> i32 =
            fullmag_fdm_backend_copy_layer_h_oersted_f64;
    }

    #[test]
    fn spatial_material_fields_abi_v1_layouts_match_c() {
        assert_eq!(FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1, 1_u64 << 6);
        assert_eq!(FULLMAG_FDM_SPATIAL_MATERIAL_FIELDS_ABI_V1, 1);
        assert_eq!(FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1, 1);
        assert_eq!(size_of::<fullmag_fdm_spatial_material_fields_desc_v1>(), 32);
        assert_eq!(align_of::<fullmag_fdm_spatial_material_fields_desc_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_spatial_material_fields_desc_v1, anisotropy_axis_xyz),
            8
        );
        assert_eq!(
            offset_of!(fullmag_fdm_spatial_material_fields_desc_v1, anisotropy_axis_len),
            16
        );
        assert_eq!(size_of::<fullmag_fdm_layer_spatial_material_v1>(), 88);
        assert_eq!(align_of::<fullmag_fdm_layer_spatial_material_v1>(), 8);
        assert_eq!(offset_of!(fullmag_fdm_layer_spatial_material_v1, cell_count), 8);
        assert_eq!(offset_of!(fullmag_fdm_layer_spatial_material_v1, ms_field), 16);
        assert_eq!(offset_of!(fullmag_fdm_layer_spatial_material_v1, ku1_field), 40);
        assert_eq!(
            offset_of!(fullmag_fdm_layer_spatial_material_v1, anisotropy_axis_xyz),
            56
        );
        assert_eq!(
            offset_of!(fullmag_fdm_layer_spatial_material_v1, exchange_face_z_plus),
            80
        );
        assert_eq!(
            size_of::<fullmag_fdm_multilayer_spatial_material_fields_desc_v1>(),
            24
        );
        assert_eq!(
            align_of::<fullmag_fdm_multilayer_spatial_material_fields_desc_v1>(),
            8
        );
        assert_eq!(
            offset_of!(fullmag_fdm_multilayer_spatial_material_fields_desc_v1, layers),
            8
        );
        assert_eq!(
            offset_of!(fullmag_fdm_multilayer_spatial_material_fields_desc_v1, entry_count),
            16
        );
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_spatial_material_fields_desc_v1,
        ) -> i32 = fullmag_fdm_backend_set_spatial_material_fields_v1;
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_multilayer_spatial_material_fields_desc_v1,
        ) -> i32 = fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1;
    }

    #[test]
    fn curvilinear_dmi_abi_v1_layouts_match_c() {
        assert_eq!(FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1, 1_u64 << 7);
        assert_eq!(FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1, 1);
        assert_eq!(FULLMAG_FDM_MULTILAYER_CURVILINEAR_DMI_ABI_V1, 1);
        assert_eq!(size_of::<fullmag_fdm_curvilinear_dmi_desc_v1>(), 56);
        assert_eq!(align_of::<fullmag_fdm_curvilinear_dmi_desc_v1>(), 8);
        assert_eq!(offset_of!(fullmag_fdm_curvilinear_dmi_desc_v1, uniform_normal_xyz), 16);
        assert_eq!(offset_of!(fullmag_fdm_curvilinear_dmi_desc_v1, dmi_vector_xyz), 40);
        assert_eq!(offset_of!(fullmag_fdm_curvilinear_dmi_desc_v1, dmi_vector_len), 48);
        assert_eq!(size_of::<fullmag_fdm_layer_curvilinear_dmi_v1>(), 56);
        assert_eq!(align_of::<fullmag_fdm_layer_curvilinear_dmi_v1>(), 8);
        assert_eq!(offset_of!(fullmag_fdm_layer_curvilinear_dmi_v1, uniform_normal_xyz), 16);
        assert_eq!(offset_of!(fullmag_fdm_layer_curvilinear_dmi_v1, dmi_vector_xyz), 40);
        assert_eq!(size_of::<fullmag_fdm_multilayer_curvilinear_dmi_desc_v1>(), 24);
        assert_eq!(align_of::<fullmag_fdm_multilayer_curvilinear_dmi_desc_v1>(), 8);
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_curvilinear_dmi_desc_v1,
        ) -> i32 = fullmag_fdm_backend_set_curvilinear_dmi_v1;
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_multilayer_curvilinear_dmi_desc_v1,
        ) -> i32 = fullmag_fdm_backend_set_multilayer_curvilinear_dmi_v1;
    }

    #[test]
    fn multilayer_thermal_abi_v1_layout_matches_c() {
        assert_eq!(FULLMAG_FDM_MULTILAYER_THERMAL_ABI_V1, 1);
        assert_eq!(size_of::<fullmag_fdm_multilayer_thermal_desc_v1>(), 32);
        assert_eq!(align_of::<fullmag_fdm_multilayer_thermal_desc_v1>(), 8);
        assert_eq!(
            offset_of!(fullmag_fdm_multilayer_thermal_desc_v1, temperature),
            8
        );
        assert_eq!(
            offset_of!(fullmag_fdm_multilayer_thermal_desc_v1, thermal_seed),
            16
        );
        assert_eq!(
            offset_of!(fullmag_fdm_multilayer_thermal_desc_v1, flags),
            24
        );
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_multilayer_thermal_desc_v1,
        ) -> i32 = fullmag_fdm_backend_set_multilayer_thermal_v1;
    }

    #[test]
    fn vdw_thermo_llb_abi_v1_layout_matches_c() {
        assert_eq!(FULLMAG_FDM_CAPABILITY_VDW_THERMO_LLB_V1, 1_u64 << 8);
        assert_eq!(FULLMAG_FDM_VDW_THERMO_LLB_ABI_V1, 1);
        assert_eq!(size_of::<fullmag_fdm_vdw_thermo_llb_desc_v1>(), 184);
        assert_eq!(align_of::<fullmag_fdm_vdw_thermo_llb_desc_v1>(), 8);
        assert_eq!(offset_of!(fullmag_fdm_vdw_thermo_llb_desc_v1, exchange_stiffness_perp), 16);
        assert_eq!(offset_of!(fullmag_fdm_vdw_thermo_llb_desc_v1, exchange_normal_xyz), 24);
        assert_eq!(offset_of!(fullmag_fdm_vdw_thermo_llb_desc_v1, a_perp_field), 48);
        assert_eq!(offset_of!(fullmag_fdm_vdw_thermo_llb_desc_v1, exchange_normal_xyz_field), 64);
        assert_eq!(offset_of!(fullmag_fdm_vdw_thermo_llb_desc_v1, allow_zero_ms), 80);
        assert_eq!(offset_of!(fullmag_fdm_vdw_thermo_llb_desc_v1, enable_llb), 84);
        assert_eq!(offset_of!(fullmag_fdm_vdw_thermo_llb_desc_v1, llb_temperature_k), 88);
        assert_eq!(offset_of!(fullmag_fdm_vdw_thermo_llb_desc_v1, llb_thermal_seed), 144);
        assert_eq!(offset_of!(fullmag_fdm_vdw_thermo_llb_desc_v1, tc_field), 152);
        assert_eq!(offset_of!(fullmag_fdm_vdw_thermo_llb_desc_v1, ms_field_override), 168);
        let _: unsafe extern "C" fn(
            *mut fullmag_fdm_backend,
            *const fullmag_fdm_vdw_thermo_llb_desc_v1,
        ) -> i32 = fullmag_fdm_backend_set_vdw_thermo_llb_v1;
        let _: unsafe extern "C" fn(
            *const fullmag_fdm_plan_desc_v2,
            *const fullmag_fdm_vdw_thermo_llb_desc_v1,
            *mut *mut fullmag_fdm_backend,
        ) -> i32 = fullmag_fdm_backend_create_v3_checked;
    }

    #[test]
    fn hysteresis_supervisor_abi_v1_signatures_match_c() {
        assert_eq!(FULLMAG_FDM_SUPERVISOR_MAX_RING_SLOTS, 5);
        assert_eq!(FULLMAG_FDM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE, 1);
        assert_eq!(FULLMAG_FDM_SUPERVISOR_PERTURB_LOW_K_PERIODIC, 2);
        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend, u32) -> i32 =
            fullmag_fdm_backend_supervisor_alloc_ring_v1;
        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend, u32) -> i32 =
            fullmag_fdm_backend_supervisor_save_slot_v1;
        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend, u32) -> i32 =
            fullmag_fdm_backend_supervisor_restore_slot_v1;
        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend, f64, u32, u64) -> i32 =
            fullmag_fdm_backend_supervisor_perturb_v1;
        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend) -> i32 =
            fullmag_fdm_backend_supervisor_prepare_thermal_v1;
        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend, f64, u64) -> i32 =
            fullmag_fdm_backend_set_thermal_v1;
        let _: unsafe extern "C" fn(*mut fullmag_fdm_backend, fullmag_fdm_integrator) -> i32 =
            fullmag_fdm_backend_set_integrator_v1;
    }
}
