/*
 * llg_dp45_fp32.cu — GPU single-precision Dormand–Prince 5(4) with FSAL.
 *
 * Same semantics as llg_dp45_fp64.cu but with fp32 state and computation.
 * Error estimation and adaptive dt control use fp64 accumulators.
 */

#include "context.hpp"
#include "../elastodynamics/elastodynamics_gpu.hpp"
#include "../runtime/adaptive_controller.cuh"
#include "../runtime/adaptive_metrics.cuh"
#include "fsal_policy.hpp"

#include <cuda_runtime.h>
#include <cmath>
#include <cfloat>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);
extern void launch_exchange_field_fp32(Context &ctx);
extern void launch_exchange_field_fp32(Context &ctx, cudaStream_t stream);
extern void launch_demag_field_fp32(Context &ctx);
extern void launch_effective_field_fp32(Context &ctx, double evaluation_time);
extern void launch_effective_field_fp32(
    Context &ctx, double evaluation_time, cudaStream_t stream);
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
extern AdaptiveErrorPolicy reduce_adaptive_error_policy(
    Context &ctx,
    double *device_values,
    uint64_t n,
    uint64_t metric_stride,
    double dt,
    double exponent);

extern __global__ void llg_rhs_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ hx, const float * __restrict__ hy, const float * __restrict__ hz,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float gamma_bar, float alpha, int disable_precession, SttParams stt, SotParams sot,
    const double * __restrict__ alpha_field, double gamma);

constexpr float A21 = 1.0f / 5.0f;
constexpr float A31 = 3.0f / 40.0f;
constexpr float A32 = 9.0f / 40.0f;
constexpr float A41 = 44.0f / 45.0f;
constexpr float A42 = -56.0f / 15.0f;
constexpr float A43 = 32.0f / 9.0f;
constexpr float A51 = 19372.0f / 6561.0f;
constexpr float A52 = -25360.0f / 2187.0f;
constexpr float A53 = 64448.0f / 6561.0f;
constexpr float A54 = -212.0f / 729.0f;
constexpr float A61 = 9017.0f / 3168.0f;
constexpr float A62 = -355.0f / 33.0f;
constexpr float A63 = 46732.0f / 5247.0f;
constexpr float A64 = 49.0f / 176.0f;
constexpr float A65 = -5103.0f / 18656.0f;
constexpr float B1 = 35.0f / 384.0f;
constexpr float B3 = 500.0f / 1113.0f;
constexpr float B4 = 125.0f / 192.0f;
constexpr float B5 = -2187.0f / 6784.0f;
constexpr float B6 = 11.0f / 84.0f;

/* ── Stage kernels (fp32) ── */

__global__ void dp45_rk_stage_1_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float host_dt, float a1,
    const AdaptiveDeviceControl *adaptive_control)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const float dt = adaptive_attempt_dt(adaptive_control, host_dt);
    float px = mx[idx] + dt * a1 * k1x[idx];
    float py = my[idx] + dt * a1 * k1y[idx];
    float pz = mz[idx] + dt * a1 * k1z[idx];
    float norm = sqrtf(px*px + py*py + pz*pz);
    float inv = (norm > 0.0f) ? 1.0f / norm : 0.0f;
    out_x[idx] = px * inv; out_y[idx] = py * inv; out_z[idx] = pz * inv;
}

__global__ void dp45_rk_stage_2_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    const float * __restrict__ k2x, const float * __restrict__ k2y, const float * __restrict__ k2z,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float host_dt, float a1, float a2,
    const AdaptiveDeviceControl *adaptive_control)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const float dt = adaptive_attempt_dt(adaptive_control, host_dt);
    float px = mx[idx] + dt * (a1*k1x[idx] + a2*k2x[idx]);
    float py = my[idx] + dt * (a1*k1y[idx] + a2*k2y[idx]);
    float pz = mz[idx] + dt * (a1*k1z[idx] + a2*k2z[idx]);
    float norm = sqrtf(px*px + py*py + pz*pz);
    float inv = (norm > 0.0f) ? 1.0f / norm : 0.0f;
    out_x[idx] = px * inv; out_y[idx] = py * inv; out_z[idx] = pz * inv;
}

__global__ void dp45_rk_stage_4_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    const float * __restrict__ k2x, const float * __restrict__ k2y, const float * __restrict__ k2z,
    const float * __restrict__ k3x, const float * __restrict__ k3y, const float * __restrict__ k3z,
    const float * __restrict__ k4x, const float * __restrict__ k4y, const float * __restrict__ k4z,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float host_dt, float a1, float a2, float a3, float a4,
    const AdaptiveDeviceControl *adaptive_control)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const float dt = adaptive_attempt_dt(adaptive_control, host_dt);
    float px = mx[idx] + dt * (a1*k1x[idx] + a2*k2x[idx] + a3*k3x[idx] + a4*k4x[idx]);
    float py = my[idx] + dt * (a1*k1y[idx] + a2*k2y[idx] + a3*k3y[idx] + a4*k4y[idx]);
    float pz = mz[idx] + dt * (a1*k1z[idx] + a2*k2z[idx] + a3*k3z[idx] + a4*k4z[idx]);
    float norm = sqrtf(px*px + py*py + pz*pz);
    float inv = (norm > 0.0f) ? 1.0f / norm : 0.0f;
    out_x[idx] = px * inv; out_y[idx] = py * inv; out_z[idx] = pz * inv;
}

__global__ void dp45_rk_stage_5_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    const float * __restrict__ k2x, const float * __restrict__ k2y, const float * __restrict__ k2z,
    const float * __restrict__ k3x, const float * __restrict__ k3y, const float * __restrict__ k3z,
    const float * __restrict__ k4x, const float * __restrict__ k4y, const float * __restrict__ k4z,
    const float * __restrict__ k5x, const float * __restrict__ k5y, const float * __restrict__ k5z,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float host_dt, float a1, float a2, float a3, float a4, float a5,
    const AdaptiveDeviceControl *adaptive_control)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const float dt = adaptive_attempt_dt(adaptive_control, host_dt);
    float px = mx[idx] + dt * (a1*k1x[idx] + a2*k2x[idx] + a3*k3x[idx] + a4*k4x[idx] + a5*k5x[idx]);
    float py = my[idx] + dt * (a1*k1y[idx] + a2*k2y[idx] + a3*k3y[idx] + a4*k4y[idx] + a5*k5y[idx]);
    float pz = mz[idx] + dt * (a1*k1z[idx] + a2*k2z[idx] + a3*k3z[idx] + a4*k4z[idx] + a5*k5z[idx]);
    float norm = sqrtf(px*px + py*py + pz*pz);
    float inv = (norm > 0.0f) ? 1.0f / norm : 0.0f;
    out_x[idx] = px * inv; out_y[idx] = py * inv; out_z[idx] = pz * inv;
}

/* ── Error estimate (fp32 stages → fp64 error) ── */

