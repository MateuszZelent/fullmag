use std::os::raw::{c_char, c_int};

use crate::{fullmag_fem_backend, fullmag_fem_mesh_desc, FullmagAbiPrefixV1};

pub const FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN: u32 = 0;
pub const FULLMAG_MTJ_BARRIER_VOLUMETRIC_SIGMA: u32 = 1;

pub const FULLMAG_MTJ_REFRESH_PER_RK_STAGE: u32 = 0;
pub const FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR: u32 = 1;
pub const FULLMAG_MTJ_REFRESH_MAG_THRESHOLD: u32 = 2;

pub const FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE: u32 = 0;
pub const FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD: u32 = 1;

pub const FULLMAG_MTJ_TUNNEL_BARRIER_DESC_V1_MIN_SIZE_V1: u32 = 184;
pub const FULLMAG_FEM_TUNNEL_ROBIN_PROBLEM_V1_MIN_SIZE_V1: u32 = 176;
pub const FULLMAG_FEM_TUNNEL_ROBIN_RESULT_V1_MIN_SIZE_V1: u32 = 176;
pub const FULLMAG_FEM_MTJ_TUNNEL_TRANSPORT_CONFIG_V1_MIN_SIZE_V1: u32 = 168;
pub const FULLMAG_FEM_MTJ_TUNNEL_TRANSPORT_STATE_V1_MIN_SIZE_V1: u32 = 224;

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_mtj_tunnel_barrier_desc_v1 {
    pub prefix: FullmagAbiPrefixV1,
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

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_tunnel_robin_problem_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub mesh: *const fullmag_fem_mesh_desc,
    pub element_sigma_spm: *const f64,
    pub element_count: u64,
    pub node_m_xyz: *const f64,
    pub node_count: u64,
    pub minus_facet_nodes: *const u32,
    pub plus_facet_nodes: *const u32,
    pub facet_count: u64,
    pub barrier: *const fullmag_mtj_tunnel_barrier_desc_v1,
    pub minus_terminal_nodes: *const u32,
    pub minus_terminal_node_count: u64,
    pub minus_terminal_potential_v: f64,
    pub plus_terminal_nodes: *const u32,
    pub plus_terminal_node_count: u64,
    pub plus_terminal_potential_v: f64,
    pub linear_rel_tol: f64,
    pub linear_max_iters: u32,
    pub newton_max_iters: u32,
    pub newton_rel_tol: f64,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_tunnel_robin_result_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub potential_out: *mut f64,
    pub current_a: f64,
    pub mean_delta_phi_v: f64,
    pub max_abs_delta_phi_v: f64,
    pub resistance_ohm: f64,
    pub terminal_current_a: f64,
    pub flux_balance_rel_error: f64,
    pub final_residual_norm: f64,
    pub newton_iterations: u32,
    pub linear_iterations_total: u32,
    pub converged: u32,
    pub reserved0: u32,
    pub resolved_solver: [c_char; 64],
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mtj_tunnel_transport_config_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub element_sigma_spm: *const f64,
    pub element_count: u64,
    pub minus_facet_nodes: *const u32,
    pub plus_facet_nodes: *const u32,
    pub facet_count: u64,
    pub barrier: *const fullmag_mtj_tunnel_barrier_desc_v1,
    pub minus_terminal_nodes: *const u32,
    pub minus_terminal_node_count: u64,
    pub minus_terminal_potential_v: f64,
    pub plus_terminal_nodes: *const u32,
    pub plus_terminal_node_count: u64,
    pub plus_terminal_potential_v: f64,
    pub linear_rel_tol: f64,
    pub linear_max_iters: u32,
    pub newton_max_iters: u32,
    pub newton_rel_tol: f64,
    pub enable_interface_stt: u32,
    pub bind_vcma_voltage_view: u32,
    pub refresh_effective_fields: u32,
    pub reserved0: u32,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mtj_tunnel_transport_state_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub enabled: u32,
    pub interface_stt_enabled: u32,
    pub vcma_bound: u32,
    pub breakdown_triggered: u32,
    pub last_converged: u32,
    pub last_newton_iterations: u32,
    pub last_linear_iterations: u32,
    pub reserved0: u32,
    pub solve_count: u64,
    pub cache_hit_count: u64,
    pub breakdown_warning_count: u64,
    pub voltage_view_revision: u64,
    pub current_a: f64,
    pub terminal_current_a: f64,
    pub mean_delta_phi_v: f64,
    pub max_abs_delta_phi_v: f64,
    pub resistance_ohm: f64,
    pub breakdown_ratio: f64,
    pub flux_balance_rel_error: f64,
    pub max_stt_torque_per_s: f64,
    pub resolved_solver: [c_char; 64],
}

