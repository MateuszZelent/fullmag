#ifndef FULLMAG_FDM_CORE_CIRCUIT_NETWORK_CUDA_CUH
#define FULLMAG_FDM_CORE_CIRCUIT_NETWORK_CUDA_CUH

#include <cuda_runtime.h>

#include "circuit_network.hpp"

namespace fullmag {
namespace fdm {
namespace mtj_circuit {

/// Device-side scalar status word copied to pinned bounce memory for bounded convergence /
/// breakdown control (never full-vector D2H).
struct DeviceCircuitStageStatus {
    double v_junc_v = 0.0;
    double dv_junc_v = 0.0;
    double dv_junc_signed_v = 0.0;
    double max_residual = 0.0;
    uint32_t singular = 0;
    uint32_t reserved0 = 0;
};

/// 1-thread device kernel: initialize DC equilibrium if not yet initialized,
/// and reset y_stage = y_n at the start of an RK substage.
__global__ inline void circuit_prepare_stage_kernel(
    const CircuitParamsPod *params,
    CircuitRuntimePod *rt,
    double t_stage,
    const double *d_g_mtj_linear,
    const double *dc_prog,
    uint64_t dc_len,
    const double *fl_prog,
    uint64_t fl_len,
    double *out_v_junc_guess)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    if (rt->initialized == 0) {
        const double g0 = (d_g_mtj_linear != nullptr && *d_g_mtj_linear > 0.0)
            ? *d_g_mtj_linear
            : 1.0;
        initialize_dc_equilibrium(*params, *rt, t_stage, g0, dc_prog, dc_len, fl_prog, fl_len);
    }
    for (int i = 0; i < 4; ++i) {
        rt->y_stage[i] = rt->y_n[i];
    }
    if (out_v_junc_guess != nullptr) {
        *out_v_junc_guess = rt->y_stage[0];
    }
}

/// 1-thread device kernel: exact linear-barrier stage solve given device scalar *d_g_mtj [S]
/// and device scalar *d_max_unit_delta_phi (max_f |DeltaPhi_hat_f| at V_unit = 1 V).
__global__ inline void circuit_linear_stage_solve_kernel(
    const CircuitParamsPod *params,
    CircuitRuntimePod *rt,
    double t_stage,
    double dt_stage,
    const double *d_g_mtj,
    const double *d_max_unit_delta_phi,
    const double *d_unit_barrier_joule_w,
    const double *dc_prog,
    uint64_t dc_len,
    const double *fl_prog,
    uint64_t fl_len,
    DeviceCircuitStageStatus *out_status)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    const double g_mtj = *d_g_mtj;
    if (!(g_mtj > 0.0) || !isfinite(g_mtj)) {
        rt->last_converged = 0;
        if (out_status != nullptr) {
            out_status->singular = 1;
            out_status->v_junc_v = 0.0;
            out_status->dv_junc_v = 0.0;
            out_status->max_residual = NAN;
        }
        return;
    }
    const bool just_initialized = (rt->initialized == 0);
    if (just_initialized) {
        initialize_dc_equilibrium(*params, *rt, t_stage, g_mtj, dc_prog, dc_len, fl_prog, fl_len);
    }
    for (int i = 0; i < 4; ++i) {
        rt->y_stage[i] = rt->y_n[i];
    }
    // Linear DAE: a single Newton step from y_n is exact up to FP64 rounding;
    // run 2 iterations to polish rounding residual down to < 1e-15.
    CircuitNewtonStepResult res{};
    for (int iter = 0; iter < 2; ++iter) {
        const double i_cur = g_mtj * rt->y_stage[0];
        res = perform_stage_newton_step(
            *params, *rt, t_stage, dt_stage, i_cur, g_mtj, dc_prog, dc_len, 0.0);
        rt->last_newton_iters = static_cast<uint32_t>(iter + 1);
        if (res.singular) {
            break;
        }
    }
    rt->last_converged = res.singular ? 0u : 1u;

    const double v_junc = rt->y_stage[0];
    const double i_tot = rt->y_stage[1];
    const double i_mtj = g_mtj * v_junc;
    const double r_s = effective_r_series(*params);
    const double max_dphi = fabs(v_junc) *
        ((d_max_unit_delta_phi != nullptr) ? *d_max_unit_delta_phi : 1.0);
    (void)d_unit_barrier_joule_w;
    // Full stack + series Joule dissipation by Tellegen's theorem:
    // P_Joule = V_junc * I_MTJ + R_s * I_tot^2 (includes metallic bulk + barrier + lead R_s).
    const double total_joule = v_junc * i_mtj + r_s * i_tot * i_tot;

