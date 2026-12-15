/*
 * llg_rk4_fp32.cu — GPU single-precision classical RK4 (fixed step).
 *
 * Same semantics as llg_rk4_fp64.cu but with fp32 state and computation.
 * Diagnostics (energy, max norms) use fp64 accumulators.
 */

#include "context.hpp"
#include "fsal_policy.hpp"

#include <cuda_runtime.h>
#include <cmath>

namespace fullmag {
namespace fdm {

// External declarations — fp32 variants
extern void launch_exchange_field_fp32(Context &ctx);
extern void launch_demag_field_fp32(Context &ctx);
extern void launch_effective_field_fp32(Context &ctx, double evaluation_time);
extern bool launch_effective_field_and_base_llg_rhs_fp32(
    Context &ctx, double evaluation_time, DeviceVectorField &rhs_out,
    cudaStream_t stream);
extern double launch_exchange_energy_fp32(Context &ctx);
extern double launch_demag_energy_fp32(Context &ctx);
extern double launch_external_energy_fp32(Context &ctx);
extern double reduce_uniaxial_anisotropy_energy_fp32(Context &ctx);
extern double reduce_cubic_anisotropy_energy_fp32(Context &ctx);
extern double reduce_dmi_energy_fp32(Context &ctx);
extern double reduce_magnetoelastic_energy_fp32(Context &ctx);
extern double reduce_max_norm_fp32(Context &ctx, const void *vx, const void *vy, const void *vz, uint64_t n);
extern double reduce_max_cross_norm_fp32(Context &ctx,
    const void *ax, const void *ay, const void *az,
    const void *bx, const void *by, const void *bz, uint64_t n);
extern void launch_project_frozen_fp32(Context &ctx, cudaStream_t stream);

// Reuse the LLG RHS kernel declared in llg_fp32.cu
extern __global__ void llg_rhs_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ hx, const float * __restrict__ hy, const float * __restrict__ hz,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float gamma_bar, float alpha, int disable_precession, SttParams stt, SotParams sot,
    const double * __restrict__ alpha_field, double gamma);

/* ── Stage kernel: y = normalize(m0 + dt * a * k) ── */

__global__ void rk4_stage_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ kx, const float * __restrict__ ky, const float * __restrict__ kz,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float dt_a)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    float px = mx[idx] + dt_a * kx[idx];
    float py = my[idx] + dt_a * ky[idx];
    float pz = mz[idx] + dt_a * kz[idx];

    float norm = sqrtf(px * px + py * py + pz * pz);
    float inv = (norm > 0.0f) ? 1.0f / norm : 0.0f;
    out_x[idx] = px * inv;
    out_y[idx] = py * inv;
    out_z[idx] = pz * inv;
}

/* ── Final combination: m_new = normalize(m0 + dt/6*(k1 + 2*k2 + 2*k3 + k4)) ── */

__global__ void rk4_combine_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    const float * __restrict__ k2x, const float * __restrict__ k2y, const float * __restrict__ k2z,
    const float * __restrict__ k3x, const float * __restrict__ k3y, const float * __restrict__ k3z,
    const float * __restrict__ k4x, const float * __restrict__ k4y, const float * __restrict__ k4z,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float dt_sixth)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    float px = mx[idx] + dt_sixth * (k1x[idx] + 2.0f*k2x[idx] + 2.0f*k3x[idx] + k4x[idx]);
    float py = my[idx] + dt_sixth * (k1y[idx] + 2.0f*k2y[idx] + 2.0f*k3y[idx] + k4y[idx]);
    float pz = mz[idx] + dt_sixth * (k1z[idx] + 2.0f*k2z[idx] + 2.0f*k3z[idx] + k4z[idx]);

    float norm = sqrtf(px * px + py * py + pz * pz);
    float inv = (norm > 0.0f) ? 1.0f / norm : 0.0f;
    out_x[idx] = px * inv;
    out_y[idx] = py * inv;
    out_z[idx] = pz * inv;
}

/* ── Copy vector field (fp32) ── */

static void copy_field_d2d_fp32(DeviceVectorField &dst, const DeviceVectorField &src, uint64_t n) {
    size_t bytes = n * sizeof(float);
    cudaMemcpy(dst.x, src.x, bytes, cudaMemcpyDeviceToDevice);
    cudaMemcpy(dst.y, src.y, bytes, cudaMemcpyDeviceToDevice);
    cudaMemcpy(dst.z, src.z, bytes, cudaMemcpyDeviceToDevice);
}