__global__ void dp45_error_fp32_kernel(
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    const float * __restrict__ k3x, const float * __restrict__ k3y, const float * __restrict__ k3z,
    const float * __restrict__ k4x, const float * __restrict__ k4y, const float * __restrict__ k4z,
    const float * __restrict__ k5x, const float * __restrict__ k5y, const float * __restrict__ k5z,
    const float * __restrict__ k6x, const float * __restrict__ k6y, const float * __restrict__ k6z,
    const float * __restrict__ k7x, const float * __restrict__ k7y, const float * __restrict__ k7z,
    const float * __restrict__ m0x, const float * __restrict__ m0y, const float * __restrict__ m0z,
    const float * __restrict__ m1x, const float * __restrict__ m1y, const float * __restrict__ m1z,
    const uint8_t * __restrict__ active_mask,
    const uint8_t * __restrict__ frozen_mask,
    int has_active_mask,
    int has_frozen_mask,
    double * __restrict__ error_sq,
    uint64_t metric_stride,
    int n, double host_dt, double atol, double rtol,
    const AdaptiveDeviceControl *adaptive_control)
{
    __shared__ double shared_error[256];
    __shared__ double shared_norm_defect[256];
    __shared__ double shared_spin_rotation[256];
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    double local_error_sq = 0.0;
    double local_norm_defect = 0.0;
    double local_spin_rotation = 0.0;
    if (idx < n &&
        (!has_active_mask || active_mask[idx] != 0) &&
        (!has_frozen_mask || frozen_mask[idx] == 0)) {
        const double dt = adaptive_attempt_dt(adaptive_control, host_dt);
        const double E1 = 71.0/57600.0, E3 = -71.0/16695.0, E4 = 71.0/1920.0;
        const double E5 = -17253.0/339200.0, E6 = 22.0/525.0, E7 = -1.0/40.0;
        const double ex = dt*(E1*(double)k1x[idx] + E3*(double)k3x[idx] + E4*(double)k4x[idx] + E5*(double)k5x[idx] + E6*(double)k6x[idx] + E7*(double)k7x[idx]);
        const double ey = dt*(E1*(double)k1y[idx] + E3*(double)k3y[idx] + E4*(double)k4y[idx] + E5*(double)k5y[idx] + E6*(double)k6y[idx] + E7*(double)k7y[idx]);
        const double ez = dt*(E1*(double)k1z[idx] + E3*(double)k3z[idx] + E4*(double)k4z[idx] + E5*(double)k5z[idx] + E6*(double)k6z[idx] + E7*(double)k7z[idx]);
        const float candidate_dt = static_cast<float>(dt);
        const float raw_x = adaptive_dp45_raw_component(m0x[idx], k1x[idx], k3x[idx], k4x[idx], k5x[idx], k6x[idx], candidate_dt);
        const float raw_y = adaptive_dp45_raw_component(m0y[idx], k1y[idx], k3y[idx], k4y[idx], k5y[idx], k6y[idx], candidate_dt);
        const float raw_z = adaptive_dp45_raw_component(m0z[idx], k1z[idx], k3z[idx], k4z[idx], k5z[idx], k6z[idx], candidate_dt);
        const double m0_norm = adaptive_candidate_norm(m0x[idx], m0y[idx], m0z[idx]);
        const double m1_norm = adaptive_candidate_norm(raw_x, raw_y, raw_z);
        const double scale = atol + rtol * fmax(m0_norm, m1_norm);
        local_error_sq = (ex*ex + ey*ey + ez*ez) / (scale * scale);
        const auto metrics = adaptive_local_metrics(
            m0x[idx], m0y[idx], m0z[idx],
            m1x[idx], m1y[idx], m1z[idx], m1_norm);
        local_norm_defect = metrics.norm_defect;
        local_spin_rotation = metrics.spin_rotation_radians;
    }
    reduce_adaptive_metric_triplet_block<256>(
        local_error_sq,
        local_norm_defect,
        local_spin_rotation,
        shared_error,
        shared_norm_defect,
        shared_spin_rotation,
        error_sq,
        metric_stride);
}

/* ── Helpers ── */

static void copy_field_d2d_fp32(DeviceVectorField &dst, const DeviceVectorField &src, uint64_t n, cudaStream_t stream) {
    size_t bytes = n * sizeof(float);
    cudaMemcpyAsync(dst.x, src.x, bytes, cudaMemcpyDeviceToDevice, stream);
    cudaMemcpyAsync(dst.y, src.y, bytes, cudaMemcpyDeviceToDevice, stream);
    cudaMemcpyAsync(dst.z, src.z, bytes, cudaMemcpyDeviceToDevice, stream);
}

static bool compute_rhs_into_fp32(Context &ctx, DeviceVectorField &rhs_out,
    int n, int grid, float gamma_bar, float alpha, double evaluation_time,
    bool allow_host_boundaries = true,
    cudaStream_t stream = nullptr)
{
    launch_project_frozen_fp32(ctx, stream);
    if (ctx.enable_exchange) {
        launch_exchange_field_fp32(ctx, stream);
        if (allow_host_boundaries && poll_interrupt(ctx)) {
            abort_step_after_interrupt(ctx);
            return false;
        }
    }
    if (ctx.enable_demag) {
        launch_demag_field_fp32(ctx);
        if (allow_host_boundaries && poll_interrupt(ctx)) {
            abort_step_after_interrupt(ctx);
            return false;
        }
    }
    const bool fuse_local_pipeline =
        !ctx.local_pipeline_force_unfused_for_testing &&
        !ctx.has_zhang_li_stt && !ctx.has_slonczewski_stt && !ctx.has_sot;
    if (fuse_local_pipeline) {
        if (!launch_effective_field_and_base_llg_rhs_fp32(
                ctx, evaluation_time, rhs_out, stream)) return false;
    } else {
        launch_effective_field_fp32(ctx, evaluation_time, stream);
        if (allow_host_boundaries && poll_interrupt(ctx)) {
            abort_step_after_interrupt(ctx);
            return false;
        }
        llg_rhs_fp32_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const float*>(ctx.m.x), static_cast<const float*>(ctx.m.y), static_cast<const float*>(ctx.m.z),
            static_cast<const float*>(ctx.work.x), static_cast<const float*>(ctx.work.y), static_cast<const float*>(ctx.work.z),
            static_cast<float*>(rhs_out.x), static_cast<float*>(rhs_out.y), static_cast<float*>(rhs_out.z),
            n, gamma_bar, alpha, ctx.disable_precession ? 1 : 0,
            stt_params_from_ctx(ctx), sot_params_from_ctx(ctx),
            ctx.alpha_field, ctx.gamma);
        context_note_local_pipeline_unfused_rhs(ctx);
        fullmag_fdm_note_llg_rhs_torque_device_launch(
            ctx, "DP45 fp32 LLG RHS launch");
    }
    if (allow_host_boundaries && poll_interrupt(ctx)) {
        abort_step_after_interrupt(ctx);
        return false;
    }
    return true;
}

static AdaptiveErrorPolicy reduce_error_policy(Context &ctx, uint64_t n, double dt) {
    const uint64_t blocks = (n + 255ULL) / 256ULL;
    return reduce_adaptive_error_policy(
        ctx, ctx.reduction_scratch, blocks, blocks, dt, 0.2);
}

static void finish_dp45_accepted_step_fp32(
    Context &ctx,
    double dt,
    double dt_next,
    fullmag_fdm_step_stats *stats)
{
    launch_project_frozen_fp32(ctx, nullptr);
    context_stage_fsal_accepted_step(ctx, dt);
    context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
    if (!fullmag_fdm_should_fill_step_stats(ctx)) {
        fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt, dt_next);
        return;
    }
    const double e_ex =
        ctx.enable_exchange ? launch_exchange_energy_fp32(ctx) : 0.0;
    const double e_demag = launch_demag_energy_fp32(ctx);
    const double e_ext = launch_external_energy_fp32(ctx);
    const double e_aniso = reduce_uniaxial_anisotropy_energy_fp32(ctx);
    const double e_cubic = reduce_cubic_anisotropy_energy_fp32(ctx);
    const double e_dmi = reduce_dmi_energy_fp32(ctx);
    const double e_mel = reduce_magnetoelastic_energy_fp32(ctx);
    const double max_h_eff = reduce_max_norm_fp32(
        ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
    const double max_h_demag = ctx.enable_demag
        ? reduce_max_norm_fp32(
            ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z,
            ctx.cell_count)
        : 0.0;
    const double max_torque = reduce_max_cross_norm_fp32(
        ctx,
        ctx.m.x, ctx.m.y, ctx.m.z,
        ctx.work.x, ctx.work.y, ctx.work.z,
        ctx.cell_count);
    const double max_dm_dt = reduce_max_norm_fp32(
        ctx, ctx.k_fsal.x, ctx.k_fsal.y, ctx.k_fsal.z,
        ctx.cell_count);
    stats->step = ctx.pending_step_count;
    stats->time_seconds = ctx.pending_time;
    stats->dt_seconds = dt;
    stats->exchange_energy_joules = e_ex;
    stats->demag_energy_joules = e_demag;
    stats->external_energy_joules = e_ext;
    stats->anisotropy_energy_joules = e_aniso;
    stats->cubic_energy_joules = e_cubic;
    stats->dmi_energy_joules = e_dmi;
    stats->total_energy_joules =
        e_ex + e_demag + e_ext + e_aniso + e_cubic + e_dmi + e_mel;
    stats->max_effective_field_amplitude = max_h_eff;
    stats->max_demag_field_amplitude = max_h_demag;
    stats->max_rhs_amplitude = max_dm_dt;
    stats->max_torque_Apm = max_torque;
    stats->suggested_next_dt = dt_next;
}

