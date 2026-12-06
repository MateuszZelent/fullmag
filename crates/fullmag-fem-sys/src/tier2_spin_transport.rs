use std::os::raw::{c_char, c_int};

use crate::{fullmag_fem_backend, FullmagAbiPrefixV1};

pub const FULLMAG_FEM_TIER2_SPIN_ABI_VERSION: u32 = 1;

pub const FULLMAG_FEM_TIER2_FEAT_BROKEN_H1_MORTAR: u64 = 1 << 0;
pub const FULLMAG_FEM_TIER2_FEAT_SML_RESERVOIR: u64 = 1 << 1;
pub const FULLMAG_FEM_TIER2_FEAT_TUNNEL_BARRIER: u64 = 1 << 2;
pub const FULLMAG_FEM_TIER2_FEAT_STRICT_GPU: u64 = 1 << 3;
pub const FULLMAG_FEM_TIER2_KNOWN_FEATURES_V1: u64 = (1 << 4) - 1;

pub const FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE: u32 = 0;
pub const FULLMAG_FEM_TIER2_LANE_GPU_CUDSS_DOUBLE: u32 = 1;

pub const FULLMAG_FEM_TIER2_TUNNEL_NONE: u32 = 0;
pub const FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A: u32 = 1;
pub const FULLMAG_FEM_TIER2_TUNNEL_VOLUMETRIC_2B: u32 = 2;

pub const FULLMAG_FEM_TIER2_TUNNEL_SPIN_INSULATING: u32 = 0;
pub const FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED: u32 = 1;

pub const FULLMAG_FEM_TIER2_ELEMENT_MATERIAL_V1_SIZE: u32 = 96;
pub const FULLMAG_FEM_TIER2_MIXING_INTERFACE_DESC_V1_MIN_SIZE_V1: u32 = 144;
pub const FULLMAG_FEM_TIER2_TUNNEL_COUPLING_DESC_V1_MIN_SIZE_V1: u32 = 112;
pub const FULLMAG_FEM_TIER2_SPIN_CONFIG_V1_MIN_SIZE_V1: u32 = 136;
pub const FULLMAG_FEM_TIER2_INTERFACE_OBS_V1_SIZE: u32 = 224;
pub const FULLMAG_FEM_TIER2_SPIN_STATE_V1_MIN_SIZE_V1: u32 = 192;

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_tier2_element_material_v1 {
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
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_tier2_mixing_interface_desc_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub facet_count: u32,
    pub has_sml_reservoir: u32,
    pub is_torque_target_f: u32,
    pub reserved1: u32,
    pub minus_facet_nodes: *const u32,
    pub plus_facet_nodes: *const u32,
    pub normal_n_to_f: [f64; 3],
    pub g_up_spm2: f64,
    pub g_down_spm2: f64,
    pub g_r_spm2: f64,
    pub g_i_spm2: f64,
    pub sml_g_n_spm2: f64,
    pub sml_g_f_spm2: f64,
    pub sml_g_lattice_spm2: f64,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_tier2_tunnel_coupling_desc_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub mode: u32,
    pub facet_count: u32,
    pub barrier_element_count: u32,
    pub spin_coupling_mode: u32,
    pub minus_facet_nodes: *const u32,
    pub plus_facet_nodes: *const u32,
    pub barrier_element_indices: *const u32,
    pub barrier_element_to_facet: *const u32,
    pub g_p_spm2: f64,
    pub g_ap_spm2: f64,
    pub barrier_thickness_m: f64,
    pub polarization_t: f64,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_tier2_spin_config_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub execution_lane: u32,
    pub element_count: u32,
    pub mixing_interface_count: u32,
    pub charge_dirichlet_node_count: u32,
    pub spin_dirichlet_node_count: u32,
    pub apply_torque_in_rk: u32,
    pub element_materials: *const fullmag_fem_tier2_element_material_v1,
    pub mixing_interfaces: *const fullmag_fem_tier2_mixing_interface_desc_v1,
    pub tunnel_coupling: *const fullmag_fem_tier2_tunnel_coupling_desc_v1,
    pub charge_dirichlet_nodes: *const u32,
    pub charge_dirichlet_values_v: *const f64,
    pub spin_dirichlet_nodes: *const u32,
    pub spin_dirichlet_values_v: *const f64,
    pub gamma_e_rad_per_s_t: f64,
    pub linear_rel_tol: f64,
    pub linear_max_iters: u32,
    pub reserved_pad: u32,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone, Default)]