/* ── Compute fields + LLG RHS (fp32) ── */

static bool compute_rhs_into_fp32(Context &ctx, DeviceVectorField &rhs_out,
    int n, int grid, float gamma_bar, float alpha, double evaluation_time)
{
    launch_project_frozen_fp32(ctx, nullptr);
    if (ctx.enable_exchange) {
        launch_exchange_field_fp32(ctx);
        if (poll_interrupt(ctx)) {
            abort_step_after_interrupt(ctx, false);
            return false;
        }
    }
    if (ctx.enable_demag) {
        launch_demag_field_fp32(ctx);
        if (poll_interrupt(ctx)) {
            abort_step_after_interrupt(ctx, false);
            return false;
        }
    }
    const bool fuse_local_pipeline =
        !ctx.local_pipeline_force_unfused_for_testing &&
        !ctx.has_zhang_li_stt && !ctx.has_slonczewski_stt && !ctx.has_sot;
    if (fuse_local_pipeline) {
        if (!launch_effective_field_and_base_llg_rhs_fp32(
                ctx, evaluation_time, rhs_out, nullptr)) return false;
    } else {
        launch_effective_field_fp32(ctx, evaluation_time);
        if (poll_interrupt(ctx)) {
            abort_step_after_interrupt(ctx, false);
            return false;
        }
        llg_rhs_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.m.x),
            static_cast<const float*>(ctx.m.y),
            static_cast<const float*>(ctx.m.z),
            static_cast<const float*>(ctx.work.x),
            static_cast<const float*>(ctx.work.y),
            static_cast<const float*>(ctx.work.z),
            static_cast<float*>(rhs_out.x),
            static_cast<float*>(rhs_out.y),
            static_cast<float*>(rhs_out.z),
            n, gamma_bar, alpha, ctx.disable_precession ? 1 : 0,
            stt_params_from_ctx(ctx), sot_params_from_ctx(ctx),
            ctx.alpha_field, ctx.gamma);
        context_note_local_pipeline_unfused_rhs(ctx);
        fullmag_fdm_note_llg_rhs_torque_device_launch(
            ctx, "RK4 fp32 LLG RHS launch");
    }
    if (poll_interrupt(ctx)) {
        abort_step_after_interrupt(ctx, false);
        return false;
    }
    return true;
}

/* ── Full RK4 step (fp32) ── */