    sync_stage_record(
        *params, *rt, t_stage, i_mtj, g_mtj, max_dphi, total_joule, fl_prog, fl_len);
    if (just_initialized && dt_stage <= 0.0) {
        for (int i = 0; i < 4; ++i) {
            rt->y_n[i] = rt->y_stage[i];
            rt->f_n[i] = rt->f_stage[i];
        }
        rt->t_n = t_stage;
        rt->v_sense_n = rt->stage.v_mtj_v;
        rt->v_node_n = rt->stage_v_node;
        rt->i_tot_n = rt->y_stage[1];
    }

    if (out_status != nullptr) {
        out_status->v_junc_v = v_junc;
        out_status->dv_junc_v = res.dv_junc;
        out_status->dv_junc_signed_v = res.dv_junc_signed;
        out_status->max_residual = res.max_residual;
        out_status->singular = res.singular ? 1u : 0u;
    }
}

/// 1-thread device kernel: one outer coupled Newton step for nonlinear barrier FVM + circuit DAE.
__global__ inline void circuit_nonlinear_newton_step_kernel(
    const CircuitParamsPod *params,
    CircuitRuntimePod *rt,
    double t_stage,
    double dt_stage,
    const double *d_i_mtj,
    const double *d_g_tan,
    const double *d_max_delta_phi,
    const double *d_barrier_joule_w,
    const double *dc_prog,
    uint64_t dc_len,
    const double *fl_prog,
    uint64_t fl_len,
    uint32_t iter_index,
    uint32_t force_dc_steady,
    DeviceCircuitStageStatus *out_status)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    const double i_mtj = *d_i_mtj;
    const double g_tan = *d_g_tan;
    if (!isfinite(i_mtj) || !isfinite(g_tan) || !(g_tan > 0.0)) {
        rt->last_converged = 0;
        if (out_status != nullptr) {
            out_status->singular = 1;
            out_status->v_junc_v = rt->y_stage[0];
            out_status->dv_junc_v = 0.0;
            out_status->dv_junc_signed_v = 0.0;
            out_status->max_residual = NAN;
        }
        return;
    }
    const CircuitNewtonStepResult res = perform_stage_newton_step(
        *params, *rt, t_stage, dt_stage, i_mtj, g_tan, dc_prog, dc_len, 2.0,
        force_dc_steady != 0);
    rt->last_newton_iters = iter_index + 1;
    rt->last_converged = (!res.singular &&
                          res.dv_junc <= params->newton_tol_v &&
                          res.max_residual <= 1.0e-12) ? 1u : 0u;

    const double v_junc = rt->y_stage[0];
    const double i_tot = rt->y_stage[1];
    const double r_s = effective_r_series(*params);
    const double i_est = i_mtj;
    const double g_chord = (fabs(v_junc) > 1.0e-18) ? (i_est / v_junc) : g_tan;
    const double max_dphi = (d_max_delta_phi != nullptr) ? *d_max_delta_phi : fabs(v_junc);
    (void)d_barrier_joule_w;
    const double total_joule = v_junc * i_est + r_s * i_tot * i_tot;

    sync_stage_record(
        *params, *rt, t_stage, i_est, g_chord, max_dphi, total_joule, fl_prog, fl_len);

    if (out_status != nullptr) {
        out_status->v_junc_v = v_junc;
        out_status->dv_junc_v = res.dv_junc;
        out_status->dv_junc_signed_v = res.dv_junc_signed;
        out_status->max_residual = res.max_residual;
        out_status->singular = res.singular ? 1u : 0u;
    }
}