const _: () = {
    assert!(std::mem::size_of::<fullmag_mtj_tunnel_barrier_desc_v1>() == 184);
    assert!(std::mem::size_of::<fullmag_fem_tunnel_robin_problem_v1>() == 176);
    assert!(std::mem::size_of::<fullmag_fem_tunnel_robin_result_v1>() == 176);
    assert!(std::mem::size_of::<fullmag_fem_mtj_tunnel_transport_config_v1>() == 168);
    assert!(std::mem::size_of::<fullmag_fem_mtj_tunnel_transport_state_v1>() == 224);
};

extern "C" {
    pub fn fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(
        problem: *const fullmag_fem_tunnel_robin_problem_v1,
        result: *mut fullmag_fem_tunnel_robin_result_v1,
        error: *mut c_char,
        error_len: usize,
    ) -> c_int;

    pub fn fullmag_fem_mtj_configure_tunnel_transport_v1(
        handle: *mut fullmag_fem_backend,
        config: *const fullmag_fem_mtj_tunnel_transport_config_v1,
    ) -> c_int;

    pub fn fullmag_fem_mtj_query_tunnel_transport_state_v1(
        handle: *mut fullmag_fem_backend,
        out_state: *mut fullmag_fem_mtj_tunnel_transport_state_v1,
    ) -> c_int;

    pub fn fullmag_fem_mtj_copy_tunnel_potential_v1(
        handle: *mut fullmag_fem_backend,
        out_potential_v: *mut f64,
        potential_len: u64,
        out_delta_phi_per_facet: *mut f64,
        facet_len: u64,
    ) -> c_int;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mtj_transport_abi_sizes_and_offsets_match_c_header() {
        assert_eq!(std::mem::size_of::<fullmag_mtj_tunnel_barrier_desc_v1>(), 184);
        assert_eq!(std::mem::align_of::<fullmag_mtj_tunnel_barrier_desc_v1>(), 8);
        assert_eq!(
            std::mem::offset_of!(fullmag_mtj_tunnel_barrier_desc_v1, barrier_formulation),
            32
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_mtj_tunnel_barrier_desc_v1, g_p_s_per_m2),
            48
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_mtj_tunnel_barrier_desc_v1, refresh_epsilon_m),
            152
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_mtj_tunnel_barrier_desc_v1, stack_normal_unit),
            160
        );

        assert_eq!(
            std::mem::size_of::<fullmag_fem_tunnel_robin_problem_v1>(),
            176
        );
        assert_eq!(
            std::mem::align_of::<fullmag_fem_tunnel_robin_problem_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tunnel_robin_problem_v1, mesh),
            32
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tunnel_robin_problem_v1, barrier),
            96
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tunnel_robin_problem_v1, linear_rel_tol),
            152
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tunnel_robin_problem_v1, newton_rel_tol),
            168
        );

        assert_eq!(
            std::mem::size_of::<fullmag_fem_tunnel_robin_result_v1>(),
            176
        );
        assert_eq!(
            std::mem::align_of::<fullmag_fem_tunnel_robin_result_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tunnel_robin_result_v1, potential_out),
            32
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tunnel_robin_result_v1, newton_iterations),
            96
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_tunnel_robin_result_v1, resolved_solver),
            112
        );

        assert_eq!(
            std::mem::size_of::<fullmag_fem_mtj_tunnel_transport_config_v1>(),
            168
        );
        assert_eq!(
            std::mem::align_of::<fullmag_fem_mtj_tunnel_transport_config_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_tunnel_transport_config_v1, element_sigma_spm),
            32
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_tunnel_transport_config_v1, barrier),
            72
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_mtj_tunnel_transport_config_v1,
                enable_interface_stt
            ),
            152
        );

        assert_eq!(
            std::mem::size_of::<fullmag_fem_mtj_tunnel_transport_state_v1>(),
            224
        );
        assert_eq!(
            std::mem::align_of::<fullmag_fem_mtj_tunnel_transport_state_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_tunnel_transport_state_v1, enabled),
            32
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_tunnel_transport_state_v1, solve_count),
            64
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_tunnel_transport_state_v1, current_a),
            96
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_tunnel_transport_state_v1, resolved_solver),
            160
        );
    }
}
