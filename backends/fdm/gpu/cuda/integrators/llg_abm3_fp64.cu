/*
 * llg_abm3_fp64.cu — GPU double-precision Adams–Bashforth–Moulton 3rd order.
 *
 * Matches CPU reference semantics from fullmag-engine::abm3_step.
 * After 3 Heun warmup steps, uses only 1 RHS evaluation per step:
 *   Predictor (AB3): m* = m + dt·(23/12·f_n - 16/12·f_{n-1} + 5/12·f_{n-2})
 *   Corrector (AM3): m  = m + dt·(5/12·f* + 8/12·f_n - 1/12·f_{n-1})
 */

#include "context.hpp"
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
extern void reduce_step_stats_fp64(
    Context &ctx, double dt, const DeviceVectorField &rhs_field, fullmag_fdm_step_stats *stats);
extern void launch_project_frozen_fp64(Context &ctx, cudaStream_t stream);

extern __global__ void llg_rhs_fp64_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ hx, const double * __restrict__ hy, const double * __restrict__ hz,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double gamma_bar, double alpha, int disable_precession, SttParams stt, SotParams sot,
    const double * __restrict__ alpha_field, double gamma);

// From llg_fp64.cu — Heun kernels
extern __global__ void heun_predictor_fp64_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ k1x, const double * __restrict__ k1y, const double * __restrict__ k1z,
    double * __restrict__ tmp_x, double * __restrict__ tmp_y, double * __restrict__ tmp_z,
    int n, double dt);

extern __global__ void heun_corrector_fp64_kernel(
    double * __restrict__ mx, double * __restrict__ my, double * __restrict__ mz,
    const double * __restrict__ orig_x, const double * __restrict__ orig_y, const double * __restrict__ orig_z,
    const double * __restrict__ k1x, const double * __restrict__ k1y, const double * __restrict__ k1z,
    const double * __restrict__ k2x, const double * __restrict__ k2y, const double * __restrict__ k2z,
    int n, double half_dt);

/* ── AB3 predictor kernel ──
 *
 * m* = normalize(m + dt·(23/12·f_n - 16/12·f_{n-1} + 5/12·f_{n-2}))
 */
__global__ void abm3_predictor_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ fn_x, const double * __restrict__ fn_y, const double * __restrict__ fn_z,
    const double * __restrict__ fn1_x, const double * __restrict__ fn1_y, const double * __restrict__ fn1_z,
    const double * __restrict__ fn2_x, const double * __restrict__ fn2_y, const double * __restrict__ fn2_z,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double dt)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    double sx = (23.0/12.0)*fn_x[idx] - (16.0/12.0)*fn1_x[idx] + (5.0/12.0)*fn2_x[idx];
    double sy = (23.0/12.0)*fn_y[idx] - (16.0/12.0)*fn1_y[idx] + (5.0/12.0)*fn2_y[idx];
    double sz = (23.0/12.0)*fn_z[idx] - (16.0/12.0)*fn1_z[idx] + (5.0/12.0)*fn2_z[idx];

    double px = mx[idx] + dt * sx;
    double py = my[idx] + dt * sy;
    double pz = mz[idx] + dt * sz;

    double norm = sqrt(px*px + py*py + pz*pz);
    double inv = (norm > 0.0) ? 1.0 / norm : 0.0;
    out_x[idx] = px * inv;
    out_y[idx] = py * inv;
    out_z[idx] = pz * inv;
}

/* ── AM3 corrector kernel ──
 *
 * m = normalize(m_orig + dt·(5/12·f* + 8/12·f_n - 1/12·f_{n-1}))
 */