static bool enqueue_dp45_adaptive_attempt_fp32(
    Context &ctx,
    int n,
    int grid,
    float gamma_bar,
    float alpha,
    double step_start_time,
    cudaStream_t stream)
{
    const auto *control = ctx.adaptive_policy_scratch;
    // Stage 1 (k1) is already populated in ctx.k1 before the retry WHILE loop
    // (either reused from ctx.k_fsal or evaluated once on m0 == ctx.tmp).
    dp45_rk_stage_1_fp32_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const float *>(ctx.tmp.x),
        static_cast<const float *>(ctx.tmp.y),
        static_cast<const float *>(ctx.tmp.z),
        static_cast<const float *>(ctx.k1.x),
        static_cast<const float *>(ctx.k1.y),
        static_cast<const float *>(ctx.k1.z),
        static_cast<float *>(ctx.m.x),
        static_cast<float *>(ctx.m.y),
        static_cast<float *>(ctx.m.z),
        n, 0.0f, A21, control);
    if (!compute_rhs_into_fp32(
            ctx, ctx.k2, n, grid, gamma_bar, alpha, step_start_time,
            false, stream)) return false;

    dp45_rk_stage_2_fp32_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const float *>(ctx.tmp.x),
        static_cast<const float *>(ctx.tmp.y),
        static_cast<const float *>(ctx.tmp.z),
        static_cast<const float *>(ctx.k1.x),
        static_cast<const float *>(ctx.k1.y),
        static_cast<const float *>(ctx.k1.z),
        static_cast<const float *>(ctx.k2.x),
        static_cast<const float *>(ctx.k2.y),
        static_cast<const float *>(ctx.k2.z),
        static_cast<float *>(ctx.m.x),
        static_cast<float *>(ctx.m.y),
        static_cast<float *>(ctx.m.z),
        n, 0.0f, A31, A32, control);
    if (!compute_rhs_into_fp32(
            ctx, ctx.k3, n, grid, gamma_bar, alpha, step_start_time,
            false, stream)) return false;

    dp45_rk_stage_4_fp32_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const float *>(ctx.tmp.x),
        static_cast<const float *>(ctx.tmp.y),
        static_cast<const float *>(ctx.tmp.z),
        static_cast<const float *>(ctx.k1.x),
        static_cast<const float *>(ctx.k1.y),
        static_cast<const float *>(ctx.k1.z),
        static_cast<const float *>(ctx.k2.x),
        static_cast<const float *>(ctx.k2.y),
        static_cast<const float *>(ctx.k2.z),
        static_cast<const float *>(ctx.k3.x),
        static_cast<const float *>(ctx.k3.y),
        static_cast<const float *>(ctx.k3.z),
        static_cast<const float *>(ctx.k3.x),
        static_cast<const float *>(ctx.k3.y),
        static_cast<const float *>(ctx.k3.z),
        static_cast<float *>(ctx.m.x),
        static_cast<float *>(ctx.m.y),
        static_cast<float *>(ctx.m.z),
        n, 0.0f, A41, A42, A43, 0.0f, control);
    if (!compute_rhs_into_fp32(
            ctx, ctx.k4, n, grid, gamma_bar, alpha, step_start_time,
            false, stream)) return false;

    dp45_rk_stage_4_fp32_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const float *>(ctx.tmp.x),
        static_cast<const float *>(ctx.tmp.y),
        static_cast<const float *>(ctx.tmp.z),
        static_cast<const float *>(ctx.k1.x),
        static_cast<const float *>(ctx.k1.y),
        static_cast<const float *>(ctx.k1.z),
        static_cast<const float *>(ctx.k2.x),
        static_cast<const float *>(ctx.k2.y),
        static_cast<const float *>(ctx.k2.z),
        static_cast<const float *>(ctx.k3.x),
        static_cast<const float *>(ctx.k3.y),
        static_cast<const float *>(ctx.k3.z),
        static_cast<const float *>(ctx.k4.x),
        static_cast<const float *>(ctx.k4.y),
        static_cast<const float *>(ctx.k4.z),
        static_cast<float *>(ctx.m.x),
        static_cast<float *>(ctx.m.y),
        static_cast<float *>(ctx.m.z),
        n, 0.0f, A51, A52, A53, A54, control);
    if (!compute_rhs_into_fp32(
            ctx, ctx.k5, n, grid, gamma_bar, alpha, step_start_time,
            false, stream)) return false;

    dp45_rk_stage_5_fp32_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const float *>(ctx.tmp.x),
        static_cast<const float *>(ctx.tmp.y),
        static_cast<const float *>(ctx.tmp.z),
        static_cast<const float *>(ctx.k1.x),
        static_cast<const float *>(ctx.k1.y),
        static_cast<const float *>(ctx.k1.z),
        static_cast<const float *>(ctx.k2.x),
        static_cast<const float *>(ctx.k2.y),
        static_cast<const float *>(ctx.k2.z),
        static_cast<const float *>(ctx.k3.x),
        static_cast<const float *>(ctx.k3.y),
        static_cast<const float *>(ctx.k3.z),
        static_cast<const float *>(ctx.k4.x),
        static_cast<const float *>(ctx.k4.y),
        static_cast<const float *>(ctx.k4.z),
        static_cast<const float *>(ctx.k5.x),
        static_cast<const float *>(ctx.k5.y),
        static_cast<const float *>(ctx.k5.z),
        static_cast<float *>(ctx.m.x),
        static_cast<float *>(ctx.m.y),
        static_cast<float *>(ctx.m.z),
        n, 0.0f, A61, A62, A63, A64, A65, control);
    if (!compute_rhs_into_fp32(
            ctx, ctx.k6, n, grid, gamma_bar, alpha, step_start_time,
            false, stream)) return false;

    dp45_rk_stage_5_fp32_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const float *>(ctx.tmp.x),
        static_cast<const float *>(ctx.tmp.y),
        static_cast<const float *>(ctx.tmp.z),
        static_cast<const float *>(ctx.k1.x),
        static_cast<const float *>(ctx.k1.y),
        static_cast<const float *>(ctx.k1.z),
        static_cast<const float *>(ctx.k3.x),
        static_cast<const float *>(ctx.k3.y),
        static_cast<const float *>(ctx.k3.z),
        static_cast<const float *>(ctx.k4.x),
        static_cast<const float *>(ctx.k4.y),
        static_cast<const float *>(ctx.k4.z),
        static_cast<const float *>(ctx.k5.x),
        static_cast<const float *>(ctx.k5.y),
        static_cast<const float *>(ctx.k5.z),
        static_cast<const float *>(ctx.k6.x),
        static_cast<const float *>(ctx.k6.y),
        static_cast<const float *>(ctx.k6.z),
        static_cast<float *>(ctx.m.x),
        static_cast<float *>(ctx.m.y),
        static_cast<float *>(ctx.m.z),
        n, 0.0f, B1, B3, B4, B5, B6, control);
    if (!compute_rhs_into_fp32(
            ctx, ctx.k_fsal, n, grid, gamma_bar, alpha, step_start_time,
            false, stream)) return false;

    dp45_error_fp32_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const float *>(ctx.k1.x),
        static_cast<const float *>(ctx.k1.y),
        static_cast<const float *>(ctx.k1.z),
        static_cast<const float *>(ctx.k3.x),
        static_cast<const float *>(ctx.k3.y),
        static_cast<const float *>(ctx.k3.z),
        static_cast<const float *>(ctx.k4.x),
        static_cast<const float *>(ctx.k4.y),
        static_cast<const float *>(ctx.k4.z),
        static_cast<const float *>(ctx.k5.x),
        static_cast<const float *>(ctx.k5.y),
        static_cast<const float *>(ctx.k5.z),
        static_cast<const float *>(ctx.k6.x),
        static_cast<const float *>(ctx.k6.y),
        static_cast<const float *>(ctx.k6.z),
        static_cast<const float *>(ctx.k_fsal.x),
        static_cast<const float *>(ctx.k_fsal.y),
        static_cast<const float *>(ctx.k_fsal.z),
        static_cast<const float *>(ctx.tmp.x),
        static_cast<const float *>(ctx.tmp.y),
        static_cast<const float *>(ctx.tmp.z),
        static_cast<const float *>(ctx.m.x),
        static_cast<const float *>(ctx.m.y),
        static_cast<const float *>(ctx.m.z),
        ctx.active_mask,
        ctx.frozen_mask,
        ctx.has_active_mask ? 1 : 0,
        ctx.has_frozen_mask ? 1 : 0,
        ctx.reduction_scratch,
        static_cast<uint64_t>(grid),
        n,
        0.0,
        ctx.adaptive_atol,
        ctx.adaptive_rtol,
        control);
    return enqueue_adaptive_error_policy_device_loop(
        ctx,
        ctx.reduction_scratch,
        static_cast<uint64_t>(grid),
        static_cast<uint64_t>(grid),
        0.2,
        ctx.adaptive_loop_handle);
}

