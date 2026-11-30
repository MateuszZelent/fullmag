#ifndef FULLMAG_FDM_GPU_CUDA_TRANSPORT_CHARGE_MULTILAYER_TUNNEL_SOLVER_CUH
#define FULLMAG_FDM_GPU_CUDA_TRANSPORT_CHARGE_MULTILAYER_TUNNEL_SOLVER_CUH

#include <cstdint>
#include <vector>

#include <cuda_runtime.h>

#include "circuit_network.hpp"
#include "circuit_network_cuda.cuh"
#include "context.hpp"
#include "mtj_abi_v1.h"

namespace fullmag {
namespace fdm {

struct ChargeLayerRuntime {
    bool is_magnetic = false;
    uint32_t magnetic_layer_index = UINT32_MAX;
    uint32_t nx = 0;
    uint32_t ny = 0;
    uint32_t nz = 0;
    uint32_t z_offset = 0;
    uint64_t cell_offset = 0;
    uint64_t cell_count = 0;
    double dx = 0.0;
    double dy = 0.0;
    double dz = 0.0;
    double origin_z = 0.0;
};

struct TunnelBarrierParamsDevice {
    uint32_t barrier_formulation = FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN;
    uint32_t refresh_mode = FULLMAG_MTJ_REFRESH_PER_RK_STAGE;
    uint32_t reaction_on_reference = 0;
    uint32_t breakdown_policy = FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE;
    uint32_t enable_stt = 0;
    uint32_t pair_count = 0;
    double g_p = 0.0;
    double g_ap = 0.0;
    double v_half = 0.0;
    double bdr_c1_p = 0.0;
    double bdr_c2_p = 0.0;
    double bdr_c1_ap = 0.0;
    double bdr_c2_ap = 0.0;
    double dl_a1 = 0.0;
    double dl_a2 = 0.0;
    double fl_b0 = 0.0;
    double fl_b1 = 0.0;
    double fl_b2 = 0.0;
    double v_breakdown = 0.0;
    double refresh_epsilon_m = 0.0;
    double barrier_thickness_m = 0.0;
};

struct TunnelBarrierRuntime {
    TunnelBarrierParamsDevice params{};
    uint32_t lower_charge_layer = 0;
    uint32_t upper_charge_layer = 0;
    uint32_t lower_mag_layer = 0;
    uint32_t upper_mag_layer = 0;
    bool is_nonlinear = false;
    bool all_vertical_aligned = false;
    double total_area_m2 = 0.0;
    double r_p_ref_4t_ohm = 0.0;

    uint32_t *d_lower_local_cells = nullptr;
    uint32_t *d_upper_local_cells = nullptr;
    uint32_t *d_lower_global_cells = nullptr;
    uint32_t *d_upper_global_cells = nullptr;
    double *d_face_areas = nullptr;
    double *d_r_metal = nullptr;

    double *d_cos_theta = nullptr;
    double *d_delta_phi = nullptr;
    double *d_delta_phi_unit = nullptr;
    double *d_delta_phi_prev = nullptr;
    double *d_pre_step_delta_phi = nullptr;
    double *d_g_local = nullptr;
    double *d_g_diff = nullptr;
    double *d_t_mgo = nullptr;