void launch_rk4_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats) {
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + 255) / 256;

    float alpha_f = static_cast<float>(ctx.alpha);
    float gamma_bar_f = static_cast<float>(ctx.gamma / (1.0 + ctx.alpha * ctx.alpha));
    float dt_f = static_cast<float>(dt);
    const double step_start_time = ctx.current_time;

    // Save original m
    copy_field_d2d_fp32(ctx.tmp, ctx.m, ctx.cell_count);

    // Stage 1: k1 = RHS(m0)
    if (!compute_rhs_into_fp32(ctx, ctx.k1, n, grid, gamma_bar_f, alpha_f,
                               step_start_time)) return;
    if (abort_step_from_tmp(ctx, false)) return;

    // Stage 2: m2 = normalize(m0 + 0.5*dt*k1), k2 = RHS(m2)
    rk4_stage_fp32_kernel<<<grid, 256>>>(
        static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
        static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
        static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
        n, 0.5f * dt_f);
    if (!compute_rhs_into_fp32(ctx, ctx.k2, n, grid, gamma_bar_f, alpha_f,
                               step_start_time + 0.5 * dt)) return;
    if (abort_step_from_tmp(ctx, false)) return;

    // Stage 3: m3 = normalize(m0 + 0.5*dt*k2), k3 = RHS(m3)
    rk4_stage_fp32_kernel<<<grid, 256>>>(
        static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
        static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
        static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
        n, 0.5f * dt_f);
    if (!compute_rhs_into_fp32(ctx, ctx.k3, n, grid, gamma_bar_f, alpha_f,
                               step_start_time + 0.5 * dt)) return;
    if (abort_step_from_tmp(ctx, false)) return;

    // Stage 4: m4 = normalize(m0 + dt*k3), k4 = RHS(m4)
    rk4_stage_fp32_kernel<<<grid, 256>>>(
        static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
        static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
        static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
        n, dt_f);
    {
        const IncomingRegionalPulse incoming(ctx);
        if (!compute_rhs_into_fp32(ctx, ctx.k4, n, grid, gamma_bar_f, alpha_f,
                                   context_step_end_time(ctx, step_start_time, dt))) return;
    }
    if (abort_step_from_tmp(ctx, false)) return;

    // Final: m_new = normalize(m0 + dt/6*(k1 + 2k2 + 2k3 + k4))
    rk4_combine_fp32_kernel<<<grid, 256>>>(
        static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
        static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
        static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
        static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
        static_cast<const float*>(ctx.k4.x), static_cast<const float*>(ctx.k4.y), static_cast<const float*>(ctx.k4.z),
        static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
        n, dt_f / 6.0f);
    launch_project_frozen_fp32(ctx, nullptr);
    if (abort_step_from_tmp(ctx, false)) return;

    context_stage_accepted_step(ctx, dt);

    const bool fill_control_stats = fullmag_fdm_should_fill_control_stats(ctx);
    if (!fullmag_fdm_should_fill_step_stats(ctx) && !fill_control_stats) {
        fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt);
        return;
    }
    if (fill_control_stats) {
        if (context_fill_current_stats(ctx, stats)) {
            stats->dt_seconds = dt;
            stats->suggested_next_dt = 0.0;
        }
        return;
    }

    // Diagnostics (fp64 accumulators)
    if (ctx.enable_exchange) launch_exchange_field_fp32(ctx);
    if (ctx.enable_demag)    launch_demag_field_fp32(ctx);
    launch_effective_field_fp32(ctx, ctx.pending_time);

    double e_ex = ctx.enable_exchange ? launch_exchange_energy_fp32(ctx) : 0.0;
    double e_demag = launch_demag_energy_fp32(ctx);
    double e_ext = launch_external_energy_fp32(ctx);
    double e_aniso = reduce_uniaxial_anisotropy_energy_fp32(ctx);
    double e_cubic = reduce_cubic_anisotropy_energy_fp32(ctx);
    double e_dmi = reduce_dmi_energy_fp32(ctx);
    double e_mel = reduce_magnetoelastic_energy_fp32(ctx);
    double max_h_eff = reduce_max_norm_fp32(ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
    double max_h_demag = ctx.enable_demag
        ? reduce_max_norm_fp32(ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z, ctx.cell_count)
        : 0.0;

    // Max |m × H_eff| — native torque metric (A/m)
    double max_torque = reduce_max_cross_norm_fp32(ctx,
        ctx.m.x, ctx.m.y, ctx.m.z,
        ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);

    llg_rhs_fp32_kernel<<<grid, 256>>>(
        static_cast<const float*>(ctx.m.x), static_cast<const float*>(ctx.m.y), static_cast<const float*>(ctx.m.z),
        static_cast<const float*>(ctx.work.x), static_cast<const float*>(ctx.work.y), static_cast<const float*>(ctx.work.z),
        static_cast<float*>(ctx.k1.x), static_cast<float*>(ctx.k1.y), static_cast<float*>(ctx.k1.z),
        n, gamma_bar_f, alpha_f, ctx.disable_precession ? 1 : 0,
        stt_params_from_ctx(ctx), sot_params_from_ctx(ctx),
            ctx.alpha_field, ctx.gamma);
    fullmag_fdm_note_llg_rhs_torque_device_launch(ctx, "RK4 fp32 LLG RHS launch");
    double max_dm_dt = reduce_max_norm_fp32(ctx, ctx.k1.x, ctx.k1.y, ctx.k1.z, ctx.cell_count);

    stats->step = ctx.pending_step_count;
    stats->time_seconds = ctx.pending_time;
    stats->dt_seconds = dt;
    stats->exchange_energy_joules = e_ex;
    stats->demag_energy_joules = e_demag;
    stats->external_energy_joules = e_ext;
    stats->anisotropy_energy_joules = e_aniso;
    stats->cubic_energy_joules = e_cubic;
    stats->dmi_energy_joules = e_dmi;
    stats->total_energy_joules = e_ex + e_demag + e_ext + e_aniso + e_cubic + e_dmi + e_mel;
    stats->max_effective_field_amplitude = max_h_eff;
    stats->max_demag_field_amplitude = max_h_demag;
    stats->max_rhs_amplitude = max_dm_dt;
    stats->max_torque_Apm = max_torque;
}

} // namespace fdm
} // namespace fullmag
