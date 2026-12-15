/*
 * llg_dp45_fp64.cu — GPU double-precision Dormand–Prince 5(4) with FSAL.
 *
 * Matches CPU reference semantics from fullmag-engine::rk45_step.
 * FSAL (First Same As Last): reuses the k₇ evaluation from the previous
 * accepted step as k₁ for the next step — saving 1 of 7 RHS evals.
 *
 * Butcher tableau (Dormand–Prince):
 *   7 stages, 5th-order solution uses weights identical to row 7 of A,
 *   enabling the FSAL property: k₇ = F(y₅) = k₁ of next step.
 */

#include "context.hpp"
#include "../elastodynamics/elastodynamics_gpu.hpp"
#include "fullmag_time_expression.h"
#include <algorithm>
#include "../runtime/adaptive_controller.cuh"
#include "../runtime/adaptive_metrics.cuh"
#include "fsal_policy.hpp"

#include <cuda_runtime.h>
#include <cmath>
#include <cfloat>

namespace fullmag {
namespace fdm {

// External declarations
extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);
extern void launch_exchange_field_fp64(Context &ctx);
extern void launch_exchange_field_fp64(Context &ctx, cudaStream_t stream);
extern void launch_demag_field_fp64(Context &ctx);
extern void launch_effective_field_fp64(Context &ctx, double evaluation_time);
extern void launch_effective_field_fp64(
    Context &ctx, double evaluation_time, cudaStream_t stream);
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
extern AdaptiveErrorPolicy reduce_adaptive_error_policy(
    Context &ctx,
    double *device_values,
    uint64_t n,
    uint64_t metric_stride,
    double dt,
    double exponent);

// Reuse the LLG RHS kernel declared in llg_fp64.cu
extern __global__ void llg_rhs_fp64_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ hx, const double * __restrict__ hy, const double * __restrict__ hz,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double gamma_bar, double alpha, int disable_precession, SttParams stt, SotParams sot,
    const double * __restrict__ alpha_field, double gamma);

constexpr double A21 = 1.0 / 5.0;
constexpr double A31 = 3.0 / 40.0;
constexpr double A32 = 9.0 / 40.0;
constexpr double A41 = 44.0 / 45.0;
constexpr double A42 = -56.0 / 15.0;
constexpr double A43 = 32.0 / 9.0;
constexpr double A51 = 19372.0 / 6561.0;
constexpr double A52 = -25360.0 / 2187.0;
constexpr double A53 = 64448.0 / 6561.0;
constexpr double A54 = -212.0 / 729.0;
constexpr double A61 = 9017.0 / 3168.0;
constexpr double A62 = -355.0 / 33.0;
constexpr double A63 = 46732.0 / 5247.0;
constexpr double A64 = 49.0 / 176.0;
constexpr double A65 = -5103.0 / 18656.0;
constexpr double B1 = 35.0 / 384.0;
constexpr double B3 = 500.0 / 1113.0;
constexpr double B4 = 125.0 / 192.0;
constexpr double B5 = -2187.0 / 6784.0;
constexpr double B6 = 11.0 / 84.0;

/* ── Fused MADD + normalize kernel ──
 *
 * y_out = normalize(m_orig + dt * sum(a_i * k_i))
 * Supports 1–6 weighted stages via template parameter.
 */

__global__ void dp45_rk_stage_1_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ k1x, const double * __restrict__ k1y, const double * __restrict__ k1z,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double host_dt, double a1,
    const AdaptiveDeviceControl *adaptive_control)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const double dt = adaptive_attempt_dt(adaptive_control, host_dt);

    double px = mx[idx] + dt * a1 * k1x[idx];
    double py = my[idx] + dt * a1 * k1y[idx];
    double pz = mz[idx] + dt * a1 * k1z[idx];

    double norm = sqrt(px * px + py * py + pz * pz);
    double inv = (norm > 0.0) ? 1.0 / norm : 0.0;
    out_x[idx] = px * inv;
    out_y[idx] = py * inv;
    out_z[idx] = pz * inv;
}

__global__ void dp45_rk_stage_2_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ k1x, const double * __restrict__ k1y, const double * __restrict__ k1z,
    const double * __restrict__ k2x, const double * __restrict__ k2y, const double * __restrict__ k2z,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double host_dt, double a1, double a2,
    const AdaptiveDeviceControl *adaptive_control)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const double dt = adaptive_attempt_dt(adaptive_control, host_dt);

    double px = mx[idx] + dt * (a1 * k1x[idx] + a2 * k2x[idx]);
    double py = my[idx] + dt * (a1 * k1y[idx] + a2 * k2y[idx]);
    double pz = mz[idx] + dt * (a1 * k1z[idx] + a2 * k2z[idx]);

    double norm = sqrt(px * px + py * py + pz * pz);
    double inv = (norm > 0.0) ? 1.0 / norm : 0.0;
    out_x[idx] = px * inv;
    out_y[idx] = py * inv;
    out_z[idx] = pz * inv;
}

__global__ void dp45_rk_stage_4_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ k1x, const double * __restrict__ k1y, const double * __restrict__ k1z,
    const double * __restrict__ k2x, const double * __restrict__ k2y, const double * __restrict__ k2z,
    const double * __restrict__ k3x, const double * __restrict__ k3y, const double * __restrict__ k3z,
    const double * __restrict__ k4x, const double * __restrict__ k4y, const double * __restrict__ k4z,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double host_dt, double a1, double a2, double a3, double a4,
    const AdaptiveDeviceControl *adaptive_control)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const double dt = adaptive_attempt_dt(adaptive_control, host_dt);

    double px = mx[idx] + dt * (a1*k1x[idx] + a2*k2x[idx] + a3*k3x[idx] + a4*k4x[idx]);
    double py = my[idx] + dt * (a1*k1y[idx] + a2*k2y[idx] + a3*k3y[idx] + a4*k4y[idx]);
    double pz = mz[idx] + dt * (a1*k1z[idx] + a2*k2z[idx] + a3*k3z[idx] + a4*k4z[idx]);

    double norm = sqrt(px*px + py*py + pz*pz);
    double inv = (norm > 0.0) ? 1.0 / norm : 0.0;
    out_x[idx] = px * inv;
    out_y[idx] = py * inv;
    out_z[idx] = pz * inv;
}

__global__ void dp45_rk_stage_5_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ k1x, const double * __restrict__ k1y, const double * __restrict__ k1z,
    const double * __restrict__ k2x, const double * __restrict__ k2y, const double * __restrict__ k2z,
    const double * __restrict__ k3x, const double * __restrict__ k3y, const double * __restrict__ k3z,
    const double * __restrict__ k4x, const double * __restrict__ k4y, const double * __restrict__ k4z,
    const double * __restrict__ k5x, const double * __restrict__ k5y, const double * __restrict__ k5z,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double host_dt, double a1, double a2, double a3, double a4, double a5,
    const AdaptiveDeviceControl *adaptive_control)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const double dt = adaptive_attempt_dt(adaptive_control, host_dt);

    double px = mx[idx] + dt * (a1*k1x[idx] + a2*k2x[idx] + a3*k3x[idx] + a4*k4x[idx] + a5*k5x[idx]);
    double py = my[idx] + dt * (a1*k1y[idx] + a2*k2y[idx] + a3*k3y[idx] + a4*k4y[idx] + a5*k5y[idx]);
    double pz = mz[idx] + dt * (a1*k1z[idx] + a2*k2z[idx] + a3*k3z[idx] + a4*k4z[idx] + a5*k5z[idx]);

    double norm = sqrt(px*px + py*py + pz*pz);
    double inv = (norm > 0.0) ? 1.0 / norm : 0.0;
    out_x[idx] = px * inv;
    out_y[idx] = py * inv;
    out_z[idx] = pz * inv;
}

