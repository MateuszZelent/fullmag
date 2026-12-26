/*
 * llg_rk23_fp32.cu — GPU single-precision Bogacki–Shampine 3(2) with FSAL.
 *
 * Same semantics as llg_rk23_fp64.cu but with fp32 state and computation.
 * Adaptive dt control and diagnostics use fp64 accumulators.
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

// External declarations — fp32 variants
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

/* ── Stage kernels (fp32) ── */

__global__ void rk23_stage_1_fp32_kernel(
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

__global__ void rk23_stage_3_fp32_kernel(
    const float * __restrict__ mx, const float * __restrict__ my, const float * __restrict__ mz,
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    const float * __restrict__ k2x, const float * __restrict__ k2y, const float * __restrict__ k2z,
    const float * __restrict__ k3x, const float * __restrict__ k3y, const float * __restrict__ k3z,
    float * __restrict__ out_x, float * __restrict__ out_y, float * __restrict__ out_z,
    int n, float host_dt, float a1, float a2, float a3,
    const AdaptiveDeviceControl *adaptive_control)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const float dt = adaptive_attempt_dt(adaptive_control, host_dt);
    float px = mx[idx] + dt * (a1*k1x[idx] + a2*k2x[idx] + a3*k3x[idx]);
    float py = my[idx] + dt * (a1*k1y[idx] + a2*k2y[idx] + a3*k3y[idx]);
    float pz = mz[idx] + dt * (a1*k1z[idx] + a2*k2z[idx] + a3*k3z[idx]);
    float norm = sqrtf(px*px + py*py + pz*pz);
    float inv = (norm > 0.0f) ? 1.0f / norm : 0.0f;
    out_x[idx] = px * inv; out_y[idx] = py * inv; out_z[idx] = pz * inv;
}

/* ── Error estimate kernel (fp32 stages → fp64 error) ── */

__global__ void rk23_error_fp32_kernel(
    const float * __restrict__ k1x, const float * __restrict__ k1y, const float * __restrict__ k1z,
    const float * __restrict__ k2x, const float * __restrict__ k2y, const float * __restrict__ k2z,
    const float * __restrict__ k3x, const float * __restrict__ k3y, const float * __restrict__ k3z,
    const float * __restrict__ k4x, const float * __restrict__ k4y, const float * __restrict__ k4z,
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
        const double E1 = -5.0/72.0, E2 = 1.0/12.0, E3 = 1.0/9.0, E4 = -1.0/8.0;
        const double ex = dt * (E1*(double)k1x[idx] + E2*(double)k2x[idx] + E3*(double)k3x[idx] + E4*(double)k4x[idx]);
        const double ey = dt * (E1*(double)k1y[idx] + E2*(double)k2y[idx] + E3*(double)k3y[idx] + E4*(double)k4y[idx]);
        const double ez = dt * (E1*(double)k1z[idx] + E2*(double)k2z[idx] + E3*(double)k3z[idx] + E4*(double)k4z[idx]);
        const float candidate_dt = static_cast<float>(dt);
        const float raw_x = adaptive_rk23_raw_component(m0x[idx], k1x[idx], k2x[idx], k3x[idx], candidate_dt);
        const float raw_y = adaptive_rk23_raw_component(m0y[idx], k1y[idx], k2y[idx], k3y[idx], candidate_dt);
        const float raw_z = adaptive_rk23_raw_component(m0z[idx], k1z[idx], k2z[idx], k3z[idx], candidate_dt);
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
            ctx, "RK23 fp32 LLG RHS launch");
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
        ctx, ctx.reduction_scratch, blocks, blocks, dt, 1.0 / 3.0);
}