__global__ void abm3_corrector_kernel(
    const double * __restrict__ mx, const double * __restrict__ my, const double * __restrict__ mz,
    const double * __restrict__ fs_x, const double * __restrict__ fs_y, const double * __restrict__ fs_z,
    const double * __restrict__ fn_x, const double * __restrict__ fn_y, const double * __restrict__ fn_z,
    const double * __restrict__ fn1_x, const double * __restrict__ fn1_y, const double * __restrict__ fn1_z,
    double * __restrict__ out_x, double * __restrict__ out_y, double * __restrict__ out_z,
    int n, double dt)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    double cx = (5.0/12.0)*fs_x[idx] + (8.0/12.0)*fn_x[idx] - (1.0/12.0)*fn1_x[idx];
    double cy = (5.0/12.0)*fs_y[idx] + (8.0/12.0)*fn_y[idx] - (1.0/12.0)*fn1_y[idx];
    double cz = (5.0/12.0)*fs_z[idx] + (8.0/12.0)*fn_z[idx] - (1.0/12.0)*fn1_z[idx];

    double px = mx[idx] + dt * cx;
    double py = my[idx] + dt * cy;
    double pz = mz[idx] + dt * cz;

    double norm = sqrt(px*px + py*py + pz*pz);
    double inv = (norm > 0.0) ? 1.0 / norm : 0.0;
    out_x[idx] = px * inv;
    out_y[idx] = py * inv;
    out_z[idx] = pz * inv;
}

/* ── Helpers: async m backup & zero-copy ABM history rotation ── */

static void abm3_copy_m_to_tmp_async(Context &ctx, size_t bytes) {
    const cudaStream_t stream = context_orchestration_stream(ctx);
    cudaMemcpyAsync(ctx.tmp.x, ctx.m.x, bytes, cudaMemcpyDeviceToDevice, stream);
    cudaMemcpyAsync(ctx.tmp.y, ctx.m.y, bytes, cudaMemcpyDeviceToDevice, stream);
    cudaMemcpyAsync(ctx.tmp.z, ctx.m.z, bytes, cudaMemcpyDeviceToDevice, stream);
}

static void abm3_rotate_history_swap(Context &ctx) {
    // Zero-copy pointer rotation across identically allocated device fields:
    //   abm_f_n2 <- abm_f_n1 <- abm_f_n <- k1 (accepted endpoint RHS)
    //   k1       <- recycled old abm_f_n2
    const DeviceVectorField recycled = ctx.abm_f_n2;
    ctx.abm_f_n2 = ctx.abm_f_n1;
    ctx.abm_f_n1 = ctx.abm_f_n;
    ctx.abm_f_n  = ctx.k1;
    ctx.k1       = recycled;
}

static bool compute_abm3_rhs_fp64(
    Context &ctx,
    DeviceVectorField &rhs_out,
    int n,
    int grid,
    double gamma_bar,
    double alpha,
    double evaluation_time,
    uint64_t stage_id,
    SlonczewskiEventLimit event_limit = SlonczewskiEventLimit::None,
    GpuTransportStageRole role = GpuTransportStageRole::Rhs)
{
    if (ctx.enable_exchange) launch_exchange_field_fp64(ctx);
    if (ctx.enable_demag) launch_demag_field_fp64(ctx);
    const bool fuse_local_pipeline = context_local_pipeline_fusion_is_resolved(ctx);
    const bool has_local_spin_torques = ctx.has_slonczewski_stt || ctx.has_sot;
    if (fuse_local_pipeline && !has_local_spin_torques) {
        if (!launch_effective_field_and_base_llg_rhs_fp64(
                ctx, evaluation_time, rhs_out, nullptr)) return false;
    } else {
        if (!fuse_local_pipeline) {
            launch_effective_field_fp64(ctx, evaluation_time);
            if (abort_step_from_tmp(ctx, false)) return false;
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
                ctx, "ABM3 fp64 LLG RHS launch");
        }
    }
    if (!context_evaluate_gpu_transport_rhs(
            ctx, ctx.m, evaluation_time,
            ctx.gpu_transport_active_attempt_id, stage_id, role) ||
        !launch_add_gpu_transport_torque_fp64(ctx, ctx.m, rhs_out)) {
        return false;
    }
    return !abort_step_from_tmp(ctx, false);
}

/* ── Helper: compute diagnostics and fill stats ── */

static void abm3_fill_diagnostics(Context &ctx, double dt, fullmag_fdm_step_stats *stats) {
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
    reduce_step_stats_fp64(ctx, dt, ctx.abm_f_n, stats);
}

