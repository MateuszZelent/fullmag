/*
 * llg_rk4_fp64.cu — GPU double-precision classical RK4 (fixed step).
 *
 * Matches CPU reference semantics from fullmag-engine::rk4_step.
 * 4 stages, 4th-order, no adaptive step control.
 *
 * Butcher tableau (classical RK4):
 *   0   |
 *   1/2 | 1/2
 *   1/2 | 0    1/2
 *   1   | 0    0    1
 *   ----|------------------
 *       | 1/6  1/3  1/3  1/6
 */

#include "context.hpp"
#include "../elastodynamics/elastodynamics_gpu.hpp"
#include "fsal_policy.hpp"

#include <cuda_runtime.h>
#include <cmath>

namespace fullmag {
namespace fdm {

// External declarations
extern void launch_exchange_field_fp64(Context &ctx);
extern void launch_demag_field_fp64(Context &ctx);
extern void launch_effective_field_fp64(Context &ctx, double evaluation_time);
extern bool launch_effective_field_and_base_llg_rhs_fp64(
    Context &ctx, double evaluation_time, DeviceVectorField &rhs_out,
    cudaStream_t stream);
extern bool launch_effective_field_and_local_spin_rhs_fp64(
    Context &ctx, double evaluation_time, DeviceVectorField &rhs_out,
    const SttParams &stt, const SotParams &sot, cudaStream_t stream);
extern double launch_exchange_energy_fp64(Context &ctx);
extern double launch_demag_energy_fp64(Context &ctx);
extern double launch_external_energy_fp64(Context &ctx);
extern double reduce_uniaxial_anisotropy_energy_fp64(Context &ctx);
extern double reduce_cubic_anisotropy_energy_fp64(Context &ctx);
extern double reduce_dmi_energy_fp64(Context &ctx);
extern double reduce_magnetoelastic_energy_fp64(Context &ctx);
extern double reduce_max_norm_fp64(Context &ctx, const void *vx, const void *vy, const void *vz, uint64_t n);
extern double reduce_max_cross_norm_fp64(Context &ctx,
    const void *ax, const void *ay, const void *az,
    const void *bx, const void *by, const void *bz, uint64_t n);
extern void launch_project_frozen_fp64(Context &ctx, cudaStream_t stream);

// Reuse the LLG RHS kernel declared in llg_fp64.cu
extern __global__ void llg_rhs_fp64_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ hx, const double * __restrict__ hy, const double * __restrict__ hz,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double gamma_bar, double alpha, int disable_precession, SttParams stt, SotParams sot,
    const double * __restrict__ alpha_field, double gamma);

/* ── Stage kernel: y = normalize(m0 + dt * a * k) ── */

__global__ void rk4_stage_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ kx, const double * __restrict__ ky, const double * __restrict__ kz,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double dt_a)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    double px = mx[idx] + dt_a * kx[idx];
    double py = my[idx] + dt_a * ky[idx];
    double pz = mz[idx] + dt_a * kz[idx];

    double norm = sqrt(px * px + py * py + pz * pz);
    double inv = (norm > 0.0) ? 1.0 / norm : 0.0;
    out_x[idx] = px * inv;
    out_y[idx] = py * inv;
    out_z[idx] = pz * inv;
}

/* ── Final combination: m_new = normalize(m0 + dt/6*(k1 + 2*k2 + 2*k3 + k4)) ── */

__global__ void rk4_combine_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ k1x, const double * __restrict__ k1y, const double * __restrict__ k1z,
    const double * __restrict__ k2x, const double * __restrict__ k2y, const double * __restrict__ k2z,
    const double * __restrict__ k3x, const double * __restrict__ k3y, const double * __restrict__ k3z,
    const double * __restrict__ k4x, const double * __restrict__ k4y, const double * __restrict__ k4z,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double dt_sixth)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    double px = mx[idx] + dt_sixth * (k1x[idx] + 2.0*k2x[idx] + 2.0*k3x[idx] + k4x[idx]);
    double py = my[idx] + dt_sixth * (k1y[idx] + 2.0*k2y[idx] + 2.0*k3y[idx] + k4y[idx]);
    double pz = mz[idx] + dt_sixth * (k1z[idx] + 2.0*k2z[idx] + 2.0*k3z[idx] + k4z[idx]);

    double norm = sqrt(px * px + py * py + pz * pz);
    double inv = (norm > 0.0) ? 1.0 / norm : 0.0;
    out_x[idx] = px * inv;
    out_y[idx] = py * inv;
    out_z[idx] = pz * inv;
}