pub struct fullmag_fem_tier2_interface_obs_v1 {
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
    pub flux_balance_abs_error_a: f64,
    pub onsager_matrix_asymmetry: f64,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_tier2_spin_state_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub enabled: u32,
    pub last_converged: u32,
    pub last_linear_iterations: u32,
    pub resolved_on_gpu: u32,
    pub solve_count: u64,
    pub relative_residual: f64,
    pub max_onsager_asymmetry: f64,
    pub total_charge_current_a: f64,
    pub max_torque_per_s: f64,
    pub torque_balance_rel_error: f64,
    pub resolved_solver: [c_char; 96],
}

impl Default for fullmag_fem_tier2_spin_state_v1 {
    fn default() -> Self {
        Self {
            prefix: FullmagAbiPrefixV1::new(
                std::mem::size_of::<fullmag_fem_tier2_spin_state_v1>(),
                0,
            ),
            enabled: 0,
            last_converged: 0,
            last_linear_iterations: 0,
            resolved_on_gpu: 0,
            solve_count: 0,
            relative_residual: 0.0,
            max_onsager_asymmetry: 0.0,
            total_charge_current_a: 0.0,
            max_torque_per_s: 0.0,
            torque_balance_rel_error: 0.0,
            resolved_solver: [0; 96],
        }
    }
}

const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_tier2_element_material_v1>() == 96);
    assert!(std::mem::align_of::<fullmag_fem_tier2_element_material_v1>() == 8);
    assert!(std::mem::size_of::<fullmag_fem_tier2_mixing_interface_desc_v1>() == 144);
    assert!(std::mem::align_of::<fullmag_fem_tier2_mixing_interface_desc_v1>() == 8);
    assert!(std::mem::size_of::<fullmag_fem_tier2_tunnel_coupling_desc_v1>() == 112);
    assert!(std::mem::align_of::<fullmag_fem_tier2_tunnel_coupling_desc_v1>() == 8);
    assert!(std::mem::size_of::<fullmag_fem_tier2_spin_config_v1>() == 136);
    assert!(std::mem::align_of::<fullmag_fem_tier2_spin_config_v1>() == 8);
    assert!(std::mem::size_of::<fullmag_fem_tier2_interface_obs_v1>() == 224);
    assert!(std::mem::align_of::<fullmag_fem_tier2_interface_obs_v1>() == 8);
    assert!(std::mem::size_of::<fullmag_fem_tier2_spin_state_v1>() == 192);
    assert!(std::mem::align_of::<fullmag_fem_tier2_spin_state_v1>() == 8);
};

extern "C" {
    pub fn fullmag_fem_tier2_configure_spin_transport_v1(
        handle: *mut fullmag_fem_backend,
        config: *const fullmag_fem_tier2_spin_config_v1,
    ) -> c_int;

    pub fn fullmag_fem_tier2_evaluate_spin_transport_v1(
        handle: *mut fullmag_fem_backend,
        evaluation_time_s: f64,
        out_state: *mut fullmag_fem_tier2_spin_state_v1,
        out_interface_obs: *mut fullmag_fem_tier2_interface_obs_v1,
        interface_obs_cap: u32,
    ) -> c_int;

    pub fn fullmag_fem_tier2_query_spin_transport_state_v1(
        handle: *mut fullmag_fem_backend,
        out_state: *mut fullmag_fem_tier2_spin_state_v1,
        out_interface_obs: *mut fullmag_fem_tier2_interface_obs_v1,
        interface_obs_cap: u32,
    ) -> c_int;

    pub fn fullmag_fem_tier2_copy_fields_v1(
        handle: *mut fullmag_fem_backend,
        out_potential_v: *mut f64,
        potential_len: u64,
        out_mu_s_xyz: *mut f64,
        mu_s_len: u64,
        out_torque_xyz: *mut f64,
        torque_len: u64,
    ) -> c_int;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier2_spin_transport_abi_sizes_and_offsets_match_c_header() {
        assert_eq!(
            std::mem::size_of::<fullmag_fem_tier2_element_material_v1>(),
            96
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tier2_element_material_v1, is_magnetic),
            88
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_tier2_mixing_interface_desc_v1>(),
            144
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tier2_mixing_interface_desc_v1, minus_facet_nodes),
            48
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tier2_mixing_interface_desc_v1, sml_g_lattice_spm2),
            136
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_tier2_tunnel_coupling_desc_v1>(),
            112
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tier2_tunnel_coupling_desc_v1, minus_facet_nodes),
            48
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_tier2_spin_config_v1>(),
            136
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tier2_spin_config_v1, element_materials),
            56
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tier2_spin_config_v1, linear_rel_tol),
            120
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_tier2_interface_obs_v1>(),
            224
        );
        assert_eq!(
            std::mem::size_of::<fullmag_fem_tier2_spin_state_v1>(),
            192
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tier2_spin_state_v1, resolved_solver),
            96
        );
    }
}
