use std::os::raw::{c_char, c_int};

use crate::{fullmag_fem_backend, fullmag_fem_mesh_desc, FullmagAbiPrefixV1};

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

pub const FULLMAG_MTJ_TUNNEL_BARRIER_DESC_V1_MIN_SIZE_V1: u32 = 184;
pub const FULLMAG_FEM_MTJ_VOLUMETRIC_BARRIER_DESC_V1_MIN_SIZE_V1: u32 = 64;
pub const FULLMAG_FEM_TUNNEL_ROBIN_PROBLEM_V1_MIN_SIZE_V1: u32 = 176;
pub const FULLMAG_FEM_TUNNEL_ROBIN_RESULT_V1_MIN_SIZE_V1: u32 = 176;
pub const FULLMAG_FEM_MTJ_TUNNEL_TRANSPORT_CONFIG_V1_MIN_SIZE_V1: u32 = 168;
pub const FULLMAG_FEM_MTJ_TUNNEL_TRANSPORT_STATE_V1_MIN_SIZE_V1: u32 = 224;
pub const FULLMAG_MTJ_CIRCUIT_DESC_V1_MIN_SIZE_V1: u32 = 144;
pub const FULLMAG_MTJ_CIRCUIT_STAGE_STATE_V1_MIN_SIZE_V1: u32 = 152;
pub const FULLMAG_MTJ_ELECTRICAL_OBSERVABLES_V1_MIN_SIZE_V1: u32 = 128;
pub const FULLMAG_FEM_MTJ_CIRCUIT_CONFIG_V1_MIN_SIZE_V1: u32 = 288;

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
pub struct fullmag_fem_mtj_volumetric_barrier_desc_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub barrier_thickness_m: f64,
    pub barrier_element_count: u64,
    pub barrier_element_indices: *const u32,
    pub barrier_element_facet_indices: *const u32,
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

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_mtj_circuit_desc_v1 {
    pub prefix: FullmagAbiPrefixV1,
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

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_mtj_circuit_stage_state_v1 {
    pub prefix: FullmagAbiPrefixV1,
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

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_mtj_electrical_observables_v1 {
    pub prefix: FullmagAbiPrefixV1,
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

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mtj_circuit_config_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub base: fullmag_mtj_circuit_desc_v1,
    pub ideal_bias_tee: u32,
    pub lockin_enabled: u32,
    pub newton_max_iters: u32,
    pub oersted_enabled: u32,
    pub oersted_lead_closure: u32,
    pub refresh_effective_fields: u32,
    pub newton_tol_v: f64,
    pub lockin_window_start_s: f64,
    pub lockin_window_end_s: f64,
    pub fl_ext_current_a: f64,
    pub v_dc_baseline_v: f64,
    pub dc_envelope_program: *const f64,
    pub dc_envelope_program_len: u64,
    pub fl_ext_program: *const f64,
    pub fl_ext_program_len: u64,
    pub field_line_h_basis_xyz: *const f64,
    pub field_line_h_basis_len: u64,
}

const _: () = {
    assert!(std::mem::size_of::<fullmag_mtj_tunnel_barrier_desc_v1>() == 184);
    assert!(std::mem::size_of::<fullmag_fem_mtj_volumetric_barrier_desc_v1>() == 64);
    assert!(std::mem::size_of::<fullmag_fem_tunnel_robin_problem_v1>() == 176);
    assert!(std::mem::size_of::<fullmag_fem_tunnel_robin_result_v1>() == 176);
    assert!(std::mem::size_of::<fullmag_fem_mtj_tunnel_transport_config_v1>() == 168);
    assert!(std::mem::size_of::<fullmag_fem_mtj_tunnel_transport_state_v1>() == 224);
    assert!(std::mem::size_of::<fullmag_mtj_circuit_desc_v1>() == 144);
    assert!(std::mem::size_of::<fullmag_mtj_circuit_stage_state_v1>() == 152);
    assert!(std::mem::size_of::<fullmag_mtj_electrical_observables_v1>() == 128);
    assert!(std::mem::size_of::<fullmag_fem_mtj_circuit_config_v1>() == 288);
};

extern "C" {
    pub fn fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(
        problem: *const fullmag_fem_tunnel_robin_problem_v1,
        result: *mut fullmag_fem_tunnel_robin_result_v1,
        error: *mut c_char,
        error_len: usize,
    ) -> c_int;

    pub fn fullmag_fem_mtj_tunnel_robin_solve_cpu_v2(
        problem: *const fullmag_fem_tunnel_robin_problem_v1,
        volumetric: *const fullmag_fem_mtj_volumetric_barrier_desc_v1,
        result: *mut fullmag_fem_tunnel_robin_result_v1,
        error: *mut c_char,
        error_len: usize,
    ) -> c_int;

    pub fn fullmag_fem_mtj_configure_tunnel_transport_v1(
        handle: *mut fullmag_fem_backend,
        config: *const fullmag_fem_mtj_tunnel_transport_config_v1,
    ) -> c_int;

    pub fn fullmag_fem_mtj_configure_tunnel_transport_v2(
        handle: *mut fullmag_fem_backend,
        config: *const fullmag_fem_mtj_tunnel_transport_config_v1,
        volumetric: *const fullmag_fem_mtj_volumetric_barrier_desc_v1,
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

    pub fn fullmag_fem_mtj_configure_circuit_v1(
        handle: *mut fullmag_fem_backend,
        config: *const fullmag_fem_mtj_circuit_config_v1,
    ) -> c_int;

    pub fn fullmag_fem_mtj_query_electrical_observables_v1(
        handle: *mut fullmag_fem_backend,
        out_stage_state: *mut fullmag_mtj_circuit_stage_state_v1,
        out_observables: *mut fullmag_mtj_electrical_observables_v1,
        out_r_p_ref_ohm: *mut f64,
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
            std::mem::size_of::<fullmag_fem_mtj_volumetric_barrier_desc_v1>(),
            64
        );
        assert_eq!(
            std::mem::align_of::<fullmag_fem_mtj_volumetric_barrier_desc_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_mtj_volumetric_barrier_desc_v1,
                barrier_thickness_m
            ),
            32
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_mtj_volumetric_barrier_desc_v1,
                barrier_element_count
            ),
            40
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_mtj_volumetric_barrier_desc_v1,
                barrier_element_indices
            ),
            48
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_fem_mtj_volumetric_barrier_desc_v1,
                barrier_element_facet_indices
            ),
            56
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

        assert_eq!(std::mem::size_of::<fullmag_mtj_circuit_desc_v1>(), 144);
        assert_eq!(std::mem::align_of::<fullmag_mtj_circuit_desc_v1>(), 8);
        assert_eq!(
            std::mem::offset_of!(fullmag_mtj_circuit_desc_v1, topology),
            32
        );
        assert_eq!(std::mem::offset_of!(fullmag_mtj_circuit_desc_v1, z0_ohm), 48);
        assert_eq!(
            std::mem::offset_of!(fullmag_mtj_circuit_desc_v1, rf_phase_rad),
            136
        );

        assert_eq!(
            std::mem::size_of::<fullmag_mtj_circuit_stage_state_v1>(),
            152
        );
        assert_eq!(
            std::mem::align_of::<fullmag_mtj_circuit_stage_state_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_mtj_circuit_stage_state_v1, time_s),
            32
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_mtj_circuit_stage_state_v1, v_mtj_v),
            72
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_mtj_circuit_stage_state_v1, lockin_weight_s),
            144
        );

        assert_eq!(
            std::mem::size_of::<fullmag_mtj_electrical_observables_v1>(),
            128
        );
        assert_eq!(
            std::mem::align_of::<fullmag_mtj_electrical_observables_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_mtj_electrical_observables_v1, time_s),
            32
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_mtj_electrical_observables_v1,
                mtj_breakdown_ratio
            ),
            88
        );
        assert_eq!(
            std::mem::offset_of!(
                fullmag_mtj_electrical_observables_v1,
                spin_diode_sensitivity_v_per_w
            ),
            120
        );

        assert_eq!(
            std::mem::size_of::<fullmag_fem_mtj_circuit_config_v1>(),
            288
        );
        assert_eq!(
            std::mem::align_of::<fullmag_fem_mtj_circuit_config_v1>(),
            8
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_circuit_config_v1, base),
            32
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_circuit_config_v1, ideal_bias_tee),
            176
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_circuit_config_v1, newton_tol_v),
            200
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_circuit_config_v1, dc_envelope_program),
            240
        );
        assert_eq!(
            std::mem::offset_of!(fullmag_fem_mtj_circuit_config_v1, field_line_h_basis_xyz),
            272
        );
    }
}