/// 1-thread device kernel: commit converged nonlinear DC steady state (y_stage -> y_n)
/// before running the live stage solve at (t0, dt_stage = 0) with RF v_s(t0).
__global__ inline void circuit_commit_dc_equilibrium_kernel(
    const CircuitParamsPod *params,
    CircuitRuntimePod *rt,
    double t0,
    const double *d_i_mtj,
    const double *d_g_tan,
    const double *d_max_delta_phi,
    const double *dc_prog,
    uint64_t dc_len,
    const double *fl_prog,
    uint64_t fl_len)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    const double i_mtj = *d_i_mtj;
    const double g_tan = *d_g_tan;
    const double dc_drive = eval_dc_drive(*params, dc_prog, dc_len, t0);
    int dim = 2;
    double m_diag[4];
    double df[4][4];
    double v_node = 0.0;
    evaluate_dae_system(
        *params, rt->y_stage, i_mtj, g_tan, 0.0, dc_drive,
        dim, m_diag, rt->f_stage, df, v_node, true);
    rt->y_stage[3] = rt->y_stage[1];
    rt->y_stage[2] = -v_node;
    rt->stage_v_node = v_node;

    const double v_junc = rt->y_stage[0];
    const double i_tot = rt->y_stage[1];
    const double r_s = effective_r_series(*params);
    const double g_chord = (fabs(v_junc) > 1.0e-18) ? (i_mtj / v_junc) : g_tan;
    const double max_dphi = (d_max_delta_phi != nullptr) ? *d_max_delta_phi : fabs(v_junc);
    const double total_joule = v_junc * i_mtj + r_s * i_tot * i_tot;

    sync_stage_record(
        *params, *rt, t0, i_mtj, g_chord, max_dphi, total_joule, fl_prog, fl_len);

    for (int i = 0; i < 4; ++i) {
        rt->y_n[i] = rt->y_stage[i];
        rt->f_n[i] = rt->f_stage[i];
    }
    rt->t_n = t0;
    rt->v_sense_n = rt->stage.v_mtj_v;
    rt->v_node_n = v_node;
    rt->i_tot_n = i_tot;
    rt->cycle_t_elapsed_s = 0.0;
    rt->cycle_v_node_acc = 0.0;
    rt->cycle_i_tot_acc = 0.0;
    rt->bdf1_next_step = 1;
    rt->initialized = 1;
}

/// 1-thread device kernel: finalize stage observables after nonlinear FVM convergence.
__global__ inline void circuit_sync_nonlinear_stage_record_kernel(
    const CircuitParamsPod *params,
    CircuitRuntimePod *rt,
    double t_stage,
    uint32_t commit_initial_accepted,
    const double *d_i_mtj,
    const double *d_g_tan,
    const double *d_max_delta_phi,
    const double *d_barrier_joule_w,
    const double *dc_prog,
    uint64_t dc_len,
    const double *fl_prog,
    uint64_t fl_len)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    const double v_junc = rt->y_stage[0];
    const double i_tot = rt->y_stage[1];
    const double i_mtj = *d_i_mtj;
    const double g_tan = *d_g_tan;
    const double v_s = eval_rf_source(*params, t_stage);
    const double dc_drive = eval_dc_drive(*params, dc_prog, dc_len, t_stage);
    int dim = 2;
    double m_diag[4];
    double df[4][4];
    double v_node = 0.0;
    evaluate_dae_system(
        *params, rt->y_stage, i_mtj, g_tan, v_s, dc_drive,
        dim, m_diag, rt->f_stage, df, v_node, false);
    if (circuit_mode(*params) == 3) {
        rt->y_stage[3] = rt->y_stage[1];
        rt->y_stage[2] = -v_node;
    }
    rt->stage_v_node = v_node;

    const double r_s = effective_r_series(*params);
    const double g_chord = (fabs(v_junc) > 1.0e-18) ? (i_mtj / v_junc) : g_tan;
    const double max_dphi = (d_max_delta_phi != nullptr) ? *d_max_delta_phi : fabs(v_junc);
    (void)d_barrier_joule_w;
    const double total_joule = v_junc * i_mtj + r_s * i_tot * i_tot;
    sync_stage_record(
        *params, *rt, t_stage, i_mtj, g_chord, max_dphi, total_joule, fl_prog, fl_len);
    if (commit_initial_accepted != 0) {
        for (int i = 0; i < 4; ++i) {
            rt->y_n[i] = rt->y_stage[i];
            rt->f_n[i] = rt->f_stage[i];
        }
        rt->t_n = t_stage;
        rt->v_sense_n = rt->stage.v_mtj_v;
        rt->v_node_n = rt->stage_v_node;
        rt->i_tot_n = rt->y_stage[1];
    }
}

/// 1-thread device kernel: finalize accepted step (advance y_n, ideal bias-tee cycle update,
/// event-clipped trapezoidal lock-in accumulators).
__global__ inline void circuit_commit_accepted_step_kernel(
    const CircuitParamsPod *params,
    CircuitRuntimePod *rt,
    double t_n,
    double dt,
    const double *dc_prog,
    uint64_t dc_len)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    commit_accepted_step(*params, *rt, t_n, dt, dc_prog, dc_len);
}

} // namespace mtj_circuit
} // namespace fdm
} // namespace fullmag

#endif // FULLMAG_FDM_CORE_CIRCUIT_NETWORK_CUDA_CUH