static bool build_dp45_adaptive_graph_fp32(
    Context &ctx,
    int n,
    int grid,
    float gamma_bar,
    float alpha,
    double step_start_time)
{
    cudaStream_t capture_stream = nullptr;
    if (!context_begin_adaptive_step_graph_fsal_capture(
            ctx, capture_stream)) return false;
    const bool k1_enqueued = compute_rhs_into_fp32(
        ctx, ctx.k1, n, grid, gamma_bar, alpha, step_start_time,
        false, capture_stream);
    if (!context_switch_adaptive_step_graph_to_attempt_capture(
            ctx, capture_stream, k1_enqueued)) return false;
    const bool enqueued = enqueue_dp45_adaptive_attempt_fp32(
        ctx, n, grid, gamma_bar, alpha, step_start_time, capture_stream);
    return context_finish_adaptive_step_graph_body_capture(
        ctx,
        capture_stream,
        enqueued,
        FULLMAG_FDM_INTEGRATOR_DP45,
        FULLMAG_FDM_PRECISION_SINGLE);
}

static void launch_dp45_adaptive_graph_step_fp32(
    Context &ctx,
    double dt,
    fullmag_fdm_step_stats *stats,
    int n,
    int grid,
    float gamma_bar,
    float alpha,
    double step_start_time)
{
    if (!context_adaptive_step_graph_configuration_supported(ctx)) return;
    if (poll_interrupt(ctx)) {
        ctx.step_interrupted = true;
        return;
    }
    if (!context_adaptive_step_graph_key_matches(
            ctx,
            FULLMAG_FDM_INTEGRATOR_DP45,
            FULLMAG_FDM_PRECISION_SINGLE) &&
        !build_dp45_adaptive_graph_fp32(
            ctx, n, grid, gamma_bar, alpha, step_start_time)) return;

    AdaptiveDeviceControl initial{};
    initial.dt_candidate = dt;
    initial.bounded_rk45_endpoint = ctx.single_rk45_stage_end_s > 0.0 ? 1U : 0U;
    initial.previous_error = ctx.adaptive_previous_error;
    initial.has_previous_error =
        ctx.adaptive_has_previous_error ? 1U : 0U;
    initial.decision = ADAPTIVE_DEVICE_DECISION_RETRY;
    AdaptiveDeviceControl terminal{};
    ctx.trial_dt = dt;
    if (!context_launch_adaptive_step_graph(ctx, initial, terminal)) return;
    context_record_adaptive_numerics_terminal(
        ctx, terminal, 4, ctx.single_rk45_stage_end_s > 0.0);
    ctx.adaptive_attempt_trace_count = terminal.attempt_index + 1;
    ctx.adaptive_rejected_attempts = terminal.next_rejected_attempts;
    if (poll_interrupt(ctx)) {
        context_invalidate_fsal_cache(
            ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
        copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, nullptr);
        ctx.step_interrupted = true;
        return;
    }
    if (terminal.decision != ADAPTIVE_DEVICE_DECISION_ACCEPTED) {
        context_invalidate_fsal_cache(
            ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
        copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, nullptr);
        context_refresh_observables(ctx);
        ctx.last_error = adaptive_device_terminal_reason(terminal.reason);
        return;
    }
    ctx.adaptive_has_previous_error = terminal.has_previous_error != 0;
    ctx.adaptive_previous_error = terminal.previous_error;
    finish_dp45_accepted_step_fp32(
        ctx, terminal.dt_attempt, terminal.dt_candidate, stats);
}

bool launch_dp45_adaptive_batch_fp32(
    Context &ctx,
    double initial_dt,
    double target_time,
    uint32_t max_steps,
    AdaptiveDeviceControl *accepted_steps,
    uint32_t accepted_steps_capacity,
    uint32_t &accepted_step_count,
    bool bounded_rk45_endpoint)
{
    if (!context_adaptive_step_graph_configuration_supported(ctx)) return false;
    const int n = static_cast<int>(ctx.cell_count);
    const int grid = (n + 255) / 256;
    const float alpha = static_cast<float>(ctx.alpha);
    const float gamma_bar = static_cast<float>(
        ctx.gamma / (1.0 + ctx.alpha * ctx.alpha));
    if (!context_adaptive_step_graph_key_matches(
            ctx,
            FULLMAG_FDM_INTEGRATOR_DP45,
            FULLMAG_FDM_PRECISION_SINGLE) &&
        !build_dp45_adaptive_graph_fp32(
            ctx, n, grid, gamma_bar, alpha, ctx.current_time)) {
        return false;
    }
    AdaptiveDeviceControl initial{};
    initial.dt_candidate = initial_dt;
    initial.bounded_rk45_endpoint = bounded_rk45_endpoint ? 1U : 0U;
    initial.previous_error = ctx.adaptive_previous_error;
    initial.has_previous_error = ctx.adaptive_has_previous_error ? 1U : 0U;
    initial.decision = ADAPTIVE_DEVICE_DECISION_RETRY;
    ctx.trial_dt = initial_dt;
    if (!context_launch_adaptive_step_graph_batch(
            ctx, initial, ctx.current_time, target_time, max_steps,
            accepted_steps, accepted_steps_capacity, accepted_step_count) ||
        !ctx.last_error.empty() || accepted_step_count == 0) {
        return false;
    }
    const auto &last = accepted_steps[accepted_step_count - 1];
    ctx.adaptive_attempt_trace_count = last.attempt_index + 1;
    ctx.adaptive_rejected_attempts = last.next_rejected_attempts;
    ctx.adaptive_has_previous_error = last.has_previous_error != 0;
    ctx.adaptive_previous_error = last.previous_error;
    return true;
}

/* ── Coupled Elastodynamics DP45 + Cubic Hermite + FSAL (FP32) ── */

__global__ void dp45_coupled_stage_unnorm_fp32_kernel(
    const float * __restrict__ m0x, const float * __restrict__ m0y, const float * __restrict__ m0z,
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    const float * __restrict__ k2x, const float * __restrict__ k2y, const float * __restrict__ k2z,
    const float * __restrict__ k3x, const float * __restrict__ k3y, const float * __restrict__ k3z,
    const float * __restrict__ k4x, const float * __restrict__ k4y, const float * __restrict__ k4z,
    const float * __restrict__ k5x, const float * __restrict__ k5y, const float * __restrict__ k5z,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float dt, float a1, float a2, float a3, float a4, float a5)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    float dx = a1 * k1x[idx];
    float dy = a1 * k1y[idx];
    float dz = a1 * k1z[idx];
    if (a2 != 0.0f) { dx += a2 * k2x[idx]; dy += a2 * k2y[idx]; dz += a2 * k2z[idx]; }
    if (a3 != 0.0f) { dx += a3 * k3x[idx]; dy += a3 * k3y[idx]; dz += a3 * k3z[idx]; }
    if (a4 != 0.0f) { dx += a4 * k4x[idx]; dy += a4 * k4y[idx]; dz += a4 * k4z[idx]; }
    if (a5 != 0.0f) { dx += a5 * k5x[idx]; dy += a5 * k5y[idx]; dz += a5 * k5z[idx]; }
    out_x[idx] = m0x[idx] + dt * dx;
    out_y[idx] = m0y[idx] + dt * dy;
    out_z[idx] = m0z[idx] + dt * dz;
}