static void finish_rk23_accepted_step_fp32(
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

static bool enqueue_rk23_adaptive_attempt_fp32(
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
    rk23_stage_1_fp32_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const float *>(ctx.tmp.x),
        static_cast<const float *>(ctx.tmp.y),
        static_cast<const float *>(ctx.tmp.z),
        static_cast<const float *>(ctx.k1.x),
        static_cast<const float *>(ctx.k1.y),
        static_cast<const float *>(ctx.k1.z),
        static_cast<float *>(ctx.m.x),
        static_cast<float *>(ctx.m.y),
        static_cast<float *>(ctx.m.z),
        n, 0.0f, 0.5f, control);
    if (!compute_rhs_into_fp32(
            ctx, ctx.k2, n, grid, gamma_bar, alpha, step_start_time,
            false, stream)) {
        return false;
    }
    rk23_stage_1_fp32_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const float *>(ctx.tmp.x),
        static_cast<const float *>(ctx.tmp.y),
        static_cast<const float *>(ctx.tmp.z),
        static_cast<const float *>(ctx.k2.x),
        static_cast<const float *>(ctx.k2.y),
        static_cast<const float *>(ctx.k2.z),
        static_cast<float *>(ctx.m.x),
        static_cast<float *>(ctx.m.y),
        static_cast<float *>(ctx.m.z),
        n, 0.0f, 0.75f, control);
    if (!compute_rhs_into_fp32(
            ctx, ctx.k3, n, grid, gamma_bar, alpha, step_start_time,
            false, stream)) {
        return false;
    }
    rk23_stage_3_fp32_kernel<<<grid, 256, 0, stream>>>(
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
        static_cast<float *>(ctx.m.x),
        static_cast<float *>(ctx.m.y),
        static_cast<float *>(ctx.m.z),
        n, 0.0f, 2.0f / 9.0f, 1.0f / 3.0f, 4.0f / 9.0f,
        control);
    if (!compute_rhs_into_fp32(
            ctx, ctx.k_fsal, n, grid, gamma_bar, alpha, step_start_time,
            false, stream)) {
        return false;
    }
    rk23_error_fp32_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const float *>(ctx.k1.x),
        static_cast<const float *>(ctx.k1.y),
        static_cast<const float *>(ctx.k1.z),
        static_cast<const float *>(ctx.k2.x),
        static_cast<const float *>(ctx.k2.y),
        static_cast<const float *>(ctx.k2.z),
        static_cast<const float *>(ctx.k3.x),
        static_cast<const float *>(ctx.k3.y),
        static_cast<const float *>(ctx.k3.z),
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
        1.0 / 3.0,
        ctx.adaptive_loop_handle);
}

static bool build_rk23_adaptive_graph_fp32(
    Context &ctx,
    int n,
    int grid,
    float gamma_bar,
    float alpha,
    double step_start_time)
{
    cudaStream_t capture_stream = nullptr;
    if (!context_begin_adaptive_step_graph_fsal_capture(
            ctx, capture_stream)) {
        return false;
    }
    const bool k1_enqueued = compute_rhs_into_fp32(
        ctx, ctx.k1, n, grid, gamma_bar, alpha, step_start_time,
        false, capture_stream);
    if (!context_switch_adaptive_step_graph_to_attempt_capture(
            ctx, capture_stream, k1_enqueued)) {
        return false;
    }
    const bool enqueued = enqueue_rk23_adaptive_attempt_fp32(
        ctx, n, grid, gamma_bar, alpha, step_start_time, capture_stream);
    return context_finish_adaptive_step_graph_body_capture(
        ctx,
        capture_stream,
        enqueued,
        FULLMAG_FDM_INTEGRATOR_RK23,
        FULLMAG_FDM_PRECISION_SINGLE);
}

static void launch_rk23_adaptive_graph_step_fp32(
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
            FULLMAG_FDM_INTEGRATOR_RK23,
            FULLMAG_FDM_PRECISION_SINGLE) &&
        !build_rk23_adaptive_graph_fp32(
            ctx, n, grid, gamma_bar, alpha, step_start_time)) {
        return;
    }

    AdaptiveDeviceControl initial{};
    initial.dt_candidate = dt;
    initial.previous_error = ctx.adaptive_previous_error;
    initial.has_previous_error =
        ctx.adaptive_has_previous_error ? 1U : 0U;
    initial.decision = ADAPTIVE_DEVICE_DECISION_RETRY;
    AdaptiveDeviceControl terminal{};
    ctx.trial_dt = dt;
    if (!context_launch_adaptive_step_graph(ctx, initial, terminal)) return;
    context_record_adaptive_numerics_terminal(ctx, terminal, 2);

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
    finish_rk23_accepted_step_fp32(
        ctx, terminal.dt_attempt, terminal.dt_candidate, stats);
}