/* ── Copy vector field ── */

static void copy_field_d2d(DeviceVectorField &dst, const DeviceVectorField &src, uint64_t n) {
    size_t bytes = n * sizeof(double);
    cudaMemcpy(dst.x, src.x, bytes, cudaMemcpyDeviceToDevice);
    cudaMemcpy(dst.y, src.y, bytes, cudaMemcpyDeviceToDevice);
    cudaMemcpy(dst.z, src.z, bytes, cudaMemcpyDeviceToDevice);
}

/* ── Compute fields + LLG RHS ── */

static bool compute_rhs_into(Context &ctx, DeviceVectorField &rhs_out,
    int n, int grid, double gamma_bar, double alpha, double evaluation_time,
    uint64_t stage_id)
{
    launch_project_frozen_fp64(ctx, nullptr);
    if (ctx.enable_exchange) {
        launch_exchange_field_fp64(ctx);
        if (poll_interrupt(ctx)) {
            abort_step_after_interrupt(ctx, false);
            return false;
        }
    }
    if (ctx.enable_demag) {
        launch_demag_field_fp64(ctx);
        if (poll_interrupt(ctx)) {
            abort_step_after_interrupt(ctx, false);
            return false;
        }
    }
    const bool fuse_local_pipeline = context_local_pipeline_fusion_is_resolved(ctx);
    const bool has_local_spin_torques = ctx.has_slonczewski_stt || ctx.has_sot;
    const SlonczewskiEventLimit event_limit =
        stage_id == 1 ? SlonczewskiEventLimit::RightLimit
                      : (stage_id == 4 ? SlonczewskiEventLimit::LeftLimit
                                       : SlonczewskiEventLimit::None);
    if (fuse_local_pipeline && !has_local_spin_torques) {
        if (!launch_effective_field_and_base_llg_rhs_fp64(
                ctx, evaluation_time, rhs_out, nullptr)) return false;
    } else {
        if (!fuse_local_pipeline) {
            launch_effective_field_fp64(ctx, evaluation_time);
            if (poll_interrupt(ctx)) {
                abort_step_after_interrupt(ctx, false);
                return false;
            }
        }
        SttParams stt{};
        if (!context_stt_params_at_stage_time(ctx, evaluation_time, event_limit, stt)) {
            ctx.fsal_valid = false;
            restore_m_from_tmp(ctx);
            return false;
        }
        const auto sot = sot_params_from_ctx(ctx);
        if (fuse_local_pipeline) {
            if (!launch_effective_field_and_local_spin_rhs_fp64(
                    ctx, evaluation_time, rhs_out, stt, sot, nullptr)) return false;
        } else {
            llg_rhs_fp64_kernel<<<grid, 256>>>(
                static_cast<const double*>(ctx.m.x),
                static_cast<const double*>(ctx.m.y),
                static_cast<const double*>(ctx.m.z),
                static_cast<const double*>(ctx.work.x),
                static_cast<const double*>(ctx.work.y),
                static_cast<const double*>(ctx.work.z),
                static_cast<double*>(rhs_out.x),
                static_cast<double*>(rhs_out.y),
                static_cast<double*>(rhs_out.z),
                n, gamma_bar, alpha, ctx.disable_precession ? 1 : 0,
                stt, sot,
                ctx.alpha_field, ctx.gamma);
            context_note_local_pipeline_unfused_rhs(ctx);
            fullmag_fdm_note_llg_rhs_torque_device_launch(
                ctx, "RK4 fp64 LLG RHS launch");
        }
    }
    if (!context_evaluate_gpu_transport_rhs(
            ctx, ctx.m, evaluation_time,
            ctx.gpu_transport_active_attempt_id, stage_id)) return false;
    if (!launch_add_gpu_transport_torque_fp64(ctx, ctx.m, rhs_out)) return false;
    if (!elastodynamics::elasto_add_barnett_torque_fp64(ctx, ctx.m, rhs_out, nullptr)) return false;
    if (poll_interrupt(ctx)) {
        abort_step_after_interrupt(ctx, false);
        return false;
    }
    return true;
}