__global__ void dp45_coupled_scale_buf_fp32_kernel(double * __restrict__ buf, uint64_t len, double scale) {
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < len) buf[i] *= scale;
}

__global__ void dp45_coupled_linear_pred_m_fp32_kernel(
    const double * __restrict__ m0_mech,
    const double * __restrict__ h_dm0_mech,
    double theta,
    uint64_t n_cells,
    double * __restrict__ out_mech)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (c >= n_cells) return;
    out_mech[3u * c + 0u] = m0_mech[3u * c + 0u] + theta * h_dm0_mech[3u * c + 0u];
    out_mech[3u * c + 1u] = m0_mech[3u * c + 1u] + theta * h_dm0_mech[3u * c + 1u];
    out_mech[3u * c + 2u] = m0_mech[3u * c + 2u] + theta * h_dm0_mech[3u * c + 2u];
}

__device__ inline void dp45_fp32_atomic_max_double(double *addr, double val) {
    unsigned long long *ull = reinterpret_cast<unsigned long long *>(addr);
    unsigned long long old = *ull, assumed;
    do {
        assumed = old;
        if (__longlong_as_double(assumed) >= val) break;
        old = atomicCAS(ull, assumed, __double_as_longlong(val));
    } while (assumed != old);
}

__global__ void dp45_coupled_error_and_rot_fp32_kernel(
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    const float * __restrict__ k3x, const float * __restrict__ k3y, const float * __restrict__ k3z,
    const float * __restrict__ k4x, const float * __restrict__ k4y, const float * __restrict__ k4z,
    const float * __restrict__ k5x, const float * __restrict__ k5y, const float * __restrict__ k5z,
    const float * __restrict__ k6x, const float * __restrict__ k6y, const float * __restrict__ k6z,
    const float * __restrict__ k7x, const float * __restrict__ k7y, const float * __restrict__ k7z,
    const float * __restrict__ m0x, const float * __restrict__ m0y, const float * __restrict__ m0z,
    const float * __restrict__ m1x, const float * __restrict__ m1y, const float * __restrict__ m1z,
    const uint8_t * __restrict__ active_mask,
    const uint8_t * __restrict__ frozen_mask,
    int has_active_mask,
    int has_frozen_mask,
    int n, double dt, double atol_m, double rtol_m,
    double * __restrict__ out_max_eta_m,
    double * __restrict__ out_max_rot)
{
    __shared__ double seta[256];
    __shared__ double srot[256];
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    double eta_loc = 0.0;
    double rot_loc = 0.0;
    if (idx < n &&
        (!has_active_mask || active_mask[idx] != 0) &&
        (!has_frozen_mask || frozen_mask[idx] == 0)) {
        constexpr double E1 = 71.0 / 57600.0;
        constexpr double E3 = -71.0 / 16695.0;
        constexpr double E4 = 71.0 / 1920.0;
        constexpr double E5 = -17253.0 / 339200.0;
        constexpr double E6 = 22.0 / 525.0;
        constexpr double E7 = -1.0 / 40.0;

        const double ex = fabs(dt * (E1*k1x[idx] + E3*k3x[idx] + E4*k4x[idx] + E5*k5x[idx] + E6*k6x[idx] + E7*k7x[idx]));
        const double ey = fabs(dt * (E1*k1y[idx] + E3*k3y[idx] + E4*k4y[idx] + E5*k5y[idx] + E6*k6y[idx] + E7*k7y[idx]));
        const double ez = fabs(dt * (E1*k1z[idx] + E3*k3z[idx] + E4*k4z[idx] + E5*k5z[idx] + E6*k6z[idx] + E7*k7z[idx]));

        const double sx = fmax(atol_m + rtol_m * fmax(fabs(static_cast<double>(m0x[idx])), fabs(static_cast<double>(m1x[idx]))), 1.0e-30);
        const double sy = fmax(atol_m + rtol_m * fmax(fabs(static_cast<double>(m0y[idx])), fabs(static_cast<double>(m1y[idx]))), 1.0e-30);
        const double sz = fmax(atol_m + rtol_m * fmax(fabs(static_cast<double>(m0z[idx])), fabs(static_cast<double>(m1z[idx]))), 1.0e-30);
        eta_loc = fmax(ex / sx, fmax(ey / sy, ez / sz));

        const double dot = fmin(fmax(
            static_cast<double>(m0x[idx])*m1x[idx] +
            static_cast<double>(m0y[idx])*m1y[idx] +
            static_cast<double>(m0z[idx])*m1z[idx], -1.0), 1.0);
        rot_loc = acos(dot);
    }
    seta[threadIdx.x] = eta_loc;
    srot[threadIdx.x] = rot_loc;
    __syncthreads();
    for (int s = 128; s > 0; s >>= 1) {
        if (threadIdx.x < s) {
            seta[threadIdx.x] = fmax(seta[threadIdx.x], seta[threadIdx.x + s]);
            srot[threadIdx.x] = fmax(srot[threadIdx.x], srot[threadIdx.x + s]);
        }
        __syncthreads();
    }
    if (threadIdx.x == 0) {
        dp45_fp32_atomic_max_double(out_max_eta_m, seta[0]);
        dp45_fp32_atomic_max_double(out_max_rot, srot[0]);
    }
}

__global__ void dp45_coupled_record_attempt_fp32_kernel(
    fullmag_fdm_adaptive_attempt_v1 *attempt_trace,
    uint32_t attempt_idx,
    fullmag_fdm_adaptive_attempt_decision_v1 decision,
    fullmag_fdm_adaptive_attempt_reason_v1 reason,
    double dt_attempt,
    double normalized_error,
    double ratio,
    double dt_next)
{
    if (attempt_trace == nullptr || attempt_idx >= FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1) return;
    auto &rec = attempt_trace[attempt_idx];
    rec.abi_version = FULLMAG_FDM_ADAPTIVE_ATTEMPT_ABI_V1;
    rec.struct_size = sizeof(fullmag_fdm_adaptive_attempt_v1);
    rec.attempt_index = attempt_idx;
    rec.decision = decision;
    rec.reason = reason;
    rec.reserved0 = 0u;
    rec.dt_attempt_seconds = dt_attempt;
    rec.normalized_error = normalized_error;
    rec.ratio = ratio;
    rec.dt_next_seconds = dt_next;
}

