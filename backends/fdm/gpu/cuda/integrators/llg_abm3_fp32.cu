/*
 * llg_abm3_fp32.cu — GPU single-precision Adams–Bashforth–Moulton 3rd order.
 *
 * Same semantics as llg_abm3_fp64.cu but with fp32 state and computation.
 * Diagnostics use fp64 accumulators.
 */

#include "context.hpp"
#include "fsal_policy.hpp"

#include <cuda_runtime.h>
#include <cmath>

namespace fullmag {
namespace fdm {

extern void launch_exchange_field_fp32(Context &ctx);
extern void launch_demag_field_fp32(Context &ctx);
extern void launch_effective_field_fp32(Context &ctx, double evaluation_time);
extern bool launch_effective_field_and_base_llg_rhs_fp32(
    Context &ctx, double evaluation_time, DeviceVectorField &rhs_out,
    cudaStream_t stream);
extern void reduce_step_stats_fp32(
    Context &ctx, double dt, const DeviceVectorField &rhs_field, fullmag_fdm_step_stats *stats);
extern void launch_project_frozen_fp32(Context &ctx, cudaStream_t stream);

extern __global__ void llg_rhs_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ hx, const float * __restrict__ hy, const float * __restrict__ hz,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float gamma_bar, float alpha, int disable_precession, SttParams stt, SotParams sot,
    const double * __restrict__ alpha_field, double gamma);

extern __global__ void heun_predictor_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    float * __restrict__ tmp_x, float * __restrict__ tmp_y, float * __restrict__ tmp_z,
    int n, float dt);

extern __global__ void heun_corrector_fp32_kernel(
    float * __restrict__ mx, float * __restrict__ my, float * __restrict__ mz,
    const float * __restrict__ orig_x, const float * __restrict__ orig_y, const float * __restrict__ orig_z,
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    const float * __restrict__ k2x, const float * __restrict__ k2y, const float * __restrict__ k2z,
    int n, float half_dt);

__global__ void abm3_predictor_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ fn_x, const float * __restrict__ fn_y, const float * __restrict__ fn_z,
    const float * __restrict__ fn1_x, const float * __restrict__ fn1_y, const float * __restrict__ fn1_z,
    const float * __restrict__ fn2_x, const float * __restrict__ fn2_y, const float * __restrict__ fn2_z,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float dt)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    float sx = (23.0f/12.0f)*fn_x[idx] - (16.0f/12.0f)*fn1_x[idx] + (5.0f/12.0f)*fn2_x[idx];
    float sy = (23.0f/12.0f)*fn_y[idx] - (16.0f/12.0f)*fn1_y[idx] + (5.0f/12.0f)*fn2_y[idx];
    float sz = (23.0f/12.0f)*fn_z[idx] - (16.0f/12.0f)*fn1_z[idx] + (5.0f/12.0f)*fn2_z[idx];
    float px = mx[idx] + dt * sx, py = my[idx] + dt * sy, pz = mz[idx] + dt * sz;
    float norm = sqrtf(px*px + py*py + pz*pz);
    float inv = (norm > 0.0f) ? 1.0f / norm : 0.0f;
    out_x[idx] = px * inv; out_y[idx] = py * inv; out_z[idx] = pz * inv;
}

__global__ void abm3_corrector_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ fs_x, const float * __restrict__ fs_y, const float * __restrict__ fs_z,
    const float * __restrict__ fn_x, const float * __restrict__ fn_y, const float * __restrict__ fn_z,
    const float * __restrict__ fn1_x, const float * __restrict__ fn1_y, const float * __restrict__ fn1_z,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float dt)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    float cx = (5.0f/12.0f)*fs_x[idx] + (8.0f/12.0f)*fn_x[idx] - (1.0f/12.0f)*fn1_x[idx];
    float cy = (5.0f/12.0f)*fs_y[idx] + (8.0f/12.0f)*fn_y[idx] - (1.0f/12.0f)*fn1_y[idx];
    float cz = (5.0f/12.0f)*fs_z[idx] + (8.0f/12.0f)*fn_z[idx] - (1.0f/12.0f)*fn1_z[idx];
    float px = mx[idx] + dt * cx, py = my[idx] + dt * cy, pz = mz[idx] + dt * cz;
    float norm = sqrtf(px*px + py*py + pz*pz);
    float inv = (norm > 0.0f) ? 1.0f / norm : 0.0f;
    out_x[idx] = px * inv; out_y[idx] = py * inv; out_z[idx] = pz * inv;
}