    // Compact magnetization reference snapshots for MAG_THRESHOLD refresh mode.
    double *d_ref_m_lower_x = nullptr;
    double *d_ref_m_lower_y = nullptr;
    double *d_ref_m_lower_z = nullptr;
    double *d_ref_m_upper_x = nullptr;
    double *d_ref_m_upper_y = nullptr;
    double *d_ref_m_upper_z = nullptr;
    double *d_pre_step_ref_m_lower_x = nullptr;
    double *d_pre_step_ref_m_lower_y = nullptr;
    double *d_pre_step_ref_m_lower_z = nullptr;
    double *d_pre_step_ref_m_upper_x = nullptr;
    double *d_pre_step_ref_m_upper_y = nullptr;
    double *d_pre_step_ref_m_upper_z = nullptr;
};

struct DevicePcgScalars {
    double rz = 0.0;
    double rz_new = 0.0;
    double pAp = 0.0;
    double b_norm2 = 0.0;
    double r_norm2 = 0.0;
    double alpha = 0.0;
    double beta = 0.0;
    uint32_t converged = 0;
    uint32_t bad_state = 0;
};

struct DeviceMtjStageMetrics {
    double i_bot = 0.0;
    double i_top = 0.0;
    double i_mgo = 0.0;
    double g_tan = 0.0;
    double max_dphi = 0.0;
    double max_delta_dphi = 0.0;
    double barrier_joule_w = 0.0;
    double max_mag_diff = 0.0;
    double peak_voltage_v = 0.0;
    double peak_v_breakdown_v = 0.0;
    double peak_ratio = 0.0;
    uint32_t bad_monotone = 0;
    uint32_t breakdown_triggered = 0;
    uint32_t peak_barrier_idx = 0;
    uint32_t peak_face_idx = 0;
    uint32_t peak_lower_cell = 0;
    uint32_t peak_upper_cell = 0;
    uint32_t reserved0 = 0;
};

struct MultilayerMtjTransportState {
    uint32_t nx = 0;
    uint32_t ny = 0;
    uint32_t nz_total = 0;
    uint64_t nxy = 0;
    uint64_t total_cells = 0;
    double dx = 0.0;
    double dy = 0.0;

    uint32_t bottom_terminal_layer = 0;
    uint32_t top_terminal_layer = 0;
    uint32_t cg_max_iters = 512;
    uint32_t newton_max_iters = 16;
    double cg_rel_tol = 1.0e-11;
    double flux_balance_tol = 1.0e-10;
    double max_terminal_t = 0.0;
    double min_nominal_barrier_t = 0.0;

    bool any_nonlinear = false;
    bool any_stt = false;
    bool unit_cache_valid = false;
    bool pre_step_unit_cache_valid = false;
    bool refresh_ref_valid = false;
    bool pre_step_refresh_ref_valid = false;
    bool phi_warm_valid = false;
    bool pre_step_phi_warm_valid = false;
    double cached_v_junc_ref = 0.0;
    double pre_step_cached_v_junc_ref = 0.0;

    std::vector<ChargeLayerRuntime> charge_layers;
    std::vector<TunnelBarrierRuntime> barriers;

    // Device array of barrier d_delta_phi pointers (size = barriers.size()) for live VCMA.
    const double **d_barrier_delta_phi_ptrs = nullptr;

    // Global stacked charge grid arrays (size = total_cells).
    double *d_dz_per_z = nullptr;
    uint8_t *d_active = nullptr;
    double *d_sigma = nullptr;
    double *d_txp = nullptr;
    double *d_typ = nullptr;
    double *d_tzp_static = nullptr;
    double *d_t_bot_dir = nullptr;
    double *d_t_top_dir = nullptr;
    int32_t *d_tzp_barrier_id = nullptr;
    uint32_t *d_tzp_barrier_face = nullptr;

    // Live matrix & Thomas preconditioner arrays (size = total_cells).
    double *d_tzp_live = nullptr;
    double *d_diag = nullptr;
    double *d_thomas_c_prime = nullptr;
    double *d_thomas_inv_denom = nullptr;

    // Potentials, PCG workspace, nonlinear Newton scratch, and conservative J_c (size = total_cells).
    double *d_phi = nullptr;
    double *d_phi_unit = nullptr;
    double *d_pre_step_phi = nullptr;
    double *d_pre_step_phi_unit = nullptr;
    double *d_phi_sens = nullptr;
    double *d_rhs = nullptr;
    double *d_sol = nullptr;
    double *d_r = nullptr;
    double *d_z = nullptr;
    double *d_p = nullptr;
    double *d_ap = nullptr;
    double *d_jc_x = nullptr;
    double *d_jc_y = nullptr;
    double *d_jc_z = nullptr;