static void launch_coupled_dp45_step_fp32(
    Context &ctx,
    double dt,
    fullmag_fdm_step_stats *stats,
    int n,
    int grid,
    float gamma_bar_f,
    float alpha_f,
    double step_start_time)
{
    auto *ws = ctx.elasto_ws;
    cudaStream_t stream = context_orchestration_stream(ctx);
    const bool is_quasistatic = (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC);
    const uint32_t m_blocks = static_cast<uint32_t>((ws->n_cells + 255u) / 256u);
    const uint32_t m3_blocks = static_cast<uint32_t>((3u * ws->n_cells + 255u) / 256u);

    copy_field_d2d_fp32(ctx.tmp, ctx.m, ctx.cell_count, stream);
    if (!is_quasistatic) {
        if (!elastodynamics::elasto_sync_fp32_from_fp64(ctx, stream)) return;
    }
    if (!elastodynamics::elasto_snapshot_state_to_pre_step(ctx, stream)) return;

    constexpr double C[6] = {0.0, 1.0 / 5.0, 3.0 / 10.0, 4.0 / 5.0, 8.0 / 9.0, 1.0};

    auto advance_stage_mechanics = [&](double c_prev, double c_cur, double h_try) -> bool {
        if (is_quasistatic) {
            return elastodynamics::elasto_solve_quasistatic(ctx, step_start_time + c_cur * h_try, false, stream);
        }
        const double dt_stage = (c_cur - c_prev) * h_try;
        if (dt_stage <= 0.0) return true;
        dp45_coupled_linear_pred_m_fp32_kernel<<<m_blocks, 256u, 0, stream>>>(
            ws->d_hermite_m0, ws->d_hermite_h_dm0, c_prev, ws->n_cells, ws->d_cell_m_stage_a);
        dp45_coupled_linear_pred_m_fp32_kernel<<<m_blocks, 256u, 0, stream>>>(
            ws->d_hermite_m0, ws->d_hermite_h_dm0, c_cur, ws->n_cells, ws->d_cell_m_stage_b);
        return elastodynamics::elasto_advance_stage_subcycled(
            ctx, step_start_time + c_prev * h_try, dt_stage,
            ws->d_cell_m_stage_a, ws->d_cell_m_stage_b, stream);
    };

    auto refresh_h_mel_for_current_m = [&](double t_eval) -> bool {
        if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, stream)) return false;
        return elastodynamics::elasto_compute_h_mel_and_energies(ctx, t_eval, true, stream);
    };

    const int max_retries = ctx.adaptive_enabled
        ? static_cast<int>(FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1)
        : 1;
    for (int attempt = 0; attempt < max_retries; ++attempt) {
        ctx.trial_dt = dt;
        const float dt_f = static_cast<float>(dt);
        if (attempt == 0) {
            const FsalReuseDecision fsal_decision = rhs_allows_coupled_fsal_reuse(ctx);
            context_note_fsal_decision(ctx, fsal_decision);
            if (fsal_decision.allowed) {
                copy_field_d2d_fp32(ctx.k1, ctx.k_fsal, ctx.cell_count, stream);
            } else {
                if (is_quasistatic) {
                    if (!elastodynamics::elasto_solve_quasistatic(ctx, step_start_time, false, stream)) return;
                } else {
                    if (!refresh_h_mel_for_current_m(step_start_time)) return;
                }
                if (!compute_rhs_into_fp32(ctx, ctx.k1, n, grid, gamma_bar_f, alpha_f, step_start_time)) return;
            }
            if (abort_step_from_tmp(ctx)) return;
        }

        if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.tmp, ws->d_hermite_m0, stream) ||
            !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k1, ws->d_hermite_h_dm0, stream)) return;
        dp45_coupled_scale_buf_fp32_kernel<<<m3_blocks, 256u, 0, stream>>>(ws->d_hermite_h_dm0, 3u * ws->n_cells, dt);

        dp45_coupled_stage_unnorm_fp32_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A21, 0.0f, 0.0f, 0.0f, 0.0f);
        if (!advance_stage_mechanics(C[0], C[1], dt)) return;
        if (!is_quasistatic && !refresh_h_mel_for_current_m(step_start_time + C[1] * dt)) return;
        if (!compute_rhs_into_fp32(ctx, ctx.k2, n, grid, gamma_bar_f, alpha_f, step_start_time + C[1] * dt)) return;
        if (abort_step_from_tmp(ctx)) return;

        dp45_coupled_stage_unnorm_fp32_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A31, A32, 0.0f, 0.0f, 0.0f);
        if (!advance_stage_mechanics(C[1], C[2], dt)) return;
        if (!is_quasistatic && !refresh_h_mel_for_current_m(step_start_time + C[2] * dt)) return;
        if (!compute_rhs_into_fp32(ctx, ctx.k3, n, grid, gamma_bar_f, alpha_f, step_start_time + C[2] * dt)) return;
        if (abort_step_from_tmp(ctx)) return;

        dp45_coupled_stage_unnorm_fp32_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A41, A42, A43, 0.0f, 0.0f);
        if (!advance_stage_mechanics(C[2], C[3], dt)) return;
        if (!is_quasistatic && !refresh_h_mel_for_current_m(step_start_time + C[3] * dt)) return;
        if (!compute_rhs_into_fp32(ctx, ctx.k4, n, grid, gamma_bar_f, alpha_f, step_start_time + C[3] * dt)) return;
        if (abort_step_from_tmp(ctx)) return;

        dp45_coupled_stage_unnorm_fp32_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            static_cast<const float*>(ctx.k4.x), static_cast<const float*>(ctx.k4.y), static_cast<const float*>(ctx.k4.z),
            nullptr, nullptr, nullptr,
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A51, A52, A53, A54, 0.0f);
        if (!advance_stage_mechanics(C[3], C[4], dt)) return;
        if (!is_quasistatic && !refresh_h_mel_for_current_m(step_start_time + C[4] * dt)) return;
        if (!compute_rhs_into_fp32(ctx, ctx.k5, n, grid, gamma_bar_f, alpha_f, step_start_time + C[4] * dt)) return;
        if (abort_step_from_tmp(ctx)) return;

        dp45_coupled_stage_unnorm_fp32_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            static_cast<const float*>(ctx.k4.x), static_cast<const float*>(ctx.k4.y), static_cast<const float*>(ctx.k4.z),
            static_cast<const float*>(ctx.k5.x), static_cast<const float*>(ctx.k5.y), static_cast<const float*>(ctx.k5.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A61, A62, A63, A64, A65);
        if (!advance_stage_mechanics(C[4], C[5], dt)) return;
        if (!is_quasistatic && !refresh_h_mel_for_current_m(context_step_end_time(ctx, step_start_time, dt))) return;
        {
            const IncomingRegionalPulse incoming(ctx);
            if (!compute_rhs_into_fp32(ctx, ctx.k6, n, grid, gamma_bar_f, alpha_f, context_step_end_time(ctx, step_start_time, dt))) return;
        }
        if (abort_step_from_tmp(ctx)) return;

        if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_hermite_m1, stream) ||
            !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k6, ws->d_hermite_h_dm1, stream)) return;
        dp45_coupled_scale_buf_fp32_kernel<<<m3_blocks, 256u, 0, stream>>>(ws->d_hermite_h_dm1, 3u * ws->n_cells, dt);

        dp45_rk_stage_5_fp32_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            static_cast<const float*>(ctx.k4.x), static_cast<const float*>(ctx.k4.y), static_cast<const float*>(ctx.k4.z),
            static_cast<const float*>(ctx.k5.x), static_cast<const float*>(ctx.k5.y), static_cast<const float*>(ctx.k5.z),
            static_cast<const float*>(ctx.k6.x), static_cast<const float*>(ctx.k6.y), static_cast<const float*>(ctx.k6.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, B1, B3, B4, B5, B6, nullptr);
        if (abort_step_from_tmp(ctx)) return;

        double eta_u = 0.0;
        const double atol_u = (ws->adaptive_u_atol_m > 0.0) ? ws->adaptive_u_atol_m : 1.0e-15;
        const double rtol_u = (ws->adaptive_u_rtol > 0.0)
            ? ws->adaptive_u_rtol
            : std::max(ctx.adaptive_rtol, std::max(ctx.adaptive_atol, 1.0e-5));
        if (is_quasistatic) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, context_step_end_time(ctx, step_start_time, dt), false, stream)) return;
        } else {
            if (!elastodynamics::elasto_advance_hermite_corrector_on_stages(
                    ctx, step_start_time, dt, C, 6u,
                    ws->d_hermite_m0, ws->d_hermite_h_dm0,
                    ws->d_hermite_m1, ws->d_hermite_h_dm1,
                    atol_u, rtol_u, eta_u, stream)) return;
            if (!refresh_h_mel_for_current_m(context_step_end_time(ctx, step_start_time, dt))) return;
        }

        const double endpoint_time = context_step_end_time(ctx, step_start_time, dt);
        const auto evaluate_endpoint = [&]() {
            return compute_rhs_into_fp32(ctx, ctx.k_fsal, n, grid, gamma_bar_f, alpha_f,
                endpoint_time) && !abort_step_from_tmp(ctx);
        };
        {
            const IncomingRegionalPulse incoming(ctx, ctx.adaptive_enabled);
            if (!evaluate_endpoint()) return;
        }

        // A clipped fixed step must not become the next proposal.
        double dt_next = 0.0;
        bool accepted = true;
        if (ctx.adaptive_enabled) {
            cudaMemsetAsync(&ws->d_energy_reduce[6], 0, 2u * sizeof(double), stream);
            const double atol_m = std::max(ctx.adaptive_atol, 1.0e-7);
            const double rtol_m = std::max(ctx.adaptive_rtol, 1.0e-6);
            dp45_coupled_error_and_rot_fp32_kernel<<<grid, 256, 0, stream>>>(
                static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
                static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
                static_cast<const float*>(ctx.k4.x), static_cast<const float*>(ctx.k4.y), static_cast<const float*>(ctx.k4.z),
                static_cast<const float*>(ctx.k5.x), static_cast<const float*>(ctx.k5.y), static_cast<const float*>(ctx.k5.z),
                static_cast<const float*>(ctx.k6.x), static_cast<const float*>(ctx.k6.y), static_cast<const float*>(ctx.k6.z),
                static_cast<const float*>(ctx.k_fsal.x), static_cast<const float*>(ctx.k_fsal.y), static_cast<const float*>(ctx.k_fsal.z),
                static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
                static_cast<const float*>(ctx.m.x), static_cast<const float*>(ctx.m.y), static_cast<const float*>(ctx.m.z),
                ctx.active_mask, ctx.frozen_mask,
                ctx.has_active_mask ? 1 : 0, ctx.has_frozen_mask ? 1 : 0,
                n, dt, atol_m, rtol_m, &ws->d_energy_reduce[6], &ws->d_energy_reduce[7]);

            double host_err[2] = {0.0, 0.0};
            const cudaError_t merr = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, host_err, &ws->d_energy_reduce[6], 2u * sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (merr != cudaSuccess) { set_cuda_error(ctx, "coupled_dp45_fp32.err_d2h", merr); return; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, 2u * sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);

            const double eta_total = std::max(host_err[0], eta_u);
            const bool spin_rot_exceeded =
                (ctx.has_adaptive_max_spin_rotation && ctx.adaptive_max_spin_rotation > 0.0 &&
                 host_err[1] > ctx.adaptive_max_spin_rotation);
            accepted = std::isfinite(eta_total) && eta_total <= 1.0 && !spin_rot_exceeded;

            const double safety = std::min(std::max(ctx.adaptive_safety, 0.1), 0.99);
            const double growth = (ctx.adaptive_growth_limit > 0.0) ? ctx.adaptive_growth_limit : 5.0;
            const double shrink = std::min(std::max(ctx.adaptive_shrink_limit, 0.05), 0.95);
            const double dt_min = (ctx.adaptive_dt_min > 0.0) ? ctx.adaptive_dt_min : 1.0e-18;
            const double dt_max = (ctx.adaptive_dt_max > 0.0) ? ctx.adaptive_dt_max : 1.0;
            const double finite_err = std::isfinite(eta_total) ? std::max(eta_total, 0.0) : 1.0e300;

            if (accepted) {
                const double fac = (eta_total <= 1.0e-16)
                                   ? growth
                                   : std::min(std::max(safety * std::pow(eta_total, -0.2), shrink), growth);
                dt_next = std::min(std::max(dt * fac, dt_min), dt_max);
                const double ratio = dt_next / std::max(dt, 1.0e-300);
                dp45_coupled_record_attempt_fp32_kernel<<<1, 1, 0, stream>>>(
                    ctx.adaptive_attempt_trace_device,
                    static_cast<uint32_t>(attempt),
                    FULLMAG_FDM_ADAPTIVE_ATTEMPT_ACCEPTED,
                    FULLMAG_FDM_ADAPTIVE_ATTEMPT_WITHIN_TOLERANCE,
                    dt, finite_err, ratio, dt_next);
                ctx.adaptive_attempt_trace_count = static_cast<uint32_t>(attempt + 1);
                ctx.adaptive_rejected_attempts = static_cast<uint32_t>(attempt);
                ctx.adaptive_previous_error = eta_total;
                ctx.adaptive_has_previous_error = true;
            } else {
                const double fac = std::min(std::max(safety * std::pow(std::max(eta_total, 1.0), -0.2), shrink), 0.9);
                const double dt_shrunk = dt * fac;
                if (dt_shrunk < dt_min && dt <= dt_min * 1.0001) {
                    dp45_coupled_record_attempt_fp32_kernel<<<1, 1, 0, stream>>>(
                        ctx.adaptive_attempt_trace_device,
                        static_cast<uint32_t>(attempt),
                        FULLMAG_FDM_ADAPTIVE_ATTEMPT_FAILED,
                        FULLMAG_FDM_ADAPTIVE_ATTEMPT_DT_MIN_EXHAUSTED,
                        dt, finite_err, std::max(fac, 1.0e-12), std::max(dt_shrunk, dt_min));
                    ctx.adaptive_attempt_trace_count = static_cast<uint32_t>(attempt + 1);
                    context_invalidate_fsal_cache(ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
                    copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, stream);
                    elastodynamics::elasto_restore_state_from_pre_step(ctx, stream);
                    ctx.last_error = "dt_min_exhausted";
                    return;
                }
                const double dt_retry = std::max(dt_shrunk, dt_min);
                const double ratio = dt_retry / std::max(dt, 1.0e-300);
                dp45_coupled_record_attempt_fp32_kernel<<<1, 1, 0, stream>>>(
                    ctx.adaptive_attempt_trace_device,
                    static_cast<uint32_t>(attempt),
                    FULLMAG_FDM_ADAPTIVE_ATTEMPT_RETRY,
                    FULLMAG_FDM_ADAPTIVE_ATTEMPT_ERROR_ABOVE_TOLERANCE,
                    dt, finite_err, ratio, dt_retry);
                ctx.adaptive_attempt_trace_count = static_cast<uint32_t>(attempt + 1);
                dt = dt_retry;
                copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, stream);
                if (!elastodynamics::elasto_restore_state_from_pre_step(ctx, stream)) return;
                continue;
            }
        }

        if (accepted) {
            if (context_is_mechanical_pulse_edge(ctx, endpoint_time) &&
                !evaluate_endpoint()) return;
            launch_project_frozen_fp32(ctx, stream);
            context_stage_fsal_accepted_step(ctx, dt);
            context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
            if (!fullmag_fdm_should_fill_step_stats(ctx)) {
                fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt, dt_next);
                return;
            }
            const double e_ex = ctx.enable_exchange ? launch_exchange_energy_fp32(ctx) : 0.0;
            const double e_demag = launch_demag_energy_fp32(ctx);
            const double e_ext = launch_external_energy_fp32(ctx);
            const double e_aniso = reduce_uniaxial_anisotropy_energy_fp32(ctx);
            const double e_cubic = reduce_cubic_anisotropy_energy_fp32(ctx);
            const double e_dmi = reduce_dmi_energy_fp32(ctx);
            double e_el = 0.0, e_kin_el = 0.0, e_mel = 0.0, res = 0.0, max_u = 0.0, max_eps = 0.0;
            elastodynamics::elasto_get_scalars(ctx, e_el, e_kin_el, e_mel, res, max_u, max_eps);
            const double max_h_eff = reduce_max_norm_fp32(ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
            const double max_h_demag = ctx.enable_demag
                ? reduce_max_norm_fp32(ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z, ctx.cell_count)
                : 0.0;
            const double max_torque = reduce_max_cross_norm_fp32(
                ctx, ctx.m.x, ctx.m.y, ctx.m.z, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
            const double max_dm_dt = reduce_max_norm_fp32(
                ctx, ctx.k_fsal.x, ctx.k_fsal.y, ctx.k_fsal.z, ctx.cell_count);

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
            stats->suggested_next_dt = dt_next;
            return;
        }
    }
    context_invalidate_fsal_cache(ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
    copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, stream);
    elastodynamics::elasto_restore_state_from_pre_step(ctx, stream);
    ctx.last_error = "coupled_dp45_fp32_max_retries_exceeded";
}

