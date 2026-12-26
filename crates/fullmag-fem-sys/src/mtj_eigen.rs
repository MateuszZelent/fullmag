//! Raw FFI declarations for MTJ shared-domain modal eigensolver extensions.
//!
//! Matches `native/include/fullmag_fem_mtj_eigen.h` 1:1.

use std::os::raw::c_char;

use crate::{FullmagAbiPrefixV1, FullmagFemModalSharedDomainPayload};

pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE: u32 = 1 << 5;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS: u32 = 1 << 6;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY: u32 = 1 << 7;
pub const FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT: u32 = 1 << 8;

pub const FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS: u32 =
    FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE
        | FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS
        | FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY
        | FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT;

pub const FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA: &str =
    "fullmag_fem_modal_mtj_extension.v1";

pub const FULLMAG_FEM_MODAL_MTJ_FLAG_NONE: u32 = 0;
pub const FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE: u32 = 1 << 0;
pub const FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_DL_STT: u32 = 1 << 1;
pub const FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT: u32 = 1 << 2;
pub const FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_GILBERT_DAMPING: u32 = 1 << 3;
pub const FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN: u32 = 1 << 4;
pub const FULLMAG_FEM_MODAL_MTJ_FLAG_REQUIRE_CUDSS_GENERAL: u32 = 1 << 5;
pub const FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS: u32 = 1 << 6;
pub const FULLMAG_FEM_MODAL_MTJ_FLAG_IEC_QUADRATURE: u32 = 1 << 7;
pub const FULLMAG_FEM_MODAL_MTJ_IEC_QUADRATURE_COUNT: usize = 6;

pub const FULLMAG_FEM_MODAL_MTJ_EXECUTION_AUTO: i32 = 0;
pub const FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU: i32 = 1;
pub const FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU: i32 = 2;

pub const FULLMAG_FEM_CUDSS_MTYPE_NONE: u32 = 0;
pub const FULLMAG_FEM_CUDSS_MTYPE_GENERAL: u32 = 1;
pub const FULLMAG_FEM_CUDSS_MTYPE_HERMITIAN: u32 = 2;
pub const FULLMAG_FEM_CUDSS_MTYPE_SYMMETRIC: u32 = 3;
pub const FULLMAG_FEM_CUDSS_MTYPE_HPD: u32 = 4;
pub const FULLMAG_FEM_CUDSS_MTYPE_SPD: u32 = 5;

pub const FULLMAG_FEM_CUDSS_MVIEW_NONE: u32 = 0;
pub const FULLMAG_FEM_CUDSS_MVIEW_FULL: u32 = 1;
pub const FULLMAG_FEM_CUDSS_MVIEW_LOWER: u32 = 2;
pub const FULLMAG_FEM_CUDSS_MVIEW_UPPER: u32 = 3;

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalDg0MaterialFieldV1 {
    pub prefix: FullmagAbiPrefixV1,
    pub element_count: u64,
    pub ms_per_element_a_per_m: *const f64,
    pub a_ex_per_element_j_per_m: *const f64,
}