/* ── Full RK4 step ── */

__global__ void rk4_elasto_scale_buf_kernel(double * __restrict__ buf, uint64_t len, double scale) {
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < len) buf[i] *= scale;
}

void launch_rk4_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats) {
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + 255) / 256;

    double alpha = ctx.alpha;
    double gamma_bar = ctx.gamma / (1.0 + alpha * alpha);
    const double step_start_time = ctx.current_time;

    // Save original m
    copy_field_d2d(ctx.tmp, ctx.m, ctx.cell_count);

    if (ctx.elasto_ws != nullptr) {
        auto *ws = ctx.elasto_ws;
        if (!elastodynamics::elasto_snapshot_state_to_pre_step(ctx, nullptr)) return;
        if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, step_start_time, false, nullptr)) return;
        } else {
            if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.tmp, ws->d_hermite_m0, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, nullptr) ||
                !elastodynamics::elasto_compute_h_mel_and_energies(ctx, step_start_time, true, nullptr)) {
                return;
            }
        }
    }

    // Stage 1: k1 = RHS(m0)
    if (!compute_rhs_into(ctx, ctx.k1, n, grid, gamma_bar, alpha,
                          step_start_time, 1)) return;
    if (abort_step_from_tmp(ctx, false)) return;

    // Stage 2: m2 = normalize(m0 + 0.5*dt*k1), k2 = RHS(m2)
    rk4_stage_kernel<<<grid, 256>>>(
        static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
        static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
        static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
        n, 0.5 * dt);
    if (ctx.elasto_ws != nullptr) {
        auto *ws = ctx.elasto_ws;
        if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, step_start_time + 0.5 * dt, false, nullptr)) return;
        } else {
            if (ws->has_any_barnett && ws->d_cell_dm_dt != nullptr) {
                if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k1, ws->d_cell_dm_dt, nullptr)) return;
                ws->has_dm_dt = true;
            }
            if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_stage_b, nullptr) ||
                !elastodynamics::elasto_advance_stage_subcycled(
                    ctx, step_start_time, 0.5 * dt, ws->d_hermite_m0, ws->d_cell_m_stage_b, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, nullptr) ||
                !elastodynamics::elasto_compute_h_mel_and_energies(ctx, step_start_time + 0.5 * dt, true, nullptr)) {
                return;
            }
        }
    }
    if (!compute_rhs_into(ctx, ctx.k2, n, grid, gamma_bar, alpha,
                          step_start_time + 0.5 * dt, 2)) return;
    if (abort_step_from_tmp(ctx, false)) return;

    // Stage 3: m3 = normalize(m0 + 0.5*dt*k2), k3 = RHS(m3)
    rk4_stage_kernel<<<grid, 256>>>(
        static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
        static_cast<const double*>(ctx.k2.x), static_cast<const double*>(ctx.k2.y), static_cast<const double*>(ctx.k2.z),
        static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
        n, 0.5 * dt);
    if (ctx.elasto_ws != nullptr) {
        auto *ws = ctx.elasto_ws;
        if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, step_start_time + 0.5 * dt, false, nullptr)) return;
        } else {
            if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_stage_a, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, nullptr) ||
                !elastodynamics::elasto_compute_h_mel_and_energies(ctx, step_start_time + 0.5 * dt, true, nullptr)) {
                return;
            }
        }
    }
    if (!compute_rhs_into(ctx, ctx.k3, n, grid, gamma_bar, alpha,
                          step_start_time + 0.5 * dt, 3)) return;
    if (abort_step_from_tmp(ctx, false)) return;

    // Stage 4: m4 = normalize(m0 + dt*k3), k4 = RHS(m4)
    rk4_stage_kernel<<<grid, 256>>>(
        static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
        static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
        static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
        n, dt);
    if (ctx.elasto_ws != nullptr) {
        auto *ws = ctx.elasto_ws;
        if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, context_step_end_time(ctx, step_start_time, dt), false, nullptr)) return;
        } else {
            if (ws->has_any_barnett && ws->d_cell_dm_dt != nullptr) {
                if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k3, ws->d_cell_dm_dt, nullptr)) return;
                ws->has_dm_dt = true;
            }
            if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_stage_b, nullptr) ||
                !elastodynamics::elasto_advance_stage_subcycled(
                    ctx, step_start_time + 0.5 * dt, 0.5 * dt, ws->d_cell_m_stage_a, ws->d_cell_m_stage_b, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, nullptr) ||
                !elastodynamics::elasto_compute_h_mel_and_energies(ctx, context_step_end_time(ctx, step_start_time, dt), true, nullptr)) {
                return;
            }
        }
    }
    {
        const IncomingRegionalPulse incoming(ctx);
        if (!compute_rhs_into(ctx, ctx.k4, n, grid, gamma_bar, alpha,
                              context_step_end_time(ctx, step_start_time, dt), 4)) return;
    }
    if (abort_step_from_tmp(ctx, false)) return;

    // Final: m_new = normalize(m0 + dt/6*(k1 + 2k2 + 2k3 + k4))
    rk4_combine_kernel<<<grid, 256>>>(
        static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
        static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
        static_cast<const double*>(ctx.k2.x), static_cast<const double*>(ctx.k2.y), static_cast<const double*>(ctx.k2.z),
        static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
        static_cast<const double*>(ctx.k4.x), static_cast<const double*>(ctx.k4.y), static_cast<const double*>(ctx.k4.z),
        static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
        n, dt / 6.0);
    launch_project_frozen_fp64(ctx, nullptr);
    if (abort_step_from_tmp(ctx, false)) return;

    if (ctx.elasto_ws != nullptr) {
        auto *ws = ctx.elasto_ws;
        if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, context_step_end_time(ctx, step_start_time, dt), false, nullptr)) return;
        } else {
            const uint32_t m3_blocks = static_cast<uint32_t>((3u * ws->n_cells + 255u) / 256u);
            if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k1, ws->d_hermite_h_dm0, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_hermite_m1, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k4, ws->d_hermite_h_dm1, nullptr)) return;
            rk4_elasto_scale_buf_kernel<<<m3_blocks, 256u>>>(ws->d_hermite_h_dm0, 3u * ws->n_cells, dt);
            rk4_elasto_scale_buf_kernel<<<m3_blocks, 256u>>>(ws->d_hermite_h_dm1, 3u * ws->n_cells, dt);
            constexpr double c_rk4[2] = {0.0, 1.0};
            double eta_u = 0.0;
            if (!elastodynamics::elasto_advance_hermite_corrector_on_stages(
                    ctx, step_start_time, dt, c_rk4, 2u,
                    ws->d_hermite_m0, ws->d_hermite_h_dm0,
                    ws->d_hermite_m1, ws->d_hermite_h_dm1,
                    ws->adaptive_u_atol_m, ws->adaptive_u_rtol, eta_u, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, nullptr) ||
                !elastodynamics::elasto_compute_h_mel_and_energies(ctx, context_step_end_time(ctx, step_start_time, dt), true, nullptr)) return;
        }
    }

    // Close the transport transaction on the final accepted magnetization for
    // every stats mode.  The diagnostic branch below only consumes this view.
    if (!context_evaluate_gpu_transport_rhs(
            ctx, ctx.m, context_step_end_time(ctx, step_start_time, dt),
            ctx.gpu_transport_active_attempt_id, 5,
            GpuTransportStageRole::EndpointCandidate)) return;

    context_stage_accepted_step(ctx, dt);

    const bool fill_control_stats = fullmag_fdm_should_fill_control_stats(ctx);
    if (!fullmag_fdm_should_fill_step_stats(ctx) && !fill_control_stats) {
        if (!context_complete_gpu_transport_rhs(ctx)) return;
        fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt);
        return;
    }
    if (fill_control_stats) {
        if (!context_complete_gpu_transport_rhs(ctx)) return;
        if (context_fill_current_stats(ctx, stats)) {
            stats->dt_seconds = dt;
            stats->suggested_next_dt = 0.0;
        }
        return;
    }

    // Diagnostics on accepted state
    if (ctx.enable_exchange) launch_exchange_field_fp64(ctx);
    if (ctx.enable_demag)    launch_demag_field_fp64(ctx);
    launch_effective_field_fp64(ctx, ctx.pending_time);

    double e_ex = ctx.enable_exchange ? launch_exchange_energy_fp64(ctx) : 0.0;
    double e_demag = launch_demag_energy_fp64(ctx);
    double e_ext = launch_external_energy_fp64(ctx);
    double e_aniso = reduce_uniaxial_anisotropy_energy_fp64(ctx);
    double e_cubic = reduce_cubic_anisotropy_energy_fp64(ctx);
    double e_dmi = reduce_dmi_energy_fp64(ctx);
    double e_mel = reduce_magnetoelastic_energy_fp64(ctx);
    double e_el = 0.0, e_kin_el = 0.0;
    if (ctx.elasto_ws != nullptr) {
        double res = 0.0, max_u = 0.0, max_eps = 0.0;
        elastodynamics::elasto_get_scalars(ctx, e_el, e_kin_el, e_mel, res, max_u, max_eps);
    }
    double max_h_eff = reduce_max_norm_fp64(ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
    double max_h_demag = ctx.enable_demag
        ? reduce_max_norm_fp64(ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z, ctx.cell_count)
        : 0.0;

    // Max |m × H_eff| — native torque metric (A/m)
    double max_torque = reduce_max_cross_norm_fp64(ctx,
        ctx.m.x, ctx.m.y, ctx.m.z,
        ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);

    // Max |dm/dt| — compute RHS from the already evaluated accepted state.
    SttParams diag_stt{};
    if (!context_stt_params_at_stage_time(
            ctx, ctx.pending_time, SlonczewskiEventLimit::LeftLimit, diag_stt)) {
        return;
    }
    llg_rhs_fp64_kernel<<<grid, 256>>>(
        static_cast<const double*>(ctx.m.x),
        static_cast<const double*>(ctx.m.y),
        static_cast<const double*>(ctx.m.z),
        static_cast<const double*>(ctx.work.x),
        static_cast<const double*>(ctx.work.y),
        static_cast<const double*>(ctx.work.z),
        static_cast<double*>(ctx.k1.x),
        static_cast<double*>(ctx.k1.y),
        static_cast<double*>(ctx.k1.z),
        n, gamma_bar, alpha, ctx.disable_precession ? 1 : 0,
        diag_stt, sot_params_from_ctx(ctx),
        ctx.alpha_field, ctx.gamma);
    fullmag_fdm_note_llg_rhs_torque_device_launch(ctx, "RK4 fp64 LLG RHS launch");
    if (!launch_add_gpu_transport_torque_fp64(ctx, ctx.m, ctx.k1)) return;
    if (!elastodynamics::elasto_add_barnett_torque_fp64(ctx, ctx.m, ctx.k1, nullptr)) return;
    double max_dm_dt = reduce_max_norm_fp64(ctx, ctx.k1.x, ctx.k1.y, ctx.k1.z, ctx.cell_count);

    stats->step = ctx.pending_step_count;
    stats->time_seconds = ctx.pending_time;
    stats->dt_seconds = dt;
    stats->exchange_energy_joules = e_ex;
    stats->demag_energy_joules = e_demag;
    stats->external_energy_joules = e_ext;
    stats->anisotropy_energy_joules = e_aniso;
    stats->cubic_energy_joules = e_cubic;
    stats->dmi_energy_joules = e_dmi;
    stats->total_energy_joules = e_ex + e_demag + e_ext + e_aniso + e_cubic + e_dmi + e_mel + e_el + e_kin_el;
    stats->max_effective_field_amplitude = max_h_eff;
    stats->max_demag_field_amplitude = max_h_demag;
    stats->max_rhs_amplitude = max_dm_dt;
    stats->max_torque_Apm = max_torque;
}

} // namespace fdm
} // namespace fullmag