/* ── Full DP45+FSAL step (fp32) ── */

void launch_dp45_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats) {
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + 255) / 256;

    float alpha_f = static_cast<float>(ctx.alpha);
    float gamma_bar_f = static_cast<float>(ctx.gamma / (1.0 + ctx.alpha * ctx.alpha));
    float dt_f;
    const double step_start_time = ctx.current_time;

    if (ctx.elasto_ws != nullptr) {
        launch_coupled_dp45_step_fp32(
            ctx, dt, stats, n, grid, gamma_bar_f, alpha_f, step_start_time);
        return;
    }

    if (context_should_use_adaptive_device_graph(ctx)) {
        launch_dp45_adaptive_graph_step_fp32(
            ctx,
            dt,
            stats,
            n,
            grid,
            gamma_bar_f,
            alpha_f,
            step_start_time);
        return;
    }

    // The stage kernels below run on the orchestration (legacy default)
    // stream; a copy on the nonblocking compute stream would not be ordered
    // against them and races with their reads of tmp/k1.
    copy_field_d2d_fp32(ctx.tmp, ctx.m, ctx.cell_count, context_orchestration_stream(ctx));

    for (;;) {
        ctx.trial_dt = dt;
        dt_f = static_cast<float>(dt);

        const FsalReuseDecision fsal_decision = rhs_allows_fsal_reuse(ctx, dt);
        context_note_fsal_decision(ctx, fsal_decision);
        if (fsal_decision.allowed) {
            copy_field_d2d_fp32(ctx.k1, ctx.k_fsal, ctx.cell_count, context_orchestration_stream(ctx));
        } else {
            if (!compute_rhs_into_fp32(ctx, ctx.k1, n, grid, gamma_bar_f, alpha_f,
                                       step_start_time)) return;
        }
        if (abort_step_from_tmp(ctx)) return;

        dp45_rk_stage_1_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A21, nullptr);
        if (!compute_rhs_into_fp32(ctx, ctx.k2, n, grid, gamma_bar_f, alpha_f,
                                   step_start_time + (1.0 / 5.0) * dt)) return;
        if (abort_step_from_tmp(ctx)) return;

        dp45_rk_stage_2_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A31, A32, nullptr);
        if (!compute_rhs_into_fp32(ctx, ctx.k3, n, grid, gamma_bar_f, alpha_f,
                                   step_start_time + (3.0 / 10.0) * dt)) return;
        if (abort_step_from_tmp(ctx)) return;

        dp45_rk_stage_4_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A41, A42, A43, 0.0f, nullptr);
        if (!compute_rhs_into_fp32(ctx, ctx.k4, n, grid, gamma_bar_f, alpha_f,
                                   step_start_time + (4.0 / 5.0) * dt)) return;
        if (abort_step_from_tmp(ctx)) return;

        dp45_rk_stage_4_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            static_cast<const float*>(ctx.k4.x), static_cast<const float*>(ctx.k4.y), static_cast<const float*>(ctx.k4.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A51, A52, A53, A54, nullptr);
        if (!compute_rhs_into_fp32(ctx, ctx.k5, n, grid, gamma_bar_f, alpha_f,
                                   step_start_time + (8.0 / 9.0) * dt)) return;
        if (abort_step_from_tmp(ctx)) return;

        dp45_rk_stage_5_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            static_cast<const float*>(ctx.k4.x), static_cast<const float*>(ctx.k4.y), static_cast<const float*>(ctx.k4.z),
            static_cast<const float*>(ctx.k5.x), static_cast<const float*>(ctx.k5.y), static_cast<const float*>(ctx.k5.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A61, A62, A63, A64, A65, nullptr);
        {
            const IncomingRegionalPulse incoming(ctx);
            if (!compute_rhs_into_fp32(ctx, ctx.k6, n, grid, gamma_bar_f, alpha_f,
                                       context_step_end_time(ctx, step_start_time, dt))) return;
        }
        if (abort_step_from_tmp(ctx)) return;

        dp45_rk_stage_5_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            static_cast<const float*>(ctx.k4.x), static_cast<const float*>(ctx.k4.y), static_cast<const float*>(ctx.k4.z),
            static_cast<const float*>(ctx.k5.x), static_cast<const float*>(ctx.k5.y), static_cast<const float*>(ctx.k5.z),
            static_cast<const float*>(ctx.k6.x), static_cast<const float*>(ctx.k6.y), static_cast<const float*>(ctx.k6.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, B1, B3, B4, B5, B6, nullptr);
        if (abort_step_from_tmp(ctx)) return;

        if (!ctx.adaptive_enabled) {
            if (context_can_stage_fsal(ctx) || ctx.gpu_transport_rhs.active) {
                if (!compute_rhs_into_fp32(ctx, ctx.k_fsal, n, grid, gamma_bar_f, alpha_f,
                                           context_step_end_time(ctx, step_start_time, dt))) return;
                if (abort_step_from_tmp(ctx)) return;
                launch_project_frozen_fp32(ctx, nullptr);
                context_stage_fsal_accepted_step(ctx, dt);
                context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
            } else {
                // Skip wasted Stage 7 when FSAL cannot be staged in fixed-dt mode.
                launch_project_frozen_fp32(ctx, nullptr);
                context_stage_accepted_step(ctx, dt);
                ctx.fsal_valid = false;
                ctx.fsal_pending = false;
                context_clear_endpoint_cache(ctx);
            }
            const bool fill_control_stats =
                fullmag_fdm_should_fill_control_stats(ctx);
            if (!fullmag_fdm_should_fill_step_stats(ctx) && !fill_control_stats) {
                fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt);
            } else if (context_fill_current_stats(ctx, stats)) {
                stats->dt_seconds = dt;
                stats->suggested_next_dt = 0.0;
            }
            return;
        }

        const double endpoint_time = context_step_end_time(ctx, step_start_time, dt);
        const auto evaluate_endpoint = [&]() {
            return compute_rhs_into_fp32(ctx, ctx.k_fsal, n, grid, gamma_bar_f, alpha_f,
                endpoint_time) && !abort_step_from_tmp(ctx);
        };
        {
            const IncomingRegionalPulse incoming(ctx);
            if (!evaluate_endpoint()) return;
        }

        dp45_error_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            static_cast<const float*>(ctx.k4.x), static_cast<const float*>(ctx.k4.y), static_cast<const float*>(ctx.k4.z),
            static_cast<const float*>(ctx.k5.x), static_cast<const float*>(ctx.k5.y), static_cast<const float*>(ctx.k5.z),
            static_cast<const float*>(ctx.k6.x), static_cast<const float*>(ctx.k6.y), static_cast<const float*>(ctx.k6.z),
            static_cast<const float*>(ctx.k_fsal.x), static_cast<const float*>(ctx.k_fsal.y), static_cast<const float*>(ctx.k_fsal.z),
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.m.x), static_cast<const float*>(ctx.m.y), static_cast<const float*>(ctx.m.z),
            ctx.active_mask, ctx.frozen_mask,
            ctx.has_active_mask ? 1 : 0, ctx.has_frozen_mask ? 1 : 0,
            ctx.reduction_scratch, static_cast<uint64_t>(grid),
            n, dt, ctx.adaptive_atol, ctx.adaptive_rtol,
            nullptr);

        AdaptiveErrorPolicy policy = reduce_error_policy(ctx, ctx.cell_count, dt);

        if (policy.dt_min_exhausted) {
            context_invalidate_fsal_cache(
                ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
            copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, context_orchestration_stream(ctx));
            context_refresh_observables(ctx);
            ctx.last_error = "dt_min_exhausted";
            return;
        }
        if (policy.failed) {
            context_invalidate_fsal_cache(
                ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
            copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, context_orchestration_stream(ctx));
            context_refresh_observables(ctx);
            return;
        }

        if (policy.accepted) {
            if (context_is_mechanical_pulse_edge(ctx, endpoint_time) &&
                !evaluate_endpoint()) return;
            launch_project_frozen_fp32(ctx, nullptr);
            context_stage_fsal_accepted_step(ctx, dt);
            context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);

            double dt_next = policy.dt_candidate;

            if (!fullmag_fdm_should_fill_step_stats(ctx)) {
                fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt, dt_next);
                return;
            }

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
            double max_torque = reduce_max_cross_norm_fp32(ctx,
                ctx.m.x, ctx.m.y, ctx.m.z,
                ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
            double max_dm_dt = reduce_max_norm_fp32(ctx, ctx.k_fsal.x, ctx.k_fsal.y, ctx.k_fsal.z, ctx.cell_count);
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
            stats->suggested_next_dt = dt_next;
            return;
        }

        dt = policy.dt_candidate;
        context_invalidate_fsal_cache(
            ctx, FULLMAG_FDM_FSAL_INVALIDATION_REJECTED_STEP); // fsal_rejected_step
        copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, context_orchestration_stream(ctx));
    }
}

} // namespace fdm
} // namespace fullmag