static void abm3_copy_m_to_tmp_async_fp32(Context &ctx, size_t bytes) {
    const cudaStream_t stream = context_orchestration_stream(ctx);
    cudaMemcpyAsync(ctx.tmp.x, ctx.m.x, bytes, cudaMemcpyDeviceToDevice, stream);
    cudaMemcpyAsync(ctx.tmp.y, ctx.m.y, bytes, cudaMemcpyDeviceToDevice, stream);
    cudaMemcpyAsync(ctx.tmp.z, ctx.m.z, bytes, cudaMemcpyDeviceToDevice, stream);
}

static void abm3_rotate_history_swap_fp32(Context &ctx) {
    // Zero-copy pointer rotation across identically allocated device fields:
    //   abm_f_n2 <- abm_f_n1 <- abm_f_n <- k1 (accepted endpoint RHS)
    //   k1       <- recycled old abm_f_n2
    const DeviceVectorField recycled = ctx.abm_f_n2;
    ctx.abm_f_n2 = ctx.abm_f_n1;
    ctx.abm_f_n1 = ctx.abm_f_n;
    ctx.abm_f_n  = ctx.k1;
    ctx.k1       = recycled;
}

static bool compute_abm3_rhs_fp32(
    Context &ctx,
    DeviceVectorField &rhs_out,
    int n,
    int grid,
    float gamma_bar,
    float alpha,
    double evaluation_time)
{
    if (ctx.enable_exchange) launch_exchange_field_fp32(ctx);
    if (ctx.enable_demag) launch_demag_field_fp32(ctx);
    const bool fuse_local_pipeline =
        !ctx.local_pipeline_force_unfused_for_testing &&
        !ctx.has_zhang_li_stt && !ctx.has_slonczewski_stt && !ctx.has_sot;
    if (fuse_local_pipeline) {
        if (!launch_effective_field_and_base_llg_rhs_fp32(
                ctx, evaluation_time, rhs_out, nullptr)) return false;
    } else {
        launch_effective_field_fp32(ctx, evaluation_time);
        if (abort_step_from_tmp(ctx, false)) return false;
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
            ctx, "ABM3 fp32 LLG RHS launch");
    }
    return !abort_step_from_tmp(ctx, false);
}

static void abm3_fill_diagnostics_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats) {
    if (fullmag_fdm_should_fill_control_stats(ctx)) {
        if (context_fill_current_stats(ctx, stats)) {
            stats->dt_seconds = dt;
            stats->suggested_next_dt = 0.0;
        }
        return;
    }
    if (!fullmag_fdm_should_fill_step_stats(ctx)) {
        fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt);
        return;
    }

    // Endpoint fields (h_ex, h_demag, work/H_eff) were computed on the exact
    // accepted state during the final endpoint RHS evaluation into ctx.k1 and
    // published into endpoint_field_cache; reduce all stats in one batched D2H.
    reduce_step_stats_fp32(ctx, dt, ctx.abm_f_n, stats);
}

