//! Raw FFI declarations for variable-`dz` multilayer FDM Tier-2 Valet-Fert
//! spin transport (`backends/fdm/include/mtj_tier2_abi_v1.h`).

#![allow(non_camel_case_types)]

use crate::{fullmag_abi_prefix_v1, fullmag_fdm_backend, FULLMAG_MTJ_KNOWN_FEATURES_V1};

pub const FULLMAG_FDM_MTJ_TIER2_ABI_V1: u32 = 1;
pub const FULLMAG_FDM_TIER2_FEAT_VALET_FERT: u64 = 1_u64 << 10;
pub const FULLMAG_FDM_TIER2_KNOWN_FEATURES_V1: u64 =
    FULLMAG_MTJ_KNOWN_FEATURES_V1 | FULLMAG_FDM_TIER2_FEAT_VALET_FERT;

pub const FULLMAG_FDM_TIER2_TUNNEL_SPIN_INSULATING: u32 = 0;
pub const FULLMAG_FDM_TIER2_TUNNEL_SPIN_POLARIZED: u32 = 1;

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_tier2_cell_material_v1 {
    pub sigma_spm: f64,
    pub sigma_parallel_spm: f64,
    pub sigma_perpendicular_spm: f64,
    pub sigma_ahe_spm: f64,
    pub sigma_s_spm: f64,
    pub polarization_p: f64,
    pub theta_sh: f64,
    pub inv_2_lambda_sf_sq: f64,
    pub inv_2_lambda_j_sq: f64,
    pub inv_2_lambda_phi_sq: f64,
    pub ms_apm: f64,
    pub is_magnetic: u32,
    pub is_torque_target: u32,
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_tier2_layer_desc_v1 {
    pub nx: u32,
    pub ny: u32,
    pub nz: u32,
    pub magnetic_layer_index: u32,
    pub dx_m: f64,
    pub dy_m: f64,
    pub dz_m: f64,
    pub origin_z_m: f64,
    pub cell_count: u64,
    pub active_mask: *const u8,
    pub cell_materials: *const fullmag_fdm_tier2_cell_material_v1,
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_tier2_transparent_iface_desc_v1 {
    pub minus_layer_index: u32,
    pub plus_layer_index: u32,
    pub axis: u32,
    pub pair_count: u32,
    pub minus_cell_ids: *const u32,
    pub plus_cell_ids: *const u32,
    pub face_areas_m2: *const f64,
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_tier2_mixing_iface_desc_v1 {
    pub normal_layer_index: u32,
    pub ferromagnet_layer_index: u32,
    pub pair_count: u32,
    pub has_sml_reservoir: u32,
    pub is_torque_target_f: u32,
    pub reserved0: u32,
    pub normal_n_to_f: [f64; 3],
    pub g_up_spm2: f64,
    pub g_down_spm2: f64,
    pub g_r_spm2: f64,
    pub g_i_spm2: f64,
    pub sml_g_n_spm2: f64,
    pub sml_g_f_spm2: f64,
    pub sml_g_lattice_spm2: f64,
    pub normal_cell_ids: *const u32,
    pub ferromagnet_cell_ids: *const u32,
    pub face_areas_m2: *const f64,
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_tier2_tunnel_iface_desc_v1 {
    pub minus_layer_index: u32,
    pub plus_layer_index: u32,
    pub pair_count: u32,
    pub spin_coupling_mode: u32,
    pub g_p_spm2: f64,
    pub g_ap_spm2: f64,
    pub polarization_t: f64,
    pub minus_cell_ids: *const u32,
    pub plus_cell_ids: *const u32,
    pub face_areas_m2: *const f64,
}

impl Default for fullmag_fdm_tier2_tunnel_iface_desc_v1 {
    fn default() -> Self {
        Self {
            minus_layer_index: 0,
            plus_layer_index: 0,
            pair_count: 0,
            spin_coupling_mode: 0,
            g_p_spm2: 0.0,
            g_ap_spm2: 0.0,
            polarization_t: 0.0,
            minus_cell_ids: std::ptr::null(),
            plus_cell_ids: std::ptr::null(),
            face_areas_m2: std::ptr::null(),
        }
    }
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_tier2_charge_dirichlet_face_v1 {
    pub layer_index: u32,
    pub cell_id: u32,
    pub axis: u32,
    pub positive_face: u32,
    pub face_area_m2: f64,
    pub half_thickness_m: f64,
    pub potential_v: f64,
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_tier2_spin_dirichlet_face_v1 {
    pub layer_index: u32,
    pub cell_id: u32,
    pub axis: u32,
    pub positive_face: u32,
    pub face_area_m2: f64,
    pub half_thickness_m: f64,
    pub spin_potential_v: [f64; 3],
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_tier2_transport_desc_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub layer_count: u32,
    pub transparent_iface_count: u32,
    pub mixing_iface_count: u32,
    pub tunnel_iface_count: u32,
    pub charge_dirichlet_count: u32,
    pub spin_dirichlet_count: u32,
    pub apply_torque_in_rk: u32,
    pub linear_max_iters: u32,
    pub gamma_e_rad_per_s_t: f64,
    pub linear_rel_tol: f64,
    pub layers: *const fullmag_fdm_tier2_layer_desc_v1,
    pub transparent_ifaces: *const fullmag_fdm_tier2_transparent_iface_desc_v1,
    pub mixing_ifaces: *const fullmag_fdm_tier2_mixing_iface_desc_v1,
    pub tunnel_ifaces: *const fullmag_fdm_tier2_tunnel_iface_desc_v1,
    pub charge_dirichlet_faces: *const fullmag_fdm_tier2_charge_dirichlet_face_v1,
    pub spin_dirichlet_faces: *const fullmag_fdm_tier2_spin_dirichlet_face_v1,
    pub envelope_program: *const f64,
    pub envelope_program_len: u64,
    pub reserved0: u64,
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_fdm_tier2_interface_obs_v1 {
    pub charge_current_a: f64,
    pub incoming_longitudinal_a: [f64; 3],
    pub backflow_longitudinal_a: [f64; 3],
    pub absorbed_transverse_a: [f64; 3],
    pub normal_to_reservoir_a: [f64; 3],
    pub ferromagnet_to_reservoir_a: [f64; 3],
    pub reservoir_to_lattice_a: [f64; 3],
    pub from_side_outgoing_a: [f64; 3],
    pub to_side_transmitted_a: [f64; 3],
    pub sml_surface_power_w: f64,
    pub onsager_matrix_asymmetry: f64,
    pub flux_balance_abs_error_a: f64,
}

#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_fdm_tier2_telemetry_v1 {
    pub prefix: fullmag_abi_prefix_v1,
    pub solve_count: u64,
    pub warm_step_h2d_bytes: u64,
    pub warm_step_d2h_bytes: u64,
    pub linear_iterations: u64,
    pub relative_residual: f64,
    pub max_onsager_asymmetry: f64,
    pub max_sml_flux_balance_err_a: f64,
    pub total_sml_power_w: f64,
    pub total_charge_current_a: f64,
    pub max_torque_per_s: f64,
    pub torque_balance_rel_error: f64,
}

impl Default for fullmag_fdm_tier2_telemetry_v1 {
    fn default() -> Self {
        Self {
            prefix: fullmag_abi_prefix_v1 {
                abi_version: 0,
                struct_version: 0,
                struct_size: 0,
                reserved_flags: 0,
                required_features: 0,
                reserved0: 0,
            },
            solve_count: 0,
            warm_step_h2d_bytes: 0,
            warm_step_d2h_bytes: 0,
            linear_iterations: 0,
            relative_residual: 0.0,
            max_onsager_asymmetry: 0.0,
            max_sml_flux_balance_err_a: 0.0,
            total_sml_power_w: 0.0,
            total_charge_current_a: 0.0,
            max_torque_per_s: 0.0,
            torque_balance_rel_error: 0.0,
        }
    }
}

extern "C" {
    pub fn fullmag_fdm_backend_set_multilayer_tier2_transport_v1(
        handle: *mut fullmag_fdm_backend,
        desc: *const fullmag_fdm_tier2_transport_desc_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_evaluate_multilayer_tier2_transport_v1(
        handle: *mut fullmag_fdm_backend,
        evaluation_time_s: f64,
        out_potential_v: *mut f64,
        potential_len: u64,
        out_mu_s_xyz: *mut f64,
        mu_s_len: u64,
        out_torque_g_xyz: *mut f64,
        torque_len: u64,
        out_iface_obs: *mut fullmag_fdm_tier2_interface_obs_v1,
        iface_obs_len: u64,
        out_telemetry: *mut fullmag_fdm_tier2_telemetry_v1,
    ) -> i32;

    pub fn fullmag_fdm_backend_get_multilayer_tier2_telemetry_v1(
        handle: *mut fullmag_fdm_backend,
        out_iface_obs: *mut fullmag_fdm_tier2_interface_obs_v1,
        iface_obs_len: u64,
        out_telemetry: *mut fullmag_fdm_tier2_telemetry_v1,
    ) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn tier2_abi_v1_layouts_match_c11_header() {
        assert_eq!(size_of::<fullmag_fdm_tier2_cell_material_v1>(), 96);
        assert_eq!(align_of::<fullmag_fdm_tier2_cell_material_v1>(), 8);
        assert_eq!(size_of::<fullmag_fdm_tier2_layer_desc_v1>(), 72);
        assert_eq!(align_of::<fullmag_fdm_tier2_layer_desc_v1>(), 8);
        assert_eq!(size_of::<fullmag_fdm_tier2_transparent_iface_desc_v1>(), 40);
        assert_eq!(size_of::<fullmag_fdm_tier2_mixing_iface_desc_v1>(), 128);
        assert_eq!(size_of::<fullmag_fdm_tier2_tunnel_iface_desc_v1>(), 64);
        assert_eq!(size_of::<fullmag_fdm_tier2_charge_dirichlet_face_v1>(), 40);
        assert_eq!(size_of::<fullmag_fdm_tier2_spin_dirichlet_face_v1>(), 56);
        assert_eq!(size_of::<fullmag_fdm_tier2_transport_desc_v1>(), 152);
        assert_eq!(
            offset_of!(fullmag_fdm_tier2_transport_desc_v1, gamma_e_rad_per_s_t),
            64
        );
        assert_eq!(offset_of!(fullmag_fdm_tier2_transport_desc_v1, layers), 80);
        assert_eq!(
            offset_of!(fullmag_fdm_tier2_transport_desc_v1, envelope_program_len),
            136
        );
        assert_eq!(size_of::<fullmag_fdm_tier2_interface_obs_v1>(), 224);
        assert_eq!(size_of::<fullmag_fdm_tier2_telemetry_v1>(), 120);
        assert_eq!(offset_of!(fullmag_fdm_tier2_telemetry_v1, solve_count), 32);
        assert_eq!(offset_of!(fullmag_fdm_tier2_telemetry_v1, relative_residual), 64);
    }
}