    // Cached unit-bias scalar quantities on device.
    double *d_unit_g_mtj = nullptr;
    double *d_unit_max_dphi = nullptr;
    double *d_unit_barrier_joule = nullptr;

    // Bounded pinned scalar control buffers (NEVER full-vector D2H).
    DevicePcgScalars *d_pcg_scalars = nullptr;
    DevicePcgScalars *h_pcg_scalars_pinned = nullptr;
    DeviceMtjStageMetrics *d_metrics = nullptr;
    DeviceMtjStageMetrics *h_metrics_pinned = nullptr;

    // Breakdown telemetry (retained across rollback when ABORT_STAGE fires so host can inspect).
    fullmag_fdm_mtj_breakdown_info_v1 latched_breakdown{};
    fullmag_fdm_mtj_breakdown_info_v1 pre_step_breakdown{};
};

struct MultilayerMtjCircuitState {
    uint32_t tunnel_barrier_index = 0;
    mtj_circuit::CircuitParamsPod host_params{};
    mtj_circuit::CircuitParamsPod *d_params = nullptr;
    mtj_circuit::CircuitRuntimePod *d_runtime = nullptr;
    mtj_circuit::CircuitRuntimePod *d_pre_step_runtime = nullptr;

    double *d_dc_program = nullptr;
    uint64_t dc_program_len = 0;
    uint64_t dc_program_capacity = 0;
    std::vector<double> host_dc_program;

    double *d_fl_program = nullptr;
    uint64_t fl_program_len = 0;
    uint64_t fl_program_capacity = 0;
    std::vector<double> host_fl_program;

    mtj_circuit::DeviceCircuitStageStatus *d_status = nullptr;
    mtj_circuit::DeviceCircuitStageStatus *h_status_pinned = nullptr;
    bool device_initialized = false;
    bool pre_step_device_initialized = false;
};

/// Exact BDR chord conductance + optional Lorentzian v_half roll-off and differential conductance.
__host__ __device__ inline void eval_bdr_conductance(
    const TunnelBarrierParamsDevice &bp,
    double cos_theta,
    double v,
    double &out_g,
    double &out_g_diff)
{
    const double c = fmax(-1.0, fmin(1.0, cos_theta));
    const double w_p = 0.5 * (1.0 + c);
    const double w_ap = 0.5 * (1.0 - c);

    const double gp = bp.g_p * (1.0 + bp.bdr_c1_p * v + bp.bdr_c2_p * v * v);
    const double dgp_dv = bp.g_p * (bp.bdr_c1_p + 2.0 * bp.bdr_c2_p * v);
    const double gap = bp.g_ap * (1.0 + bp.bdr_c1_ap * v + bp.bdr_c2_ap * v * v);
    const double dgap_dv = bp.g_ap * (bp.bdr_c1_ap + 2.0 * bp.bdr_c2_ap * v);

    double g = 0.0;
    double dg_dv = 0.0;
    if (bp.v_half <= 0.0) {
        g = gp * w_p + gap * w_ap;
        dg_dv = dgp_dv * w_p + dgap_dv * w_ap;
    } else {
        const double inv_vh = 1.0 / bp.v_half;
        const double u = v * inv_vh;
        const double inv_denom = 1.0 / (1.0 + u * u);
        const double d_inv_denom_dv = -2.0 * (v * inv_vh * inv_vh) * inv_denom * inv_denom;
        const double diff_g = gp - gap;
        const double d_diff_g_dv = dgp_dv - dgap_dv;
        g = gap + diff_g * inv_denom * w_p;
        dg_dv = dgap_dv + (d_diff_g_dv * inv_denom + diff_g * d_inv_denom_dv) * w_p;
    }
    out_g = g;
    out_g_diff = g + v * dg_dv;
}

} // namespace fdm
} // namespace fullmag

#endif // FULLMAG_FDM_GPU_CUDA_TRANSPORT_CHARGE_MULTILAYER_TUNNEL_SOLVER_CUH