static bool abm3_step_hits_slonczewski_event(
    const Context &ctx,
    double step_start_time,
    double dt)
{
    if (ctx.slonczewski_time_program.empty() ||
        ctx.slonczewski_time_events_s.empty()) {
        return false;
    }
    const double t0 = ctx.slonczewski_time_origin_s + step_start_time;
    const double t1 = ctx.slonczewski_time_origin_s + step_start_time + dt;
    const double tol0 = 8.0 * std::numeric_limits<double>::epsilon() * std::abs(t0);
    const double tol1 = 8.0 * std::numeric_limits<double>::epsilon() * std::abs(t1);
    const auto it = std::lower_bound(
        ctx.slonczewski_time_events_s.begin(),
        ctx.slonczewski_time_events_s.end(),
        t0 - tol0);
    return it != ctx.slonczewski_time_events_s.end() && *it < t1 - tol1;
}

/* ── Full ABM3 step ── */

void launch_abm3_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats) {
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + 255) / 256;

    double alpha = ctx.alpha;
    double gamma_bar = ctx.gamma / (1.0 + alpha * alpha);
    const double step_start_time = ctx.current_time;
    launch_project_frozen_fp64(ctx, nullptr);

    // Check for dt change (> 10%) or Slonczewski event discontinuity — restart
    // multistep history so AB3/AM3 never extrapolates across a jump.
    if ((ctx.abm_last_dt > 0.0 && fabs(dt - ctx.abm_last_dt) / ctx.abm_last_dt > 0.1) ||
        abm3_step_hits_slonczewski_event(ctx, step_start_time, dt)) {
        ctx.abm_startup = 0;
    }

    // During startup (first 3 steps), use Heun to build history
    if (ctx.abm_startup < 3) {
        // Save original m
        size_t bytes = ctx.cell_count * sizeof(double);
        abm3_copy_m_to_tmp_async(ctx, bytes);

        // k1 = RHS(m)
        if (!compute_abm3_rhs_fp64(
                ctx, ctx.k1, n, grid, gamma_bar, alpha,
                step_start_time, 1, SlonczewskiEventLimit::RightLimit)) return;

        // Predictor: m_pred = normalize(m + dt·k1)
        heun_predictor_fp64_kernel<<<grid, 256>>>(
            static_cast<const double*>(ctx.tmp.x),
            static_cast<const double*>(ctx.tmp.y),
            static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x),
            static_cast<const double*>(ctx.k1.y),
            static_cast<const double*>(ctx.k1.z),
            static_cast<double*>(ctx.m.x),
            static_cast<double*>(ctx.m.y),
            static_cast<double*>(ctx.m.z),
            n, dt);
        launch_project_frozen_fp64(ctx, nullptr);
        if (abort_step_from_tmp(ctx, false)) return;

        // k2 = RHS(m_pred)
        if (!compute_abm3_rhs_fp64(
                ctx, ctx.h_ex, n, grid, gamma_bar, alpha,
                context_step_end_time(ctx, step_start_time, dt), 2, SlonczewskiEventLimit::LeftLimit)) return;

        // Corrector: m_new = normalize(m_orig + 0.5·dt·(k1 + k2))
        heun_corrector_fp64_kernel<<<grid, 256>>>(
            static_cast<double*>(ctx.m.x),
            static_cast<double*>(ctx.m.y),
            static_cast<double*>(ctx.m.z),
            static_cast<const double*>(ctx.tmp.x),
            static_cast<const double*>(ctx.tmp.y),
            static_cast<const double*>(ctx.tmp.z),
            static_cast<const double*>(ctx.k1.x),
            static_cast<const double*>(ctx.k1.y),
            static_cast<const double*>(ctx.k1.z),
            static_cast<const double*>(ctx.h_ex.x),
            static_cast<const double*>(ctx.h_ex.y),
            static_cast<const double*>(ctx.h_ex.z),
            n, 0.5 * dt);
        launch_project_frozen_fp64(ctx, nullptr);
        if (abort_step_from_tmp(ctx, false)) return;

        // Compute RHS at accepted point into ctx.k1 so ctx.h_ex, ctx.h_demag,
        // and ctx.work stay valid for endpoint_field_cache & diagnostics.
        if (!compute_abm3_rhs_fp64(
                ctx, ctx.k1, n, grid, gamma_bar, alpha,
                context_step_end_time(ctx, step_start_time, dt), 3, SlonczewskiEventLimit::RightLimit,
                GpuTransportStageRole::EndpointCandidate)) return;

        context_stage_accepted_step(ctx, dt);
        context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
        abm3_rotate_history_swap(ctx);

        ctx.abm_startup++;
        ctx.abm_last_dt = dt;

        // Fill diagnostics
        abm3_fill_diagnostics(ctx, dt, stats);
        return;
    }

    // --- Full ABM3 step (startup complete) ---

    // Save original m
    size_t bytes = ctx.cell_count * sizeof(double);
    abm3_copy_m_to_tmp_async(ctx, bytes);

    // AB3 predictor: m* = normalize(m + dt·(23/12·f_n - 16/12·f_{n-1} + 5/12·f_{n-2}))
    abm3_predictor_kernel<<<grid, 256>>>(
        static_cast<const double*>(ctx.m.x),
        static_cast<const double*>(ctx.m.y),
        static_cast<const double*>(ctx.m.z),
        static_cast<const double*>(ctx.abm_f_n.x),
        static_cast<const double*>(ctx.abm_f_n.y),
        static_cast<const double*>(ctx.abm_f_n.z),
        static_cast<const double*>(ctx.abm_f_n1.x),
        static_cast<const double*>(ctx.abm_f_n1.y),
        static_cast<const double*>(ctx.abm_f_n1.z),
        static_cast<const double*>(ctx.abm_f_n2.x),
        static_cast<const double*>(ctx.abm_f_n2.y),
        static_cast<const double*>(ctx.abm_f_n2.z),
        static_cast<double*>(ctx.m.x),
        static_cast<double*>(ctx.m.y),
        static_cast<double*>(ctx.m.z),
        n, dt);
    launch_project_frozen_fp64(ctx, nullptr);
    if (abort_step_from_tmp(ctx, false)) return;

    // Evaluate RHS at predicted point (the ONLY new RHS eval)
    if (!compute_abm3_rhs_fp64(
            ctx, ctx.k1, n, grid, gamma_bar, alpha,
            context_step_end_time(ctx, step_start_time, dt), 1, SlonczewskiEventLimit::LeftLimit)) return;

    // AM3 corrector: m = normalize(m_orig + dt·(5/12·f* + 8/12·f_n - 1/12·f_{n-1}))
    abm3_corrector_kernel<<<grid, 256>>>(
        static_cast<const double*>(ctx.tmp.x),
        static_cast<const double*>(ctx.tmp.y),
        static_cast<const double*>(ctx.tmp.z),
        static_cast<const double*>(ctx.k1.x),
        static_cast<const double*>(ctx.k1.y),
        static_cast<const double*>(ctx.k1.z),
        static_cast<const double*>(ctx.abm_f_n.x),
        static_cast<const double*>(ctx.abm_f_n.y),
        static_cast<const double*>(ctx.abm_f_n.z),
        static_cast<const double*>(ctx.abm_f_n1.x),
        static_cast<const double*>(ctx.abm_f_n1.y),
        static_cast<const double*>(ctx.abm_f_n1.z),
        static_cast<double*>(ctx.m.x),
        static_cast<double*>(ctx.m.y),
        static_cast<double*>(ctx.m.z),
        n, dt);
    launch_project_frozen_fp64(ctx, nullptr);
    if (abort_step_from_tmp(ctx, false)) return;

    // Re-evaluate at the corrected accepted endpoint into ctx.k1 (preserving
    // ctx.h_ex, ctx.h_demag, and ctx.work for endpoint_field_cache).
    if (!compute_abm3_rhs_fp64(
            ctx, ctx.k1, n, grid, gamma_bar, alpha,
            context_step_end_time(ctx, step_start_time, dt), 2, SlonczewskiEventLimit::RightLimit,
            GpuTransportStageRole::EndpointCandidate)) return;

    context_stage_accepted_step(ctx, dt);
    context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
    abm3_rotate_history_swap(ctx);
    ctx.abm_last_dt = dt;

    // Fill diagnostics on accepted state
    abm3_fill_diagnostics(ctx, dt, stats);
}

} // namespace fdm
} // namespace fullmag