bool launch_rk23_adaptive_batch_fp32(
    Context &ctx,
    double initial_dt,
    double target_time,
    uint32_t max_steps,
    AdaptiveDeviceControl *accepted_steps,
    uint32_t accepted_steps_capacity,
    uint32_t &accepted_step_count)
{
    if (!context_adaptive_step_graph_configuration_supported(ctx)) return false;
    const int n = static_cast<int>(ctx.cell_count);
    const int grid = (n + 255) / 256;
    const float alpha = static_cast<float>(ctx.alpha);
    const float gamma_bar = static_cast<float>(
        ctx.gamma / (1.0 + ctx.alpha * ctx.alpha));
    if (!context_adaptive_step_graph_key_matches(
            ctx,
            FULLMAG_FDM_INTEGRATOR_RK23,
            FULLMAG_FDM_PRECISION_SINGLE) &&
        !build_rk23_adaptive_graph_fp32(
            ctx, n, grid, gamma_bar, alpha, ctx.current_time)) {
        return false;
    }
    AdaptiveDeviceControl initial{};
    initial.dt_candidate = initial_dt;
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

/* ── Full RK23+FSAL step (fp32) ── */

void launch_rk23_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats) {
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + 255) / 256;

    float alpha_f = static_cast<float>(ctx.alpha);
    float gamma_bar_f = static_cast<float>(ctx.gamma / (1.0 + ctx.alpha * ctx.alpha));
    float dt_f = static_cast<float>(dt);
    const double step_start_time = ctx.current_time;

    const float A21 = 0.5f;
    const float A32 = 0.75f;
    const float B1 = 2.0f/9.0f, B2 = 1.0f/3.0f, B3 = 4.0f/9.0f;

    if (context_should_use_adaptive_device_graph(ctx)) {
        launch_rk23_adaptive_graph_step_fp32(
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
    cudaStream_t stream = context_orchestration_stream(ctx);
    copy_field_d2d_fp32(ctx.tmp, ctx.m, ctx.cell_count, stream);

    const bool has_elasto = (ctx.elasto_ws != nullptr);
    const bool is_elasto_qs = has_elasto && (ctx.elasto_ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC);
    if (has_elasto) {
        if (!is_elasto_qs) {
            if (!elastodynamics::elasto_sync_fp32_from_fp64(ctx, stream)) return;
        }
        if (!elastodynamics::elasto_snapshot_state_to_pre_step(ctx, stream)) return;
    }

    auto restore_elasto_on_abort = [&]() {
        if (has_elasto) {
            (void)elastodynamics::elasto_restore_state_from_pre_step(ctx, stream);
        }
    };

    for (;;) {
        ctx.trial_dt = dt;
        dt_f = static_cast<float>(dt);

        const FsalReuseDecision fsal_decision = rhs_allows_fsal_reuse(ctx, dt);
        context_note_fsal_decision(ctx, fsal_decision);
        if (fsal_decision.allowed) {
            copy_field_d2d_fp32(ctx.k1, ctx.k_fsal, ctx.cell_count, stream);
        } else {
            if (has_elasto) {
                if (is_elasto_qs) {
                    if (!elastodynamics::elasto_solve_quasistatic(ctx, step_start_time, false, stream)) {
                        restore_elasto_on_abort();
                        return;
                    }
                } else {
                    if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ctx.elasto_ws->d_cell_m_mech, stream) ||
                        !elastodynamics::elasto_compute_h_mel_and_energies(ctx, step_start_time, true, stream)) {
                        restore_elasto_on_abort();
                        return;
                    }
                }
            }
            if (!compute_rhs_into_fp32(ctx, ctx.k1, n, grid, gamma_bar_f, alpha_f,
                                       step_start_time)) {
                restore_elasto_on_abort();
                return;
            }
        }
        if (has_elasto && !is_elasto_qs) {
            if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.tmp, ctx.elasto_ws->d_hermite_m0, stream)) {
                restore_elasto_on_abort();
                return;
            }
        }
        if (abort_step_from_tmp(ctx)) { restore_elasto_on_abort(); return; }

        // Stage 2
        rk23_stage_1_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A21, nullptr);
        if (has_elasto) {
            if (is_elasto_qs) {
                if (!elastodynamics::elasto_solve_quasistatic(ctx, step_start_time + static_cast<double>(A21) * dt, false, stream)) {
                    restore_elasto_on_abort();
                    return;
                }
            } else {
                auto *ws = ctx.elasto_ws;
                if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_stage_b, stream) ||
                    !elastodynamics::elasto_advance_stage_subcycled(ctx, step_start_time, static_cast<double>(A21) * dt, ws->d_hermite_m0, ws->d_cell_m_stage_b, stream) ||
                    !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, stream) ||
                    !elastodynamics::elasto_compute_h_mel_and_energies(ctx, step_start_time + static_cast<double>(A21) * dt, true, stream)) {
                    restore_elasto_on_abort();
                    return;
                }
            }
        }
        if (!compute_rhs_into_fp32(ctx, ctx.k2, n, grid, gamma_bar_f, alpha_f,
                                   step_start_time + static_cast<double>(A21) * dt)) {
            restore_elasto_on_abort();
            return;
        }
        if (abort_step_from_tmp(ctx)) { restore_elasto_on_abort(); return; }

        // Stage 3
        rk23_stage_1_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, A32, nullptr);
        if (has_elasto) {
            if (is_elasto_qs) {
                if (!elastodynamics::elasto_solve_quasistatic(ctx, step_start_time + static_cast<double>(A32) * dt, false, stream)) {
                    restore_elasto_on_abort();
                    return;
                }
            } else {
                auto *ws = ctx.elasto_ws;
                if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_stage_a, stream) ||
                    !elastodynamics::elasto_advance_stage_subcycled(ctx, step_start_time + static_cast<double>(A21) * dt, static_cast<double>(A32 - A21) * dt, ws->d_cell_m_stage_b, ws->d_cell_m_stage_a, stream) ||
                    !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, stream) ||
                    !elastodynamics::elasto_compute_h_mel_and_energies(ctx, step_start_time + static_cast<double>(A32) * dt, true, stream)) {
                    restore_elasto_on_abort();
                    return;
                }
            }
        }
        if (!compute_rhs_into_fp32(ctx, ctx.k3, n, grid, gamma_bar_f, alpha_f,
                                   step_start_time + static_cast<double>(A32) * dt)) {
            restore_elasto_on_abort();
            return;
        }
        if (abort_step_from_tmp(ctx)) { restore_elasto_on_abort(); return; }

        // 3rd-order solution
        rk23_stage_3_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.tmp.x), static_cast<const float*>(ctx.tmp.y), static_cast<const float*>(ctx.tmp.z),
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
            static_cast<float*>(ctx.m.x), static_cast<float*>(ctx.m.y), static_cast<float*>(ctx.m.z),
            n, dt_f, B1, B2, B3, nullptr);
        if (abort_step_from_tmp(ctx)) { restore_elasto_on_abort(); return; }

        if (has_elasto) {
            if (is_elasto_qs) {
                if (!elastodynamics::elasto_solve_quasistatic(ctx, context_step_end_time(ctx, step_start_time, dt), false, stream)) {
                    restore_elasto_on_abort();
                    return;
                }
            } else {
                auto *ws = ctx.elasto_ws;
                if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_stage_b, stream) ||
                    !elastodynamics::elasto_advance_stage_subcycled(ctx, step_start_time + static_cast<double>(A32) * dt, (1.0 - static_cast<double>(A32)) * dt, ws->d_cell_m_stage_a, ws->d_cell_m_stage_b, stream) ||
                    !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, stream) ||
                    !elastodynamics::elasto_compute_h_mel_and_energies(ctx, context_step_end_time(ctx, step_start_time, dt), true, stream)) {
                    restore_elasto_on_abort();
                    return;
                }
            }
        }

        if (!ctx.adaptive_enabled) {
            if (context_can_stage_fsal(ctx) || ctx.gpu_transport_rhs.active) {
                if (!compute_rhs_into_fp32(ctx, ctx.k_fsal, n, grid, gamma_bar_f, alpha_f,
                                           context_step_end_time(ctx, step_start_time, dt))) {
                    restore_elasto_on_abort();
                    return;
                }
                if (abort_step_from_tmp(ctx)) { restore_elasto_on_abort(); return; }
                launch_project_frozen_fp32(ctx, nullptr);
                context_stage_fsal_accepted_step(ctx, dt);
                context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
            } else {
                // Skip wasted Stage 4 when FSAL cannot be staged in fixed-dt mode.
                launch_project_frozen_fp32(ctx, nullptr);
                context_stage_accepted_step(ctx, dt);
                ctx.fsal_valid = false;
                ctx.fsal_pending = false;
                context_clear_endpoint_cache(ctx);
            }
            if (!fullmag_fdm_should_fill_step_stats(ctx) &&
                !fullmag_fdm_should_fill_control_stats(ctx)) {
                fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt);
            } else if (context_fill_current_stats(ctx, stats)) {
                stats->dt_seconds = dt;
                stats->suggested_next_dt = 0.0;
            }
            return;
        }

        // FSAL: k4 = RHS(y3)
        const double endpoint_time = context_step_end_time(ctx, step_start_time, dt);
        const auto evaluate_endpoint = [&]() {
            return compute_rhs_into_fp32(ctx, ctx.k_fsal, n, grid, gamma_bar_f, alpha_f,
                endpoint_time) && !abort_step_from_tmp(ctx);
        };
        {
            const IncomingRegionalPulse incoming(ctx);
            if (!evaluate_endpoint()) { restore_elasto_on_abort(); return; }
        }

        // Error estimate (fp64 accumulators)
        rk23_error_fp32_kernel<<<grid, 256>>>(
            static_cast<const float*>(ctx.k1.x), static_cast<const float*>(ctx.k1.y), static_cast<const float*>(ctx.k1.z),
            static_cast<const float*>(ctx.k2.x), static_cast<const float*>(ctx.k2.y), static_cast<const float*>(ctx.k2.z),
            static_cast<const float*>(ctx.k3.x), static_cast<const float*>(ctx.k3.y), static_cast<const float*>(ctx.k3.z),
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
            copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, stream);
            restore_elasto_on_abort();
            context_refresh_observables(ctx);
            ctx.last_error = "dt_min_exhausted";
            return;
        }
        if (policy.failed) {
            context_invalidate_fsal_cache(
                ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
            copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, stream);
            restore_elasto_on_abort();
            context_refresh_observables(ctx);
            return;
        }

        if (policy.accepted) {
            if (context_is_mechanical_pulse_edge(ctx, endpoint_time) &&
                !evaluate_endpoint()) { restore_elasto_on_abort(); return; }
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
            double e_el = 0.0;
            double e_kin_el = 0.0;
            if (has_elasto) {
                double res = 0.0, max_u = 0.0, max_eps = 0.0;
                elastodynamics::elasto_get_scalars(ctx, e_el, e_kin_el, e_mel, res, max_u, max_eps);
            }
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
            stats->total_energy_joules = e_ex + e_demag + e_ext + e_aniso + e_cubic + e_dmi + e_mel + e_el + e_kin_el;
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
        copy_field_d2d_fp32(ctx.m, ctx.tmp, ctx.cell_count, stream);
        restore_elasto_on_abort();
    }
}

} // namespace fdm
} // namespace fullmag