impl Default for FullmagFemModalDg0MaterialFieldV1 {
    fn default() -> Self {
        Self {
            prefix: FullmagAbiPrefixV1::new(std::mem::size_of::<Self>(), 0),
            element_count: 0,
            ms_per_element_a_per_m: std::ptr::null(),
            a_ex_per_element_j_per_m: std::ptr::null(),
        }
    }
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, Default)]
pub struct FullmagFemModalRkkyFacetPairV1 {
    pub minus_nodes: [u32; 3],
    pub plus_nodes: [u32; 3],
    pub area_m2: f64,
    pub j1_j_per_m2: f64,
    pub j2_j_per_m2: f64,
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, Default)]
pub struct FullmagFemModalExchangeBiasFacetV1 {
    pub nodes: [u32; 3],
    pub reserved0: u32,
    pub area_m2: f64,
    pub j_eb_j_per_m2: f64,
    pub k_rot_j_per_m2: f64,
    pub u_eb_xyz: [f64; 3],
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, Default)]
pub struct FullmagFemModalIpmaVcmaFacetV1 {
    pub nodes: [u32; 3],
    pub reserved0: u32,
    pub area_m2: f64,
    pub ks0_j_per_m2: f64,
    pub xi_vcma_j_per_v_m: f64,
    pub delta_phi0_v: f64,
    pub t_barrier_m: f64,
    pub n_hat_xyz: [f64; 3],
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, Default)]
pub struct FullmagFemModalSttFacetPairV1 {
    pub fl_nodes: [u32; 3],
    pub rl_nodes: [u32; 3],
    pub fl_active: u32,
    pub rl_active: u32,
    pub fl_receives_torque: u32,
    pub rl_receives_torque: u32,
    pub area_m2: f64,
    pub tau_fl_j_per_m2: f64,
    pub tau_dl_j_per_m2: f64,
    pub dtau_fl_dc0_j_per_m2: f64,
    pub dtau_dl_dc0_j_per_m2: f64,
    pub fl_equilibrium_m0_xyz: [f64; 3],
    pub rl_equilibrium_m0_xyz: [f64; 3],
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalMtjExtensionV1 {
    pub prefix: FullmagAbiPrefixV1,
    pub mtj_flags: u32,
    pub reserved0: u32,
    pub schema_version: *const c_char,
    pub mtj_extension_digest: *const c_char,
    pub dg0_materials: *const FullmagFemModalDg0MaterialFieldV1,
    pub volume_only_h_eff0_xyz: *const f64,
    pub volume_only_h_eff0_xyz_count: u64,
    pub rkky_facet_pairs: *const FullmagFemModalRkkyFacetPairV1,
    pub rkky_facet_pair_count: u64,
    pub exchange_bias_facets: *const FullmagFemModalExchangeBiasFacetV1,
    pub exchange_bias_facet_count: u64,
    pub ipma_vcma_facets: *const FullmagFemModalIpmaVcmaFacetV1,
    pub ipma_vcma_facet_count: u64,
    pub stt_facet_pairs: *const FullmagFemModalSttFacetPairV1,
    pub stt_facet_pair_count: u64,
}

impl Default for FullmagFemModalMtjExtensionV1 {
    fn default() -> Self {
        Self {
            prefix: FullmagAbiPrefixV1::new(std::mem::size_of::<Self>(), 0),
            mtj_flags: FULLMAG_FEM_MODAL_MTJ_FLAG_NONE,
            reserved0: 0,
            schema_version: std::ptr::null(),
            mtj_extension_digest: std::ptr::null(),
            dg0_materials: std::ptr::null(),
            volume_only_h_eff0_xyz: std::ptr::null(),
            volume_only_h_eff0_xyz_count: 0,
            rkky_facet_pairs: std::ptr::null(),
            rkky_facet_pair_count: 0,
            exchange_bias_facets: std::ptr::null(),
            exchange_bias_facet_count: 0,
            ipma_vcma_facets: std::ptr::null(),
            ipma_vcma_facet_count: 0,
            stt_facet_pairs: std::ptr::null(),
            stt_facet_pair_count: 0,
        }
    }
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalMtjSolveRequestV1 {
    pub prefix: FullmagAbiPrefixV1,
    pub shared_domain_payload: *const FullmagFemModalSharedDomainPayload,
    pub mtj_extension: *const FullmagFemModalMtjExtensionV1,
    pub target_kind: *const c_char,
    pub target_frequency_hz: f64,
    pub frequency_min_hz: f64,
    pub frequency_max_hz: f64,
    pub residual_tolerance: f64,
    pub requested_mode_count: u32,
    pub max_outer_iterations: i32,
    pub max_linear_iterations: i32,
    pub execution_target: i32,
    pub include_gilbert_damping: i32,
    pub export_eigenvectors: i32,
    pub alpha_uniform: f64,
    pub gamma0_m_per_a_s: f64,
    pub mu0_t_m_a: f64,
}

impl Default for FullmagFemModalMtjSolveRequestV1 {
    fn default() -> Self {
        Self {
            prefix: FullmagAbiPrefixV1::new(std::mem::size_of::<Self>(), 0),
            shared_domain_payload: std::ptr::null(),
            mtj_extension: std::ptr::null(),
            target_kind: std::ptr::null(),
            target_frequency_hz: 0.0,
            frequency_min_hz: 0.0,
            frequency_max_hz: 0.0,
            residual_tolerance: 1.0e-10,
            requested_mode_count: 1,
            max_outer_iterations: 256,
            max_linear_iterations: 512,
            execution_target: 0,
            include_gilbert_damping: 0,
            export_eigenvectors: 1,
            alpha_uniform: 0.0,
            gamma0_m_per_a_s: 2.211e5,
            mu0_t_m_a: 4.0 * std::f64::consts::PI * 1.0e-7,
        }
    }
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct FullmagFemModalMtjSolveResultV1 {
    pub prefix: FullmagAbiPrefixV1,
    pub status: i32,
    pub accepted_mode_count: u32,
    pub is_non_hermitian: u32,
    pub used_cudss_mtype_general: u32,
    pub used_cudss_mtype_hermitian: u32,
    pub cpu_fallback_used: u32,
    pub cudss_matrix_type_code: u32,
    pub cudss_matrix_view_code: u32,
    pub q_dof_count: u64,
    pub phi_dof_count: u64,
    pub relative_residual: f64,
    pub magnetic_block_backward_error: f64,
    pub poisson_block_backward_error: f64,
    pub slepc_reported_backward_error: f64,
    pub eigenvalue_real_per_s: *mut f64,
    pub eigenvalue_imag_rad_per_s: *mut f64,
    pub omega_rad_s: *mut f64,
    pub frequency_hz: *mut f64,
    pub decay_rate_per_s: *mut f64,
    pub mode_relative_residuals: *mut f64,
    pub mode_q_real_imag: *mut f64,
    pub mode_q_real_imag_len: u64,
    pub error_message: [c_char; 256],
    pub stop_reason: [c_char; 96],
    pub solver_adapter: [c_char; 64],
    pub diagnostics_json: [c_char; 8192],
}

impl Default for FullmagFemModalMtjSolveResultV1 {
    fn default() -> Self {
        Self {
            prefix: FullmagAbiPrefixV1::new(std::mem::size_of::<Self>(), 0),
            status: 0,
            accepted_mode_count: 0,
            is_non_hermitian: 0,
            used_cudss_mtype_general: 0,
            used_cudss_mtype_hermitian: 0,
            cpu_fallback_used: 0,
            cudss_matrix_type_code: FULLMAG_FEM_CUDSS_MTYPE_NONE,
            cudss_matrix_view_code: FULLMAG_FEM_CUDSS_MVIEW_NONE,
            q_dof_count: 0,
            phi_dof_count: 0,
            relative_residual: 0.0,
            magnetic_block_backward_error: 0.0,
            poisson_block_backward_error: 0.0,
            slepc_reported_backward_error: 0.0,
            eigenvalue_real_per_s: std::ptr::null_mut(),
            eigenvalue_imag_rad_per_s: std::ptr::null_mut(),
            omega_rad_s: std::ptr::null_mut(),
            frequency_hz: std::ptr::null_mut(),
            decay_rate_per_s: std::ptr::null_mut(),
            mode_relative_residuals: std::ptr::null_mut(),
            mode_q_real_imag: std::ptr::null_mut(),
            mode_q_real_imag_len: 0,
            error_message: [0; 256],
            stop_reason: [0; 96],
            solver_adapter: [0; 64],
            diagnostics_json: [0; 8192],
        }
    }
}

const _: () = {
    assert!(std::mem::size_of::<FullmagFemModalDg0MaterialFieldV1>() == 56);
    assert!(std::mem::size_of::<FullmagFemModalRkkyFacetPairV1>() == 48);
    assert!(std::mem::size_of::<FullmagFemModalExchangeBiasFacetV1>() == 64);
    assert!(std::mem::size_of::<FullmagFemModalIpmaVcmaFacetV1>() == 80);
    assert!(std::mem::size_of::<FullmagFemModalSttFacetPairV1>() == 128);
    assert!(std::mem::size_of::<FullmagFemModalMtjExtensionV1>() == 144);
    assert!(std::mem::size_of::<FullmagFemModalMtjSolveRequestV1>() == 136);
    assert!(std::mem::size_of::<FullmagFemModalMtjSolveResultV1>() == 8784);
};

extern "C" {
    pub fn fullmag_fem_modal_mtj_extension_v1_validate(
        extension: *const FullmagFemModalMtjExtensionV1,
        term_presence_mask: u32,
        node_count: u64,
        element_count: u64,
        out_error_message: *mut c_char,
        out_error_message_capacity: u64,
    ) -> i32;

    pub fn fullmag_fem_modal_mtj_shared_domain_solve_v1(
        request: *const FullmagFemModalMtjSolveRequestV1,
        out_result: *mut FullmagFemModalMtjSolveResultV1,
    ) -> i32;

    pub fn fullmag_fem_modal_mtj_result_v1_destroy(
        result: *mut FullmagFemModalMtjSolveResultV1,
    );
}