/* ── DP45 error estimate kernel ──
 *
 * Computes per-cell error norm from the 7 stages (e_i weights):
 *   err = dt * |sum(e_i * k_i)|
 * Writes per-cell squared error norm to a scratch buffer for reduction.
 */

__global__ void dp45_error_kernel(
    const double * __restrict__ k1x, const double * __restrict__ k1y, const double * __restrict__ k1z,
    const double * __restrict__ k3x, const double * __restrict__ k3y, const double * __restrict__ k3z,
    const double * __restrict__ k4x, const double * __restrict__ k4y, const double * __restrict__ k4z,
    const double * __restrict__ k5x, const double * __restrict__ k5y, const double * __restrict__ k5z,
    const double * __restrict__ k6x, const double * __restrict__ k6y, const double * __restrict__ k6z,
    const double * __restrict__ k7x, const double * __restrict__ k7y, const double * __restrict__ k7z,
    const double * __restrict__ m0x, const double * __restrict__ m0y, const double * __restrict__ m0z,
    const double * __restrict__ m1x, const double * __restrict__ m1y, const double * __restrict__ m1z,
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

    // DP45 error weights: E1=71/57600, E3=-71/16695, E4=71/1920, E5=-17253/339200, E6=22/525, E7=-1/40
        const double E1 = 71.0 / 57600.0;
        const double E3 = -71.0 / 16695.0;
        const double E4 = 71.0 / 1920.0;
        const double E5 = -17253.0 / 339200.0;
        const double E6 = 22.0 / 525.0;
        const double E7 = -1.0 / 40.0;

        const double ex = dt * (E1*k1x[idx] + E3*k3x[idx] + E4*k4x[idx] + E5*k5x[idx] + E6*k6x[idx] + E7*k7x[idx]);
        const double ey = dt * (E1*k1y[idx] + E3*k3y[idx] + E4*k4y[idx] + E5*k5y[idx] + E6*k6y[idx] + E7*k7y[idx]);
        const double ez = dt * (E1*k1z[idx] + E3*k3z[idx] + E4*k4z[idx] + E5*k5z[idx] + E6*k6z[idx] + E7*k7z[idx]);

        const double m0_norm = sqrt(m0x[idx] * m0x[idx] +
                                    m0y[idx] * m0y[idx] +
                                    m0z[idx] * m0z[idx]);
        const double m1_norm = sqrt(m1x[idx] * m1x[idx] +
                                    m1y[idx] * m1y[idx] +
                                    m1z[idx] * m1z[idx]);
        const double scale = atol + rtol * fmax(m0_norm, m1_norm);
        local_error_sq = (ex*ex + ey*ey + ez*ez) / (scale * scale);
        const auto metrics = adaptive_local_metrics(
            m0x[idx], m0y[idx], m0z[idx],
            m1x[idx], m1y[idx], m1z[idx]);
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

/* ── Copy vector field ── */

static void copy_field_d2d(DeviceVectorField &dst, const DeviceVectorField &src, uint64_t n, cudaStream_t stream) {
    size_t bytes = n * sizeof(double);
    cudaMemcpyAsync(dst.x, src.x, bytes, cudaMemcpyDeviceToDevice, stream);
    cudaMemcpyAsync(dst.y, src.y, bytes, cudaMemcpyDeviceToDevice, stream);
    cudaMemcpyAsync(dst.z, src.z, bytes, cudaMemcpyDeviceToDevice, stream);
}

/* ── Compute fields + LLG RHS ──
 *
 * Assumes ctx.m already contains the stage state.
 * Stores result in the specified output buffer.
 */

static double slonczewski_time_factor(const Context &ctx, double evaluation_time, uint64_t stage_id) {
    if (ctx.slonczewski_time_program.empty()) return 1.0;
    double physical_time = ctx.slonczewski_time_origin_s + evaluation_time;
    const double tolerance = 8.0 * DBL_EPSILON * std::abs(physical_time);
    const auto upper = std::lower_bound(
        ctx.slonczewski_time_events_s.begin(), ctx.slonczewski_time_events_s.end(),
        physical_time);
    auto event = upper;
    if (upper != ctx.slonczewski_time_events_s.begin()) {
        const auto previous = upper - 1;
        if (upper == ctx.slonczewski_time_events_s.end() ||
            std::abs(*previous - physical_time) <= std::abs(*upper - physical_time)) {
            event = previous;
        }
    }
    if (event != ctx.slonczewski_time_events_s.end() && std::abs(*event - physical_time) <= tolerance) {
        if (stage_id == 1) physical_time = std::nextafter(*event, INFINITY);
        if (stage_id == 6 || stage_id == 7) physical_time = std::nextafter(*event, -INFINITY);
    }
    return fullmag_time_expression_eval(
        ctx.slonczewski_time_program.data(), ctx.slonczewski_time_program.size(), physical_time);
}

static bool compute_rhs_into(Context &ctx, DeviceVectorField &rhs_out,
    int n, int grid, double gamma_bar, double alpha, double evaluation_time,
    uint64_t stage_id, bool allow_host_boundaries = true,
    cudaStream_t stream = nullptr)
{
    launch_project_frozen_fp64(ctx, stream);
    if (ctx.enable_exchange) {
        launch_exchange_field_fp64(ctx, stream);
        if (allow_host_boundaries && poll_interrupt(ctx)) {
            abort_step_after_interrupt(ctx);
            return false;
        }
    }
    if (ctx.enable_demag) {
        launch_demag_field_fp64(ctx);
        if (allow_host_boundaries && poll_interrupt(ctx)) {
            abort_step_after_interrupt(ctx);
            return false;
        }
    }
    const bool fuse_local_pipeline = context_local_pipeline_fusion_is_resolved(ctx);
    const bool has_local_spin_torques = ctx.has_slonczewski_stt || ctx.has_sot;
    if (fuse_local_pipeline && !has_local_spin_torques) {
        if (!launch_effective_field_and_base_llg_rhs_fp64(
                ctx, evaluation_time, rhs_out, stream)) return false;
    } else {
        if (!fuse_local_pipeline) {
            launch_effective_field_fp64(ctx, evaluation_time, stream);
            if (allow_host_boundaries && poll_interrupt(ctx)) {
                abort_step_after_interrupt(ctx);
                return false;
            }
        }
        auto stt = stt_params_from_ctx(ctx);
        if (!ctx.slonczewski_time_program.empty()) {
            stt.stt_cpp_pf *= slonczewski_time_factor(ctx, evaluation_time, stage_id);
            if (!std::isfinite(stt.stt_cpp_pf)) {
                ctx.last_error = "Slonczewski time expression produced a non-finite current at an RK stage";
                ctx.fsal_valid = false;
                restore_m_from_tmp(ctx);
                return false;
            }
        }
        const auto sot = sot_params_from_ctx(ctx);
        if (fuse_local_pipeline) {
            if (!launch_effective_field_and_local_spin_rhs_fp64(
                    ctx, evaluation_time, rhs_out, stt, sot, stream)) return false;
        } else {
            llg_rhs_fp64_kernel<<<grid, 256, 0, stream>>>(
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
                ctx, "DP45 fp64 LLG RHS launch");
        }
    }
    if (ctx.gpu_transport_rhs.active) {
        if (!allow_host_boundaries) {
            ctx.last_error = "adaptive_device_loop_gpu_transport_unsupported";
            return false;
        }
        const auto role = stage_id == 7
            ? GpuTransportStageRole::EndpointCandidate : GpuTransportStageRole::Rhs;
        if (!context_evaluate_gpu_transport_rhs(
                ctx, ctx.m, evaluation_time,
                ctx.gpu_transport_active_attempt_id, stage_id, role) ||
            !launch_add_gpu_transport_torque_fp64(ctx, ctx.m, rhs_out)) {
            return false;
        }
    }
    if (!elastodynamics::elasto_add_barnett_torque_fp64(ctx, ctx.m, rhs_out, stream)) {
        return false;
    }
    if (allow_host_boundaries && poll_interrupt(ctx)) {
        abort_step_after_interrupt(ctx);
        return false;
    }
    return true;
}

/* ── Max reduction for error ── */

static AdaptiveErrorPolicy reduce_error_policy(Context &ctx, uint64_t n, double dt) {
    const uint64_t blocks = (n + 255ULL) / 256ULL;
    return reduce_adaptive_error_policy(
        ctx, ctx.reduction_scratch, blocks, blocks, dt, 0.2);
}

static void finish_dp45_accepted_step_fp64(
    Context &ctx,
    double dt,
    double dt_next,
    fullmag_fdm_step_stats *stats)
{
    launch_project_frozen_fp64(ctx, nullptr);
    context_stage_fsal_accepted_step(ctx, dt);
    context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
    if (!fullmag_fdm_should_fill_step_stats(ctx)) {
        fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt, dt_next);
        return;
    }
    const double e_ex =
        ctx.enable_exchange ? launch_exchange_energy_fp64(ctx) : 0.0;
    const double e_demag = launch_demag_energy_fp64(ctx);
    const double e_ext = launch_external_energy_fp64(ctx);
    const double e_aniso = reduce_uniaxial_anisotropy_energy_fp64(ctx);
    const double e_cubic = reduce_cubic_anisotropy_energy_fp64(ctx);
    const double e_dmi = reduce_dmi_energy_fp64(ctx);
    const double e_mel = reduce_magnetoelastic_energy_fp64(ctx);
    const double max_h_eff = reduce_max_norm_fp64(
        ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
    const double max_h_demag = ctx.enable_demag
        ? reduce_max_norm_fp64(
            ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z,
            ctx.cell_count)
        : 0.0;
    const double max_torque = reduce_max_cross_norm_fp64(
        ctx,
        ctx.m.x, ctx.m.y, ctx.m.z,
        ctx.work.x, ctx.work.y, ctx.work.z,
        ctx.cell_count);
    const double max_dm_dt = reduce_max_norm_fp64(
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

static bool enqueue_dp45_adaptive_attempt_fp64(
    Context &ctx,
    int n,
    int grid,
    double gamma_bar,
    double alpha,
    double step_start_time,
    cudaStream_t stream)
{
    const auto *control = ctx.adaptive_policy_scratch;
    // Stage 1 (k1) is already populated in ctx.k1 before the retry WHILE loop
    // (either reused from ctx.k_fsal or evaluated once on m0 == ctx.tmp).
    dp45_rk_stage_1_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const double *>(ctx.tmp.x),
        static_cast<const double *>(ctx.tmp.y),
        static_cast<const double *>(ctx.tmp.z),
        static_cast<const double *>(ctx.k1.x),
        static_cast<const double *>(ctx.k1.y),
        static_cast<const double *>(ctx.k1.z),
        static_cast<double *>(ctx.m.x),
        static_cast<double *>(ctx.m.y),
        static_cast<double *>(ctx.m.z),
        n, 0.0, A21, control);
    if (!compute_rhs_into(
            ctx, ctx.k2, n, grid, gamma_bar, alpha, step_start_time,
            2, false, stream)) return false;

    dp45_rk_stage_2_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const double *>(ctx.tmp.x),
        static_cast<const double *>(ctx.tmp.y),
        static_cast<const double *>(ctx.tmp.z),
        static_cast<const double *>(ctx.k1.x),
        static_cast<const double *>(ctx.k1.y),
        static_cast<const double *>(ctx.k1.z),
        static_cast<const double *>(ctx.k2.x),
        static_cast<const double *>(ctx.k2.y),
        static_cast<const double *>(ctx.k2.z),
        static_cast<double *>(ctx.m.x),
        static_cast<double *>(ctx.m.y),
        static_cast<double *>(ctx.m.z),
        n, 0.0, A31, A32, control);
    if (!compute_rhs_into(
            ctx, ctx.k3, n, grid, gamma_bar, alpha, step_start_time,
            3, false, stream)) return false;

    dp45_rk_stage_4_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const double *>(ctx.tmp.x),
        static_cast<const double *>(ctx.tmp.y),
        static_cast<const double *>(ctx.tmp.z),
        static_cast<const double *>(ctx.k1.x),
        static_cast<const double *>(ctx.k1.y),
        static_cast<const double *>(ctx.k1.z),
        static_cast<const double *>(ctx.k2.x),
        static_cast<const double *>(ctx.k2.y),
        static_cast<const double *>(ctx.k2.z),
        static_cast<const double *>(ctx.k3.x),
        static_cast<const double *>(ctx.k3.y),
        static_cast<const double *>(ctx.k3.z),
        static_cast<const double *>(ctx.k3.x),
        static_cast<const double *>(ctx.k3.y),
        static_cast<const double *>(ctx.k3.z),
        static_cast<double *>(ctx.m.x),
        static_cast<double *>(ctx.m.y),
        static_cast<double *>(ctx.m.z),
        n, 0.0, A41, A42, A43, 0.0, control);
    if (!compute_rhs_into(
            ctx, ctx.k4, n, grid, gamma_bar, alpha, step_start_time,
            4, false, stream)) return false;

    dp45_rk_stage_4_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const double *>(ctx.tmp.x),
        static_cast<const double *>(ctx.tmp.y),
        static_cast<const double *>(ctx.tmp.z),
        static_cast<const double *>(ctx.k1.x),
        static_cast<const double *>(ctx.k1.y),
        static_cast<const double *>(ctx.k1.z),
        static_cast<const double *>(ctx.k2.x),
        static_cast<const double *>(ctx.k2.y),
        static_cast<const double *>(ctx.k2.z),
        static_cast<const double *>(ctx.k3.x),
        static_cast<const double *>(ctx.k3.y),
        static_cast<const double *>(ctx.k3.z),
        static_cast<const double *>(ctx.k4.x),
        static_cast<const double *>(ctx.k4.y),
        static_cast<const double *>(ctx.k4.z),
        static_cast<double *>(ctx.m.x),
        static_cast<double *>(ctx.m.y),
        static_cast<double *>(ctx.m.z),
        n, 0.0, A51, A52, A53, A54, control);
    if (!compute_rhs_into(
            ctx, ctx.k5, n, grid, gamma_bar, alpha, step_start_time,
            5, false, stream)) return false;

    dp45_rk_stage_5_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const double *>(ctx.tmp.x),
        static_cast<const double *>(ctx.tmp.y),
        static_cast<const double *>(ctx.tmp.z),
        static_cast<const double *>(ctx.k1.x),
        static_cast<const double *>(ctx.k1.y),
        static_cast<const double *>(ctx.k1.z),
        static_cast<const double *>(ctx.k2.x),
        static_cast<const double *>(ctx.k2.y),
        static_cast<const double *>(ctx.k2.z),
        static_cast<const double *>(ctx.k3.x),
        static_cast<const double *>(ctx.k3.y),
        static_cast<const double *>(ctx.k3.z),
        static_cast<const double *>(ctx.k4.x),
        static_cast<const double *>(ctx.k4.y),
        static_cast<const double *>(ctx.k4.z),
        static_cast<const double *>(ctx.k5.x),
        static_cast<const double *>(ctx.k5.y),
        static_cast<const double *>(ctx.k5.z),
        static_cast<double *>(ctx.m.x),
        static_cast<double *>(ctx.m.y),
        static_cast<double *>(ctx.m.z),
        n, 0.0, A61, A62, A63, A64, A65, control);
    if (!compute_rhs_into(
            ctx, ctx.k6, n, grid, gamma_bar, alpha, step_start_time,
            6, false, stream)) return false;

    dp45_rk_stage_5_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const double *>(ctx.tmp.x),
        static_cast<const double *>(ctx.tmp.y),
        static_cast<const double *>(ctx.tmp.z),
        static_cast<const double *>(ctx.k1.x),
        static_cast<const double *>(ctx.k1.y),
        static_cast<const double *>(ctx.k1.z),
        static_cast<const double *>(ctx.k3.x),
        static_cast<const double *>(ctx.k3.y),
        static_cast<const double *>(ctx.k3.z),
        static_cast<const double *>(ctx.k4.x),
        static_cast<const double *>(ctx.k4.y),
        static_cast<const double *>(ctx.k4.z),
        static_cast<const double *>(ctx.k5.x),
        static_cast<const double *>(ctx.k5.y),
        static_cast<const double *>(ctx.k5.z),
        static_cast<const double *>(ctx.k6.x),
        static_cast<const double *>(ctx.k6.y),
        static_cast<const double *>(ctx.k6.z),
        static_cast<double *>(ctx.m.x),
        static_cast<double *>(ctx.m.y),
        static_cast<double *>(ctx.m.z),
        n, 0.0, B1, B3, B4, B5, B6, control);
    if (!compute_rhs_into(
            ctx, ctx.k_fsal, n, grid, gamma_bar, alpha, step_start_time,
            7, false, stream)) return false;

    dp45_error_kernel<<<grid, 256, 0, stream>>>(
        static_cast<const double *>(ctx.k1.x),
        static_cast<const double *>(ctx.k1.y),
        static_cast<const double *>(ctx.k1.z),
        static_cast<const double *>(ctx.k3.x),
        static_cast<const double *>(ctx.k3.y),
        static_cast<const double *>(ctx.k3.z),
        static_cast<const double *>(ctx.k4.x),
        static_cast<const double *>(ctx.k4.y),
        static_cast<const double *>(ctx.k4.z),
        static_cast<const double *>(ctx.k5.x),
        static_cast<const double *>(ctx.k5.y),
        static_cast<const double *>(ctx.k5.z),
        static_cast<const double *>(ctx.k6.x),
        static_cast<const double *>(ctx.k6.y),
        static_cast<const double *>(ctx.k6.z),
        static_cast<const double *>(ctx.k_fsal.x),
        static_cast<const double *>(ctx.k_fsal.y),
        static_cast<const double *>(ctx.k_fsal.z),
        static_cast<const double *>(ctx.tmp.x),
        static_cast<const double *>(ctx.tmp.y),
        static_cast<const double *>(ctx.tmp.z),
        static_cast<const double *>(ctx.m.x),
        static_cast<const double *>(ctx.m.y),
        static_cast<const double *>(ctx.m.z),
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

static bool build_dp45_adaptive_graph_fp64(
    Context &ctx,
    int n,
    int grid,
    double gamma_bar,
    double alpha,
    double step_start_time)
{
    cudaStream_t capture_stream = nullptr;
    if (!context_begin_adaptive_step_graph_fsal_capture(
            ctx, capture_stream)) return false;
    const bool k1_enqueued = compute_rhs_into(
        ctx, ctx.k1, n, grid, gamma_bar, alpha, step_start_time,
        1, false, capture_stream);
    if (!context_switch_adaptive_step_graph_to_attempt_capture(
            ctx, capture_stream, k1_enqueued)) return false;
    const bool enqueued = enqueue_dp45_adaptive_attempt_fp64(
        ctx, n, grid, gamma_bar, alpha, step_start_time, capture_stream);
    return context_finish_adaptive_step_graph_body_capture(
        ctx,
        capture_stream,
        enqueued,
        FULLMAG_FDM_INTEGRATOR_DP45,
        FULLMAG_FDM_PRECISION_DOUBLE);
}

static void launch_dp45_adaptive_graph_step_fp64(
    Context &ctx,
    double dt,
    fullmag_fdm_step_stats *stats,
    int n,
    int grid,
    double gamma_bar,
    double alpha,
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
            FULLMAG_FDM_PRECISION_DOUBLE) &&
        !build_dp45_adaptive_graph_fp64(
            ctx, n, grid, gamma_bar, alpha, step_start_time)) return;

    AdaptiveDeviceControl initial{};
    initial.dt_candidate = dt;
    initial.previous_error = ctx.adaptive_previous_error;
    initial.has_previous_error =
        ctx.adaptive_has_previous_error ? 1U : 0U;
    initial.decision = ADAPTIVE_DEVICE_DECISION_RETRY;
    AdaptiveDeviceControl terminal{};
    ctx.trial_dt = dt;
    if (!context_launch_adaptive_step_graph(ctx, initial, terminal)) return;
    context_record_adaptive_numerics_terminal(ctx, terminal, 4);

    ctx.adaptive_attempt_trace_count = terminal.attempt_index + 1;
    ctx.adaptive_rejected_attempts = terminal.next_rejected_attempts;
    if (poll_interrupt(ctx)) {
        context_invalidate_fsal_cache(
            ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
        copy_field_d2d(ctx.m, ctx.tmp, ctx.cell_count, nullptr);
        ctx.step_interrupted = true;
        return;
    }
    if (terminal.decision != ADAPTIVE_DEVICE_DECISION_ACCEPTED) {
        context_invalidate_fsal_cache(
            ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
        copy_field_d2d(ctx.m, ctx.tmp, ctx.cell_count, nullptr);
        context_refresh_observables(ctx);
        ctx.last_error = adaptive_device_terminal_reason(terminal.reason);
        return;
    }
    ctx.adaptive_has_previous_error = terminal.has_previous_error != 0;
    ctx.adaptive_previous_error = terminal.previous_error;
    finish_dp45_accepted_step_fp64(
        ctx, terminal.dt_attempt, terminal.dt_candidate, stats);
}

bool launch_dp45_adaptive_batch_fp64(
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
    const double alpha = ctx.alpha;
    const double gamma_bar = ctx.gamma / (1.0 + alpha * alpha);
    if (!context_adaptive_step_graph_key_matches(
            ctx,
            FULLMAG_FDM_INTEGRATOR_DP45,
            FULLMAG_FDM_PRECISION_DOUBLE) &&
        !build_dp45_adaptive_graph_fp64(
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

/* ── Coupled Elastodynamics DP45 + Cubic Hermite + FSAL Kernels & Driver ── */

__global__ void dp45_coupled_stage_unnorm_kernel(
    const double * __restrict__ m0x, const double * __restrict__ m0y, const double * __restrict__ m0z,
    const double * __restrict__ k1x, const double * __restrict__ k1y, const double * __restrict__ k1z,
    const double * __restrict__ k2x, const double * __restrict__ k2y, const double * __restrict__ k2z,
    const double * __restrict__ k3x, const double * __restrict__ k3y, const double * __restrict__ k3z,
    const double * __restrict__ k4x, const double * __restrict__ k4y, const double * __restrict__ k4z,
    const double * __restrict__ k5x, const double * __restrict__ k5y, const double * __restrict__ k5z,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double dt, double a1, double a2, double a3, double a4, double a5)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    double dx = a1 * k1x[idx];
    double dy = a1 * k1y[idx];
    double dz = a1 * k1z[idx];
    if (a2 != 0.0) { dx += a2 * k2x[idx]; dy += a2 * k2y[idx]; dz += a2 * k2z[idx]; }
    if (a3 != 0.0) { dx += a3 * k3x[idx]; dy += a3 * k3y[idx]; dz += a3 * k3z[idx]; }
    if (a4 != 0.0) { dx += a4 * k4x[idx]; dy += a4 * k4y[idx]; dz += a4 * k4z[idx]; }
    if (a5 != 0.0) { dx += a5 * k5x[idx]; dy += a5 * k5y[idx]; dz += a5 * k5z[idx]; }
    out_x[idx] = m0x[idx] + dt * dx;
    out_y[idx] = m0y[idx] + dt * dy;
    out_z[idx] = m0z[idx] + dt * dz;
}

__global__ void dp45_coupled_scale_buf_kernel(double * __restrict__ buf, uint64_t len, double scale) {
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < len) buf[i] *= scale;
}

__global__ void dp45_coupled_linear_pred_m_kernel(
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

__device__ inline void dp45_atomic_max_double(double *addr, double val) {
    unsigned long long *ull = reinterpret_cast<unsigned long long *>(addr);
    unsigned long long old = *ull, assumed;
    do {
        assumed = old;
        if (__longlong_as_double(assumed) >= val) break;
        old = atomicCAS(ull, assumed, __double_as_longlong(val));
    } while (assumed != old);
}

__global__ void dp45_coupled_error_and_rot_kernel(
    const double * __restrict__ k1x, const double * __restrict__ k1y, const double * __restrict__ k1z,
    const double * __restrict__ k3x, const double * __restrict__ k3y, const double * __restrict__ k3z,
    const double * __restrict__ k4x, const double * __restrict__ k4y, const double * __restrict__ k4z,
    const double * __restrict__ k5x, const double * __restrict__ k5y, const double * __restrict__ k5z,
    const double * __restrict__ k6x, const double * __restrict__ k6y, const double * __restrict__ k6z,
    const double * __restrict__ k7x, const double * __restrict__ k7y, const double * __restrict__ k7z,
    const double * __restrict__ m0x, const double * __restrict__ m0y, const double * __restrict__ m0z,
    const double * __restrict__ m1x, const double * __restrict__ m1y, const double * __restrict__ m1z,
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

        const double sx = fmax(atol_m + rtol_m * fmax(fabs(m0x[idx]), fabs(m1x[idx])), 1.0e-30);
        const double sy = fmax(atol_m + rtol_m * fmax(fabs(m0y[idx]), fabs(m1y[idx])), 1.0e-30);
        const double sz = fmax(atol_m + rtol_m * fmax(fabs(m0z[idx]), fabs(m1z[idx])), 1.0e-30);
        eta_loc = fmax(ex / sx, fmax(ey / sy, ez / sz));

        const double dot = fmin(fmax(m0x[idx]*m1x[idx] + m0y[idx]*m1y[idx] + m0z[idx]*m1z[idx], -1.0), 1.0);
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
        dp45_atomic_max_double(out_max_eta_m, seta[0]);
        dp45_atomic_max_double(out_max_rot, srot[0]);
    }
}

__global__ void dp45_coupled_record_attempt_kernel(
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

static void launch_coupled_dp45_step_fp64(
    Context &ctx,
    double dt,
    fullmag_fdm_step_stats *stats,
    int n,
    int grid,
    double gamma_bar,
    double alpha,
    double step_start_time)
{
    auto *ws = ctx.elasto_ws;
    cudaStream_t stream = context_orchestration_stream(ctx);
    const bool is_quasistatic = (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC);
    const uint32_t m_blocks = static_cast<uint32_t>((ws->n_cells + 255u) / 256u);
    const uint32_t m3_blocks = static_cast<uint32_t>((3u * ws->n_cells + 255u) / 256u);

    /* Snapshot initial magnetic & mechanical state before attempt loop */
    copy_field_d2d(ctx.tmp, ctx.m, ctx.cell_count, stream);
    if (!elastodynamics::elasto_snapshot_state_to_pre_step(ctx, stream)) return;

    constexpr double C[6] = {0.0, 1.0 / 5.0, 3.0 / 10.0, 4.0 / 5.0, 8.0 / 9.0, 1.0};

    auto advance_stage_mechanics = [&](double c_prev, double c_cur, double h_try) -> bool {
        if (is_quasistatic) {
            return elastodynamics::elasto_solve_quasistatic(ctx, step_start_time + c_cur * h_try, false, stream);
        }
        const double dt_stage = (c_cur - c_prev) * h_try;
        if (dt_stage <= 0.0) return true;
        dp45_coupled_linear_pred_m_kernel<<<m_blocks, 256u, 0, stream>>>(
            ws->d_hermite_m0, ws->d_hermite_h_dm0, c_prev, ws->n_cells, ws->d_cell_m_stage_a);
        dp45_coupled_linear_pred_m_kernel<<<m_blocks, 256u, 0, stream>>>(
            ws->d_hermite_m0, ws->d_hermite_h_dm0, c_cur, ws->n_cells, ws->d_cell_m_stage_b);
        return elastodynamics::elasto_advance_stage_subcycled(
            ctx, step_start_time + c_prev * h_try, dt_stage,
            ws->d_cell_m_stage_a, ws->d_cell_m_stage_b, stream);
    };

    auto refresh_h_mel_for_current_m = [&](double t_eval) -> bool {
        if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, stream)) {
            return false;
        }
        return elastodynamics::elasto_compute_h_mel_and_energies(ctx, t_eval, true, stream);
    };

    const int max_retries = ctx.adaptive_enabled
        ? static_cast<int>(FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1)
        : 1;
    for (int attempt = 0; attempt < max_retries; ++attempt) {
        ctx.trial_dt = dt;
        if (attempt == 0) {
            const FsalReuseDecision fsal_decision = rhs_allows_coupled_fsal_reuse(ctx);
            context_note_fsal_decision(ctx, fsal_decision);
            if (fsal_decision.allowed) {
                copy_field_d2d(ctx.k1, ctx.k_fsal, ctx.cell_count, stream);
            } else {
                if (is_quasistatic) {
                    if (!elastodynamics::elasto_solve_quasistatic(ctx, step_start_time, false, stream)) return;
                } else {
                    if (!refresh_h_mel_for_current_m(step_start_time)) return;
                }
                if (!compute_rhs_into(ctx, ctx.k1, n, grid, gamma_bar, alpha, step_start_time, 1, true, stream)) return;
            }
            if (abort_step_from_tmp(ctx)) return;
        }

        /* Push m0 and h*k1 into non-aliased Hermite endpoint buffers (plus k1 -> d_cell_dm_dt for Barnett/EdH) */
        if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.tmp, ws->d_hermite_m0, stream) ||
            !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k1, ws->d_hermite_h_dm0, stream)) {
            return;
        }
        if (ws->has_any_barnett && ws->d_cell_dm_dt != nullptr) {
            if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k1, ws->d_cell_dm_dt, stream)) return;
            ws->has_dm_dt = true;
        }
        dp45_coupled_scale_buf_kernel<<<m3_blocks, 256u, 0, stream>>>(ws->d_hermite_h_dm0, 3u * ws->n_cells, dt);

        /* Stage 2 at c2 = 1/5 (unnormalized intermediate matching Task 7 lin_comb_m!) */
        dp45_coupled_stage_unnorm_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, A21, 0.0, 0.0, 0.0, 0.0);
        if (!advance_stage_mechanics(C[0], C[1], dt)) return;
        if (!is_quasistatic && !refresh_h_mel_for_current_m(step_start_time + C[1] * dt)) return;
        if (!compute_rhs_into(ctx, ctx.k2, n, grid, gamma_bar, alpha, step_start_time + C[1] * dt, 2, true, stream)) return;
        if (abort_step_from_tmp(ctx)) return;

        /* Stage 3 at c3 = 3/10 */
        dp45_coupled_stage_unnorm_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k2.x), static_cast<const double*>(ctx.k2.y), static_cast<const double*>(ctx.k2.z),
            nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, A31, A32, 0.0, 0.0, 0.0);
        if (!advance_stage_mechanics(C[1], C[2], dt)) return;
        if (!is_quasistatic && !refresh_h_mel_for_current_m(step_start_time + C[2] * dt)) return;
        if (!compute_rhs_into(ctx, ctx.k3, n, grid, gamma_bar, alpha, step_start_time + C[2] * dt, 3, true, stream)) return;
        if (abort_step_from_tmp(ctx)) return;

        /* Stage 4 at c4 = 4/5 */
        dp45_coupled_stage_unnorm_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k2.x), static_cast<const double*>(ctx.k2.y), static_cast<const double*>(ctx.k2.z),
            static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
            nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, A41, A42, A43, 0.0, 0.0);
        if (!advance_stage_mechanics(C[2], C[3], dt)) return;
        if (!is_quasistatic && !refresh_h_mel_for_current_m(step_start_time + C[3] * dt)) return;
        if (!compute_rhs_into(ctx, ctx.k4, n, grid, gamma_bar, alpha, step_start_time + C[3] * dt, 4, true, stream)) return;
        if (abort_step_from_tmp(ctx)) return;

        /* Stage 5 at c5 = 8/9 */
        dp45_coupled_stage_unnorm_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k2.x), static_cast<const double*>(ctx.k2.y), static_cast<const double*>(ctx.k2.z),
            static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
            static_cast<const double*>(ctx.k4.x), static_cast<const double*>(ctx.k4.y), static_cast<const double*>(ctx.k4.z),
            nullptr, nullptr, nullptr,
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, A51, A52, A53, A54, 0.0);
        if (!advance_stage_mechanics(C[3], C[4], dt)) return;
        if (!is_quasistatic && !refresh_h_mel_for_current_m(step_start_time + C[4] * dt)) return;
        if (!compute_rhs_into(ctx, ctx.k5, n, grid, gamma_bar, alpha, step_start_time + C[4] * dt, 5, true, stream)) return;
        if (abort_step_from_tmp(ctx)) return;

        /* Stage 6 at c6 = 1 (save unnormalized m6 & h*k6 for Cubic Hermite corrector!) */
        dp45_coupled_stage_unnorm_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k2.x), static_cast<const double*>(ctx.k2.y), static_cast<const double*>(ctx.k2.z),
            static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
            static_cast<const double*>(ctx.k4.x), static_cast<const double*>(ctx.k4.y), static_cast<const double*>(ctx.k4.z),
            static_cast<const double*>(ctx.k5.x), static_cast<const double*>(ctx.k5.y), static_cast<const double*>(ctx.k5.z),
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, A61, A62, A63, A64, A65);
        if (!advance_stage_mechanics(C[4], C[5], dt)) return;
        if (!is_quasistatic && !refresh_h_mel_for_current_m(context_step_end_time(ctx, step_start_time, dt))) return;
        {
            const IncomingRegionalPulse incoming(ctx);
            if (!compute_rhs_into(ctx, ctx.k6, n, grid, gamma_bar, alpha, context_step_end_time(ctx, step_start_time, dt), 6, true, stream)) return;
        }
        if (abort_step_from_tmp(ctx)) return;

        if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_hermite_m1, stream) ||
            !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k6, ws->d_hermite_h_dm1, stream)) {
            return;
        }
        dp45_coupled_scale_buf_kernel<<<m3_blocks, 256u, 0, stream>>>(ws->d_hermite_h_dm1, 3u * ws->n_cells, dt);

        /* 5th-order candidate m_next (normalized!) */
        dp45_rk_stage_5_kernel<<<grid, 256, 0, stream>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
            static_cast<const double*>(ctx.k4.x), static_cast<const double*>(ctx.k4.y), static_cast<const double*>(ctx.k4.z),
            static_cast<const double*>(ctx.k5.x), static_cast<const double*>(ctx.k5.y), static_cast<const double*>(ctx.k5.z),
            static_cast<const double*>(ctx.k6.x), static_cast<const double*>(ctx.k6.y), static_cast<const double*>(ctx.k6.z),
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, B1, B3, B4, B5, B6, nullptr);
        if (abort_step_from_tmp(ctx)) return;

        /* Mandatory Cubic Hermite Corrector BEFORE Stage 7 FSAL (03:679-685)! */
        double eta_u = 0.0;
        const double atol_u = (ws->adaptive_u_atol_m > 0.0) ? ws->adaptive_u_atol_m : 1.0e-18;
        const double rtol_u = (ws->adaptive_u_rtol > 0.0)
            ? ws->adaptive_u_rtol
            : std::max(ctx.adaptive_rtol, std::max(ctx.adaptive_atol, 1.0e-12));
        if (is_quasistatic) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, context_step_end_time(ctx, step_start_time, dt), false, stream)) return;
        } else {
            if (!elastodynamics::elasto_advance_hermite_corrector_on_stages(
                    ctx, step_start_time, dt, C, 6u,
                    ws->d_hermite_m0, ws->d_hermite_h_dm0,
                    ws->d_hermite_m1, ws->d_hermite_h_dm1,
                    atol_u, rtol_u, eta_u, stream)) {
                return;
            }
            if (!refresh_h_mel_for_current_m(context_step_end_time(ctx, step_start_time, dt))) return;
        }

        /* Stage 7 (FSAL): k7 = f(t + dt, m_next, mech_corr) */
        const double endpoint_time = context_step_end_time(ctx, step_start_time, dt);
        const auto evaluate_endpoint = [&]() {
            return compute_rhs_into(ctx, ctx.k_fsal, n, grid, gamma_bar, alpha,
                endpoint_time, 7, true, stream) && !abort_step_from_tmp(ctx);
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
            const double atol_m = std::max(ctx.adaptive_atol, 1.0e-15);
            const double rtol_m = std::max(ctx.adaptive_rtol, 0.0);
            dp45_coupled_error_and_rot_kernel<<<grid, 256, 0, stream>>>(
                static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
                static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
                static_cast<const double*>(ctx.k4.x), static_cast<const double*>(ctx.k4.y), static_cast<const double*>(ctx.k4.z),
                static_cast<const double*>(ctx.k5.x), static_cast<const double*>(ctx.k5.y), static_cast<const double*>(ctx.k5.z),
                static_cast<const double*>(ctx.k6.x), static_cast<const double*>(ctx.k6.y), static_cast<const double*>(ctx.k6.z),
                static_cast<const double*>(ctx.k_fsal.x), static_cast<const double*>(ctx.k_fsal.y), static_cast<const double*>(ctx.k_fsal.z),
                static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
                static_cast<const double*>(ctx.m.x), static_cast<const double*>(ctx.m.y), static_cast<const double*>(ctx.m.z),
                ctx.active_mask, ctx.frozen_mask,
                ctx.has_active_mask ? 1 : 0, ctx.has_frozen_mask ? 1 : 0,
                n, dt, atol_m, rtol_m, &ws->d_energy_reduce[6], &ws->d_energy_reduce[7]);

            double host_err[2] = {0.0, 0.0};
            const cudaError_t merr = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, host_err, &ws->d_energy_reduce[6], 2u * sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (merr != cudaSuccess) { set_cuda_error(ctx, "coupled_dp45.err_d2h", merr); return; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, 2u * sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);

            const double eta_m = host_err[0];
            const double max_rot = host_err[1];
            const double eta_total = std::max(eta_m, eta_u);
            const bool spin_rot_exceeded =
                (ctx.has_adaptive_max_spin_rotation && ctx.adaptive_max_spin_rotation > 0.0 &&
                 max_rot > ctx.adaptive_max_spin_rotation);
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
                dp45_coupled_record_attempt_kernel<<<1, 1, 0, stream>>>(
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
                    dp45_coupled_record_attempt_kernel<<<1, 1, 0, stream>>>(
                        ctx.adaptive_attempt_trace_device,
                        static_cast<uint32_t>(attempt),
                        FULLMAG_FDM_ADAPTIVE_ATTEMPT_FAILED,
                        FULLMAG_FDM_ADAPTIVE_ATTEMPT_DT_MIN_EXHAUSTED,
                        dt, finite_err, std::max(fac, 1.0e-12), std::max(dt_shrunk, dt_min));
                    ctx.adaptive_attempt_trace_count = static_cast<uint32_t>(attempt + 1);
                    context_invalidate_fsal_cache(ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
                    copy_field_d2d(ctx.m, ctx.tmp, ctx.cell_count, stream);
                    elastodynamics::elasto_restore_state_from_pre_step(ctx, stream);
                    ctx.last_error = "dt_min_exhausted";
                    return;
                }
                const double dt_retry = std::max(dt_shrunk, dt_min);
                const double ratio = dt_retry / std::max(dt, 1.0e-300);
                dp45_coupled_record_attempt_kernel<<<1, 1, 0, stream>>>(
                    ctx.adaptive_attempt_trace_device,
                    static_cast<uint32_t>(attempt),
                    FULLMAG_FDM_ADAPTIVE_ATTEMPT_RETRY,
                    FULLMAG_FDM_ADAPTIVE_ATTEMPT_ERROR_ABOVE_TOLERANCE,
                    dt, finite_err, ratio, dt_retry);
                ctx.adaptive_attempt_trace_count = static_cast<uint32_t>(attempt + 1);
                dt = dt_retry;
                /* Exact transactional rollback of m AND mechanics; k1 stays valid for retry! */
                copy_field_d2d(ctx.m, ctx.tmp, ctx.cell_count, stream);
                if (!elastodynamics::elasto_restore_state_from_pre_step(ctx, stream)) return;
                continue;
            }
        }

        if (accepted) {
            if (context_is_mechanical_pulse_edge(ctx, endpoint_time) &&
                !evaluate_endpoint()) return;
            if (ws->has_any_barnett && ws->d_cell_dm_dt != nullptr && !is_quasistatic) {
                if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k_fsal, ws->d_cell_dm_dt, stream)) {
                    return;
                }
                ws->has_dm_dt = true;
            }
            launch_project_frozen_fp64(ctx, stream);
            context_stage_fsal_accepted_step(ctx, dt);
            context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
            if (!fullmag_fdm_should_fill_step_stats(ctx)) {
                fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt, dt_next);
                return;
            }
            const double e_ex = ctx.enable_exchange ? launch_exchange_energy_fp64(ctx) : 0.0;
            const double e_demag = launch_demag_energy_fp64(ctx);
            const double e_ext = launch_external_energy_fp64(ctx);
            const double e_aniso = reduce_uniaxial_anisotropy_energy_fp64(ctx);
            const double e_cubic = reduce_cubic_anisotropy_energy_fp64(ctx);
            const double e_dmi = reduce_dmi_energy_fp64(ctx);
            double e_el = 0.0, e_kin_el = 0.0, e_mel = 0.0, res = 0.0, max_u = 0.0, max_eps = 0.0;
            elastodynamics::elasto_get_scalars(ctx, e_el, e_kin_el, e_mel, res, max_u, max_eps);
            const double max_h_eff = reduce_max_norm_fp64(ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
            const double max_h_demag = ctx.enable_demag
                ? reduce_max_norm_fp64(ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z, ctx.cell_count)
                : 0.0;
            const double max_torque = reduce_max_cross_norm_fp64(
                ctx, ctx.m.x, ctx.m.y, ctx.m.z, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
            const double max_dm_dt = reduce_max_norm_fp64(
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
    copy_field_d2d(ctx.m, ctx.tmp, ctx.cell_count, stream);
    elastodynamics::elasto_restore_state_from_pre_step(ctx, stream);
    ctx.last_error = "coupled_dp45_max_retries_exceeded";
}

/* ── Full DP45+FSAL step ── */

void launch_dp45_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats) {
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + 255) / 256;

    double alpha = ctx.alpha;
    double gamma_bar = ctx.gamma / (1.0 + alpha * alpha);
    const double step_start_time = ctx.current_time;

    if (ctx.elasto_ws != nullptr) {
        launch_coupled_dp45_step_fp64(
            ctx, dt, stats, n, grid, gamma_bar, alpha, step_start_time);
        return;
    }

    if (context_should_use_adaptive_device_graph(ctx)) {
        launch_dp45_adaptive_graph_step_fp64(
            ctx,
            dt,
            stats,
            n,
            grid,
            gamma_bar,
            alpha,
            step_start_time);
        return;
    }

    // Save original m. The stage kernels below run on the orchestration
    // (legacy default) stream; a copy on the nonblocking compute stream would
    // not be ordered against them and races with their reads of tmp/k1.
    copy_field_d2d(ctx.tmp, ctx.m, ctx.cell_count, context_orchestration_stream(ctx));

    for (;;) {
        ctx.trial_dt = dt;
        // Stage 1 — FSAL: reuse k_fsal if valid
        const FsalReuseDecision fsal_decision = rhs_allows_fsal_reuse(ctx, dt);
        context_note_fsal_decision(ctx, fsal_decision);
        if (fsal_decision.allowed) {
            copy_field_d2d(ctx.k1, ctx.k_fsal, ctx.cell_count, context_orchestration_stream(ctx));
        } else {
            if (!compute_rhs_into(ctx, ctx.k1, n, grid, gamma_bar, alpha,
                                  step_start_time, 1)) return;
        }
        if (abort_step_from_tmp(ctx)) return;

        // Stage 2: y2 = m0 + dt*A21*k1 → compute k2
        dp45_rk_stage_1_kernel<<<grid, 256>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, A21, nullptr);
        if (!compute_rhs_into(ctx, ctx.k2, n, grid, gamma_bar, alpha,
                              step_start_time + (1.0 / 5.0) * dt, 2)) return;
        if (abort_step_from_tmp(ctx)) return;

        // Stage 3: y3 = m0 + dt*(A31*k1 + A32*k2) → compute k3
        dp45_rk_stage_2_kernel<<<grid, 256>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k2.x), static_cast<const double*>(ctx.k2.y), static_cast<const double*>(ctx.k2.z),
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, A31, A32, nullptr);
        if (!compute_rhs_into(ctx, ctx.k3, n, grid, gamma_bar, alpha,
                              step_start_time + (3.0 / 10.0) * dt, 3)) return;
        if (abort_step_from_tmp(ctx)) return;

        // Stage 4: y4 = m0 + dt*(A41*k1 + A42*k2 + A43*k3)
        dp45_rk_stage_4_kernel<<<grid, 256>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k2.x), static_cast<const double*>(ctx.k2.y), static_cast<const double*>(ctx.k2.z),
            static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
            static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z), // dummy, not used
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, A41, A42, A43, 0.0, nullptr);
        if (!compute_rhs_into(ctx, ctx.k4, n, grid, gamma_bar, alpha,
                              step_start_time + (4.0 / 5.0) * dt, 4)) return;
        if (abort_step_from_tmp(ctx)) return;

        // Stage 5: y5 = m0 + dt*(A51*k1 + A52*k2 + A53*k3 + A54*k4)
        dp45_rk_stage_4_kernel<<<grid, 256>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k2.x), static_cast<const double*>(ctx.k2.y), static_cast<const double*>(ctx.k2.z),
            static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
            static_cast<const double*>(ctx.k4.x), static_cast<const double*>(ctx.k4.y), static_cast<const double*>(ctx.k4.z),
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, A51, A52, A53, A54, nullptr);
        if (!compute_rhs_into(ctx, ctx.k5, n, grid, gamma_bar, alpha,
                              step_start_time + (8.0 / 9.0) * dt, 5)) return;
        if (abort_step_from_tmp(ctx)) return;

        // Stage 6: y6 = m0 + dt*(A61*k1 + A62*k2 + A63*k3 + A64*k4 + A65*k5)
        dp45_rk_stage_5_kernel<<<grid, 256>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k2.x), static_cast<const double*>(ctx.k2.y), static_cast<const double*>(ctx.k2.z),
            static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
            static_cast<const double*>(ctx.k4.x), static_cast<const double*>(ctx.k4.y), static_cast<const double*>(ctx.k4.z),
            static_cast<const double*>(ctx.k5.x), static_cast<const double*>(ctx.k5.y), static_cast<const double*>(ctx.k5.z),
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, A61, A62, A63, A64, A65, nullptr);
        {
            const IncomingRegionalPulse incoming(ctx);
            if (!compute_rhs_into(ctx, ctx.k6, n, grid, gamma_bar, alpha,
                                  context_step_end_time(ctx, step_start_time, dt), 6)) return;
        }
        if (abort_step_from_tmp(ctx)) return;

        // 5th-order solution: y5 = m0 + dt*(B1*k1 + B3*k3 + B4*k4 + B5*k5 + B6*k6)
        dp45_rk_stage_5_kernel<<<grid, 256>>>(
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
            static_cast<const double*>(ctx.k4.x), static_cast<const double*>(ctx.k4.y), static_cast<const double*>(ctx.k4.z),
            static_cast<const double*>(ctx.k5.x), static_cast<const double*>(ctx.k5.y), static_cast<const double*>(ctx.k5.z),
            static_cast<const double*>(ctx.k6.x), static_cast<const double*>(ctx.k6.y), static_cast<const double*>(ctx.k6.z),
            static_cast<double*>(ctx.m.x), static_cast<double*>(ctx.m.y), static_cast<double*>(ctx.m.z),
            n, dt, B1, B3, B4, B5, B6, nullptr);
        if (abort_step_from_tmp(ctx)) return;

        if (!ctx.adaptive_enabled) {
            if (context_can_stage_fsal(ctx) || ctx.gpu_transport_rhs.active) {
                if (!compute_rhs_into(ctx, ctx.k_fsal, n, grid, gamma_bar, alpha,
                                      context_step_end_time(ctx, step_start_time, dt), 7)) return;
                if (abort_step_from_tmp(ctx)) return;
                launch_project_frozen_fp64(ctx, nullptr);
                context_stage_fsal_accepted_step(ctx, dt);
                context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
            } else {
                // Skip wasted Stage 7 when FSAL cannot be staged in fixed-dt mode.
                launch_project_frozen_fp64(ctx, nullptr);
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

        // The embedded estimate uses the incoming derivative at a pulse.
        const double endpoint_time = context_step_end_time(ctx, step_start_time, dt);
        const auto evaluate_endpoint = [&]() {
            return compute_rhs_into(ctx, ctx.k_fsal, n, grid, gamma_bar, alpha,
                endpoint_time, 7) && !abort_step_from_tmp(ctx);
        };
        {
            const IncomingRegionalPulse incoming(ctx);
            if (!evaluate_endpoint()) return;
        }

        // Error estimate
        dp45_error_kernel<<<grid, 256>>>(
            static_cast<const double*>(ctx.k1.x), static_cast<const double*>(ctx.k1.y), static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.k3.x), static_cast<const double*>(ctx.k3.y), static_cast<const double*>(ctx.k3.z),
            static_cast<const double*>(ctx.k4.x), static_cast<const double*>(ctx.k4.y), static_cast<const double*>(ctx.k4.z),
            static_cast<const double*>(ctx.k5.x), static_cast<const double*>(ctx.k5.y), static_cast<const double*>(ctx.k5.z),
            static_cast<const double*>(ctx.k6.x), static_cast<const double*>(ctx.k6.y), static_cast<const double*>(ctx.k6.z),
            static_cast<const double*>(ctx.k_fsal.x), static_cast<const double*>(ctx.k_fsal.y), static_cast<const double*>(ctx.k_fsal.z),
            static_cast<const double*>(ctx.tmp.x), static_cast<const double*>(ctx.tmp.y), static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.m.x), static_cast<const double*>(ctx.m.y), static_cast<const double*>(ctx.m.z),
            ctx.active_mask, ctx.frozen_mask,
            ctx.has_active_mask ? 1 : 0, ctx.has_frozen_mask ? 1 : 0,
            ctx.reduction_scratch,
            static_cast<uint64_t>(grid), n, dt,
            ctx.adaptive_atol, ctx.adaptive_rtol, nullptr);

        AdaptiveErrorPolicy policy = reduce_error_policy(ctx, ctx.cell_count, dt);
        if (policy.dt_min_exhausted) {
            context_invalidate_fsal_cache(
                ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
            copy_field_d2d(ctx.m, ctx.tmp, ctx.cell_count, context_orchestration_stream(ctx));
            context_refresh_observables(ctx);
            ctx.last_error = "dt_min_exhausted";
            return;
        }
        if (policy.failed) {
            context_invalidate_fsal_cache(
                ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
            copy_field_d2d(ctx.m, ctx.tmp, ctx.cell_count, context_orchestration_stream(ctx));
            context_refresh_observables(ctx);
            return;
        }

        // Accept or reject
        if (policy.accepted) {
            if (context_is_mechanical_pulse_edge(ctx, endpoint_time) &&
                !evaluate_endpoint()) return;
            // Accept step
            launch_project_frozen_fp64(ctx, nullptr);
            context_stage_fsal_accepted_step(ctx, dt);
            context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);

            double dt_next = policy.dt_candidate;

            if (!fullmag_fdm_should_fill_step_stats(ctx)) {
                fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt, dt_next);
                return;
            }

            // Diagnostics on accepted state (fields already computed above)
            double e_ex = ctx.enable_exchange ? launch_exchange_energy_fp64(ctx) : 0.0;
            double e_demag = launch_demag_energy_fp64(ctx);
            double e_ext = launch_external_energy_fp64(ctx);
    double e_aniso = reduce_uniaxial_anisotropy_energy_fp64(ctx);
    double e_cubic = reduce_cubic_anisotropy_energy_fp64(ctx);
    double e_dmi = reduce_dmi_energy_fp64(ctx);
    double e_mel = reduce_magnetoelastic_energy_fp64(ctx);
            double max_h_eff = reduce_max_norm_fp64(ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
            double max_h_demag = ctx.enable_demag
                ? reduce_max_norm_fp64(ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z, ctx.cell_count)
                : 0.0;
            double max_torque = reduce_max_cross_norm_fp64(ctx,
                ctx.m.x, ctx.m.y, ctx.m.z,
                ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
            double max_dm_dt = reduce_max_norm_fp64(ctx, ctx.k_fsal.x, ctx.k_fsal.y, ctx.k_fsal.z, ctx.cell_count);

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

        // Reject: no trial derivative may become authoritative.
        dt = policy.dt_candidate;
        context_invalidate_fsal_cache(
            ctx, FULLMAG_FDM_FSAL_INVALIDATION_REJECTED_STEP); // fsal_rejected_step

        // Restore original m
        copy_field_d2d(ctx.m, ctx.tmp, ctx.cell_count, context_orchestration_stream(ctx));
        if (!context_retry_gpu_transport_step(ctx)) {
            if (ctx.last_error.empty())
                ctx.last_error = "failed to restart bound transport adaptive trial";
            return;
        }
    }
}

} // namespace fdm
} // namespace fullmag