void launch_abm3_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats) {
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + 255) / 256;
    float alpha_f = static_cast<float>(ctx.alpha);
    float gamma_bar_f = static_cast<float>(ctx.gamma / (1.0 + ctx.alpha * ctx.alpha));
    float dt_f = static_cast<float>(dt);
    const double step_start_time = ctx.current_time;
    launch_project_frozen_fp32(ctx, nullptr);

    if (ctx.abm_last_dt > 0.0 && fabs(dt - ctx.abm_last_dt) / ctx.abm_last_dt > 0.1) {
        ctx.abm_startup = 0;
    }

    if (ctx.abm_startup < 3) {
        size_t bytes = ctx.cell_count * sizeof(float);
        abm3_copy_m_to_tmp_async_fp32(ctx, bytes);

        if (!compute_abm3_rhs_fp32(
                ctx, ctx.k1, n, grid, gamma_bar_f, alpha_f,
                step_start_time)) return;

        heun_predictor_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f);
        launch_project_frozen_fp32(ctx, nullptr);
        if (abort_step_from_tmp(ctx, false)) return;

        if (!compute_abm3_rhs_fp32(
                ctx, ctx.h_ex, n, grid, gamma_bar_f, alpha_f,
                context_step_end_time(ctx, step_start_time, dt))) return;

        heun_corrector_fp32_kernel<<<grid, 256>>>(
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.h_ex.x), static_cast<const float*>(ctx.h_ex.y), static_cast<const float*>(ctx.h_ex.z),
            n, 0.5f * dt_f);
        launch_project_frozen_fp32(ctx, nullptr);
        if (abort_step_from_tmp(ctx, false)) return;

        if (!compute_abm3_rhs_fp32(
                ctx, ctx.k1, n, grid, gamma_bar_f, alpha_f,
                context_step_end_time(ctx, step_start_time, dt))) return;

        context_stage_accepted_step(ctx, dt);
        context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
        abm3_rotate_history_swap_fp32(ctx);

        ctx.abm_startup++;
        ctx.abm_last_dt = dt;
        abm3_fill_diagnostics_fp32(ctx, dt, stats);
        return;
    }

    size_t bytes = ctx.cell_count * sizeof(float);
    abm3_copy_m_to_tmp_async_fp32(ctx, bytes);

    abm3_predictor_fp32_kernel<<<grid, 256>>>(
        static_cast<const float*>(ctx.m.x), static_cast<const float*>(ctx.m.y), static_cast<const float*>(ctx.m.z),
        static_cast<const float*>(ctx.abm_f_n.x), static_cast<const float*>(ctx.abm_f_n.y), static_cast<const float*>(ctx.abm_f_n.z),
        static_cast<const float*>(ctx.abm_f_n1.x), static_cast<const float*>(ctx.abm_f_n1.y), static_cast<const float*>(ctx.abm_f_n1.z),
        static_cast<const float*>(ctx.abm_f_n2.x), static_cast<const float*>(ctx.abm_f_n2.y), static_cast<const float*>(ctx.abm_f_n2.z),
        static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
        n, dt_f);
    launch_project_frozen_fp32(ctx, nullptr);
    if (abort_step_from_tmp(ctx, false)) return;

    if (!compute_abm3_rhs_fp32(
            ctx, ctx.k1, n, grid, gamma_bar_f, alpha_f,
            context_step_end_time(ctx, step_start_time, dt))) return;

    abm3_corrector_fp32_kernel<<<grid, 256>>>(
        static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
        static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
        static_cast<const float*>(ctx.abm_f_n.x), static_cast<const float*>(ctx.abm_f_n.y), static_cast<const float*>(ctx.abm_f_n.z),
        static_cast<const float*>(ctx.abm_f_n1.x), static_cast<const float*>(ctx.abm_f_n1.y), static_cast<const float*>(ctx.abm_f_n1.z),
        static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
        n, dt_f);
    launch_project_frozen_fp32(ctx, nullptr);
    if (abort_step_from_tmp(ctx, false)) return;

    if (!compute_abm3_rhs_fp32(
            ctx, ctx.k1, n, grid, gamma_bar_f, alpha_f,
            context_step_end_time(ctx, step_start_time, dt))) return;
    context_stage_accepted_step(ctx, dt);
    context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
    abm3_rotate_history_swap_fp32(ctx);
    ctx.abm_last_dt = dt;

    abm3_fill_diagnostics_fp32(ctx, dt, stats);
}

} // namespace fdm
} // namespace fullmag
