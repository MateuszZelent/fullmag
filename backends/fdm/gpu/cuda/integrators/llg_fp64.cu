/*
 * llg_fp64.cu — GPU double-precision LLG and Heun stepping kernels.
 *
 * Matches CPU reference semantics from fullmag-engine:
 *   - Gilbert-form LLG: dm/dt = -γ̄ · (m × H + α · m × (m × H))
 *   - Optional relax mode: disable the precession term and keep only
 *     -γ̄ · α · m × (m × H)
 *     where γ̄ = γ / (1 + α²)
 *   - Heun integrator:
 *     1. k1 = RHS(m)
 *     2. m_pred = normalize(m + dt · k1)
 *     3. k2 = RHS(m_pred)
 *     4. m_new  = normalize(m + 0.5·dt · (k1 + k2))
 */

#include "context.hpp"
#include "../elastodynamics/elastodynamics_gpu.hpp"
#include "fsal_policy.hpp"
#include "prescribed_spin_torques_fp64.cuh"

#include <cuda_runtime.h>
#include <cmath>

namespace fullmag {
namespace fdm {

__device__ __forceinline__ int zhang_li_neighbor_index(
    int coord, int dim, int stride, int idx, int delta, int periodic)
{
    int next = coord + delta;
    if (periodic && dim > 1) {
        if (next < 0) next = dim - 1;
        if (next >= dim) next = 0;
        return idx + (next - coord) * stride;
    }
    if (next < 0 || next >= dim) return idx;
    return idx + delta * stride;
}

// Forward declarations from exchange_fp64.cu
extern void launch_exchange_field_fp64(Context &ctx);
extern double launch_exchange_energy_fp64(Context &ctx);
extern void launch_demag_field_fp64(Context &ctx);
extern void launch_effective_field_fp64(Context &ctx, double evaluation_time);
extern bool launch_effective_field_and_base_llg_rhs_fp64(
    Context &ctx, double evaluation_time, DeviceVectorField &rhs_out,
    cudaStream_t stream);
extern bool launch_effective_field_and_local_spin_rhs_fp64(
    Context &ctx, double evaluation_time, DeviceVectorField &rhs_out,
    const SttParams &stt, const SotParams &sot, cudaStream_t stream);
extern double launch_demag_energy_fp64(Context &ctx);
extern double launch_external_energy_fp64(Context &ctx);
extern double reduce_uniaxial_anisotropy_energy_fp64(Context &ctx);
extern double reduce_cubic_anisotropy_energy_fp64(Context &ctx);
extern double reduce_dmi_energy_fp64(Context &ctx);
extern double reduce_magnetoelastic_energy_fp64(Context &ctx);

// Forward declarations from reductions_fp64.cu
extern double reduce_max_norm_fp64(Context &ctx, const void *vx, const void *vy, const void *vz, uint64_t n);
extern double reduce_max_cross_norm_fp64(Context &ctx,
    const void *ax, const void *ay, const void *az,
    const void *bx, const void *by, const void *bz, uint64_t n);

/* ── LLG RHS kernel ──
 *
 * Computes dm/dt = -γ̄ · (precession + α · m × (m × H))
 * for each cell from the current m and H_eff fields.
 *
 * Output is written to (out_x, out_y, out_z) in SoA layout.
 */

__global__ void llg_rhs_fp64_kernel(
    const double * __restrict__ mx,
    const double * __restrict__ my,
    const double * __restrict__ mz,
    const double * __restrict__ hx,
    const double * __restrict__ hy,
    const double * __restrict__ hz,
    double * __restrict__ out_x,
    double * __restrict__ out_y,
    double * __restrict__ out_z,
    int n,
    double gamma_bar, double alpha, int disable_precession,
    SttParams stt, SotParams sot,
    const double * __restrict__ alpha_field, double gamma)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    if (alpha_field) {
        // Cellwise damping: gamma_bar follows the local alpha.
        alpha = alpha_field[idx];
        gamma_bar = gamma / (1.0 + alpha * alpha);
    }

    double m0 = mx[idx], m1 = my[idx], m2 = mz[idx];
    double h0 = hx[idx], h1 = hy[idx], h2 = hz[idx];

    // precession = m × H
    double px = m1 * h2 - m2 * h1;
    double py = m2 * h0 - m0 * h2;
    double pz = m0 * h1 - m1 * h0;

    // damping = m × (m × H) = m × precession
    double dx = m1 * pz - m2 * py;
    double dy = m2 * px - m0 * pz;
    double dz = m0 * py - m1 * px;

    double precession_scale = disable_precession ? 0.0 : 1.0;

    double rhs_x = -gamma_bar * (precession_scale * px + alpha * dx);
    double rhs_y = -gamma_bar * (precession_scale * py + alpha * dy);
    double rhs_z = -gamma_bar * (precession_scale * pz + alpha * dz);

    // --- Zhang-Li STT (CIP) ---
    // Explicit Gilbert form of Zhang-Li: scaled v_perp and m x v terms.
    // b = P * mu_B / (e * M_s * (1 + beta^2)) [precomputed as stt_u_pf]
    // Vector u = stt_u_pf * j
    double jx = stt.current_density_x;
    double jy = stt.current_density_y;
    double jz = stt.current_density_z;
    if (stt.has_zhang_li_stt &&
        (stt.active_mask == nullptr || stt.active_mask[idx] != 0)) {
        double ux = stt.stt_u_pf * jx;
        double uy = stt.stt_u_pf * jy;
        double uz = stt.stt_u_pf * jz;

        int nx = stt.nx, ny = stt.ny, nz = stt.nz;
        int z = idx / (ny * nx);
        int rem = idx - z * ny * nx;
        int y = rem / nx;
        int x = rem - y * nx;

        double dmx_u = 0.0, dmy_u = 0.0, dmz_u = 0.0;

        auto is_active_cell = [&](int cell_idx) -> bool {
            if (stt.active_mask != nullptr) {
                return stt.active_mask[cell_idx] != 0;
            }
            return mx[cell_idx] != 0.0 || my[cell_idx] != 0.0 || mz[cell_idx] != 0.0;
        };

        if (stt.zhang_li_formula == FULLMAG_FDM_ZHANG_LI_MUMAX3_CENTRAL_V1) {
            int xm = zhang_li_neighbor_index(x, nx, 1, idx, -1, stt.periodic_x);
            int xp = zhang_li_neighbor_index(x, nx, 1, idx, 1, stt.periodic_x);
            int ym = zhang_li_neighbor_index(y, ny, nx, idx, -1, stt.periodic_y);
            int yp = zhang_li_neighbor_index(y, ny, nx, idx, 1, stt.periodic_y);
            int zm = zhang_li_neighbor_index(z, nz, nx * ny, idx, -1, stt.periodic_z);
            int zp = zhang_li_neighbor_index(z, nz, nx * ny, idx, 1, stt.periodic_z);
            if (!is_active_cell(xm)) xm = idx;
            if (!is_active_cell(xp)) xp = idx;
            if (!is_active_cell(ym)) ym = idx;
            if (!is_active_cell(yp)) yp = idx;
            if (!is_active_cell(zm)) zm = idx;
            if (!is_active_cell(zp)) zp = idx;
            // The MuMax3 source prefactor contains the factor 1/2; its
            // central stencil uses the unhalved neighbour difference.
            const double inv_dx = 1.0 / stt.dx;
            const double inv_dy = 1.0 / stt.dy;
            const double inv_dz = 1.0 / stt.dz;
            dmx_u = ux * (mx[xp] - mx[xm]) * inv_dx
                  + uy * (mx[yp] - mx[ym]) * inv_dy
                  + uz * (mx[zp] - mx[zm]) * inv_dz;
            dmy_u = ux * (my[xp] - my[xm]) * inv_dx
                  + uy * (my[yp] - my[ym]) * inv_dy
                  + uz * (my[zp] - my[zm]) * inv_dz;
            dmz_u = ux * (mz[xp] - mz[xm]) * inv_dx
                  + uy * (mz[yp] - mz[ym]) * inv_dy
                  + uz * (mz[zp] - mz[zm]) * inv_dz;
        } else {
        // Historical fullmag v0: sign-selected upwind difference for (u.grad)m.
        
        // x-derivative
        if (ux > 0.0 && (stt.periodic_x || x > 0)) {
            int prev = zhang_li_neighbor_index(x, nx, 1, idx, -1, stt.periodic_x);
            if (is_active_cell(prev)) {
                dmx_u += ux * (m0 - mx[prev]) / stt.dx;
                dmy_u += ux * (m1 - my[prev]) / stt.dx;
                dmz_u += ux * (m2 - mz[prev]) / stt.dx;
            }
        } else if (ux < 0.0 && (stt.periodic_x || x < nx - 1)) {
            int next = zhang_li_neighbor_index(x, nx, 1, idx, 1, stt.periodic_x);
            if (is_active_cell(next)) {
                dmx_u += ux * (mx[next] - m0) / stt.dx;
                dmy_u += ux * (my[next] - m1) / stt.dx;
                dmz_u += ux * (mz[next] - m2) / stt.dx;
            }
        }

        // y-derivative
        if (uy > 0.0 && (stt.periodic_y || y > 0)) {
            int prev = zhang_li_neighbor_index(y, ny, nx, idx, -1, stt.periodic_y);
            if (is_active_cell(prev)) {
                dmx_u += uy * (m0 - mx[prev]) / stt.dy;
                dmy_u += uy * (m1 - my[prev]) / stt.dy;
                dmz_u += uy * (m2 - mz[prev]) / stt.dy;
            }
        } else if (uy < 0.0 && (stt.periodic_y || y < ny - 1)) {
            int next = zhang_li_neighbor_index(y, ny, nx, idx, 1, stt.periodic_y);
            if (is_active_cell(next)) {
                dmx_u += uy * (mx[next] - m0) / stt.dy;
                dmy_u += uy * (my[next] - m1) / stt.dy;
                dmz_u += uy * (mz[next] - m2) / stt.dy;
            }
        }

        // z-derivative
        if (uz > 0.0 && (stt.periodic_z || z > 0)) {
            int prev = zhang_li_neighbor_index(z, nz, nx * ny, idx, -1, stt.periodic_z);
            if (is_active_cell(prev)) {
                dmx_u += uz * (m0 - mx[prev]) / stt.dz;
                dmy_u += uz * (m1 - my[prev]) / stt.dz;
                dmz_u += uz * (m2 - mz[prev]) / stt.dz;
            }
        } else if (uz < 0.0 && (stt.periodic_z || z < nz - 1)) {
            int next = zhang_li_neighbor_index(z, nz, nx * ny, idx, 1, stt.periodic_z);
            if (is_active_cell(next)) {
                dmx_u += uz * (mx[next] - m0) / stt.dz;
                dmy_u += uz * (my[next] - m1) / stt.dz;
                dmz_u += uz * (mz[next] - m2) / stt.dz;
            }
        }
        }

        // m x (u.grad)m
        double cross_x = m1 * dmz_u - m2 * dmy_u;
        double cross_y = m2 * dmx_u - m0 * dmz_u;
        double cross_z = m0 * dmy_u - m1 * dmx_u;

        // m x (m x (u.grad)m)
        double double_cross_x = m1 * cross_z - m2 * cross_y;
        double double_cross_y = m2 * cross_x - m0 * cross_z;
        double double_cross_z = m0 * cross_y - m1 * cross_x;

        double beta = stt.stt_beta;
        double inv_gilbert_stt = 1.0 / (1.0 + alpha * alpha);
        double adiabatic_scale = (1.0 + alpha * beta) * inv_gilbert_stt;
        double cross_scale = (alpha - beta) * inv_gilbert_stt;
        rhs_x += adiabatic_scale * (-double_cross_x) + cross_scale * cross_x;
        rhs_y += adiabatic_scale * (-double_cross_y) + cross_scale * cross_y;
        rhs_z += adiabatic_scale * (-double_cross_z) + cross_scale * cross_z;
    }
    
    add_prescribed_spin_torques_fp64(
        idx, m0, m1, m2, alpha, stt, sot, rhs_x, rhs_y, rhs_z);

    // Frozen Spins is a post-assembly constraint: all LLG/STT/SOT sources
    // above are evaluated normally, then the final RHS is projected to zero.
    // Because every explicit stage uses this kernel, candidate states retain
    // the activation reference without a host round-trip.
    if (stt.has_frozen_mask && stt.frozen_mask[idx] != 0) {
        rhs_x = 0.0;
        rhs_y = 0.0;
        rhs_z = 0.0;
    }
    out_x[idx] = rhs_x;
    out_y[idx] = rhs_y;
    out_z[idx] = rhs_z;
}

/* ── Heun predictor kernel ──
 *
 * m_pred = normalize(m + dt · k1)
 *
 * Writes predicted state to (tmp_x, tmp_y, tmp_z).
 */

__global__ void heun_predictor_fp64_kernel(
    const double * __restrict__ mx,
    const double * __restrict__ my,
    const double * __restrict__ mz,
    const double * __restrict__ k1x,
    const double * __restrict__ k1y,
    const double * __restrict__ k1z,
    double * __restrict__ tmp_x,
    double * __restrict__ tmp_y,
    double * __restrict__ tmp_z,
    int n, double dt)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    double px = mx[idx] + dt * k1x[idx];
    double py = my[idx] + dt * k1y[idx];
    double pz = mz[idx] + dt * k1z[idx];

    double norm = sqrt(px * px + py * py + pz * pz);
    double inv_norm = (norm > 0.0) ? 1.0 / norm : 0.0;

    tmp_x[idx] = px * inv_norm;
    tmp_y[idx] = py * inv_norm;
    tmp_z[idx] = pz * inv_norm;
}

/* ── Heun corrector kernel ──
 *
 * m_new = normalize(m_original + 0.5·dt · (k1 + k2))
 *
 * k2 is stored in (h_ex_x, h_ex_y, h_ex_z) — reused as scratch.
 * Writes final state directly into (mx, my, mz).
 */

__global__ void heun_corrector_fp64_kernel(
    double * __restrict__ mx,
    double * __restrict__ my,
    double * __restrict__ mz,
    const double * __restrict__ orig_x,
    const double * __restrict__ orig_y,
    const double * __restrict__ orig_z,
    const double * __restrict__ k1x,
    const double * __restrict__ k1y,
    const double * __restrict__ k1z,
    const double * __restrict__ k2x,
    const double * __restrict__ k2y,
    const double * __restrict__ k2z,
    int n, double half_dt)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    double cx = orig_x[idx] + half_dt * (k1x[idx] + k2x[idx]);
    double cy = orig_y[idx] + half_dt * (k1y[idx] + k2y[idx]);
    double cz = orig_z[idx] + half_dt * (k1z[idx] + k2z[idx]);

    double norm = sqrt(cx * cx + cy * cy + cz * cz);
    double inv_norm = (norm > 0.0) ? 1.0 / norm : 0.0;

    mx[idx] = cx * inv_norm;
    my[idx] = cy * inv_norm;
    mz[idx] = cz * inv_norm;
}

__global__ void project_frozen_fp64_kernel(
    double * __restrict__ mx,
    double * __restrict__ my,
    double * __restrict__ mz,
    const uint8_t * __restrict__ mask,
    const double * __restrict__ rx,
    const double * __restrict__ ry,
    const double * __restrict__ rz,
    int n)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    if (mask[idx] != 0) {
        mx[idx] = rx[idx];
        my[idx] = ry[idx];
        mz[idx] = rz[idx];
    }
}

void launch_project_frozen_fp64(Context &ctx, cudaStream_t stream)
{
    if (!ctx.has_frozen_mask) return;
    const int n = static_cast<int>(ctx.cell_count);
    const int grid = (n + 255) / 256;
    project_frozen_fp64_kernel<<<grid, 256, 0, stream>>>(
        static_cast<double *>(ctx.m.x),
        static_cast<double *>(ctx.m.y),
        static_cast<double *>(ctx.m.z),
        ctx.frozen_mask,
        static_cast<const double *>(ctx.frozen_reference.x),
        static_cast<const double *>(ctx.frozen_reference.y),
        static_cast<const double *>(ctx.frozen_reference.z),
        n);
}

/* ── Full Heun step ── */

static const int BLOCK_SIZE = 256;

static double reduce_rhs_norm_from_evaluated_transport_at_time_fp64(
    Context &ctx,
    double evaluation_time,
    SlonczewskiEventLimit event_limit)
{
    const int n = static_cast<int>(ctx.cell_count);
    const int grid = (n + BLOCK_SIZE - 1) / BLOCK_SIZE;
    const double alpha = ctx.alpha;
    const double gamma_bar = ctx.gamma / (1.0 + alpha * alpha);
    SttParams stt{};
    if (!context_stt_params_at_stage_time(ctx, evaluation_time, event_limit, stt)) {
        return 0.0;
    }

    llg_rhs_fp64_kernel<<<grid, BLOCK_SIZE>>>(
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
        stt, sot_params_from_ctx(ctx),
        ctx.alpha_field, ctx.gamma);
    fullmag_fdm_note_llg_rhs_torque_device_launch(ctx, "Euler fp64 LLG RHS launch");
    if (!launch_add_gpu_transport_torque_fp64(ctx, ctx.m, ctx.k1)) return 0.0;
    if (!elastodynamics::elasto_add_barnett_torque_fp64(ctx, ctx.m, ctx.k1, nullptr)) return 0.0;

    return reduce_max_norm_fp64(ctx, ctx.k1.x, ctx.k1.y, ctx.k1.z, ctx.cell_count);
}

double reduce_current_rhs_norm_from_evaluated_transport_fp64(Context &ctx) {
    return reduce_rhs_norm_from_evaluated_transport_at_time_fp64(
        ctx, ctx.current_time, SlonczewskiEventLimit::None);
}

double reduce_current_rhs_norm_fp64(Context &ctx) {
    if (!context_evaluate_gpu_transport_rhs(
            ctx, ctx.m, ctx.current_time,
            ctx.gpu_transport_active_attempt_id, UINT64_MAX)) return 0.0;
    return reduce_current_rhs_norm_from_evaluated_transport_fp64(ctx);
}

__global__ void heun_elasto_scale_buf_kernel(double * __restrict__ buf, uint64_t len, double scale) {
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < len) buf[i] *= scale;
}

static bool compute_heun_stage_rhs_fp64(
    Context &ctx,
    DeviceVectorField &rhs_out,
    int n,
    int grid,
    double gamma_bar,
    double alpha,
    double evaluation_time,
    uint64_t stage_id,
    SlonczewskiEventLimit event_limit,
    const char *unfused_launch_label)
{
    if (!context_evaluate_gpu_transport_rhs(
            ctx, ctx.m, evaluation_time,
            ctx.gpu_transport_active_attempt_id, stage_id)) {
        return false;
    }
    const bool fuse_local_pipeline = context_local_pipeline_fusion_is_resolved(ctx);
    const bool has_local_spin_torques = ctx.has_slonczewski_stt || ctx.has_sot;
    if (fuse_local_pipeline && !has_local_spin_torques) {
        if (!launch_effective_field_and_base_llg_rhs_fp64(
                ctx, evaluation_time, rhs_out, nullptr)) {
            return false;
        }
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
                    ctx, evaluation_time, rhs_out, stt, sot, nullptr)) {
                return false;
            }
        } else {
            llg_rhs_fp64_kernel<<<grid, BLOCK_SIZE>>>(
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
            fullmag_fdm_note_llg_rhs_torque_device_launch(ctx, unfused_launch_label);
        }
    }
    if (!launch_add_gpu_transport_torque_fp64(ctx, ctx.m, rhs_out)) return false;
    if (!elastodynamics::elasto_add_barnett_torque_fp64(ctx, ctx.m, rhs_out, nullptr)) return false;
    return !abort_step_from_tmp(ctx, false);
}

void launch_heun_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats) {
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + BLOCK_SIZE - 1) / BLOCK_SIZE;

    double alpha = ctx.alpha;
    double gamma_bar = ctx.gamma / (1.0 + alpha * alpha);
    const double step_start_time = ctx.current_time;

    // We need to save original m for the corrector step.
    // Use tmp as storage for original m.
    cudaMemcpy(ctx.tmp.x, ctx.m.x, n * sizeof(double), cudaMemcpyDeviceToDevice);
    cudaMemcpy(ctx.tmp.y, ctx.m.y, n * sizeof(double), cudaMemcpyDeviceToDevice);
    cudaMemcpy(ctx.tmp.z, ctx.m.z, n * sizeof(double), cudaMemcpyDeviceToDevice);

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

    // --- Step 1: Compute field contributions at current m ---
    if (ctx.enable_exchange) {
        launch_exchange_field_fp64(ctx);
    }
    if (ctx.enable_demag) {
        launch_demag_field_fp64(ctx);
        if (!ctx.last_error.empty()) {
            restore_m_from_tmp(ctx);
            return;
        }
    }
    // --- Step 2: Compute k1 = RHS(m, H_eff) ---
    if (!compute_heun_stage_rhs_fp64(
            ctx, ctx.k1, n, grid, gamma_bar, alpha, step_start_time, 1,
            SlonczewskiEventLimit::RightLimit, "Heun fp64 LLG RHS launch")) {
        return;
    }

    // --- Step 3: Predictor: m_pred = normalize(m + dt·k1) ---
    // Write predicted state into m (we saved original in tmp)
    heun_predictor_fp64_kernel<<<grid, BLOCK_SIZE>>>(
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
    if (ctx.has_frozen_mask) {
        project_frozen_fp64_kernel<<<grid, BLOCK_SIZE>>>(
            static_cast<double*>(ctx.m.x),
            static_cast<double*>(ctx.m.y),
            static_cast<double*>(ctx.m.z),
            ctx.frozen_mask,
            static_cast<const double*>(ctx.frozen_reference.x),
            static_cast<const double*>(ctx.frozen_reference.y),
            static_cast<const double*>(ctx.frozen_reference.z),
            n);
    }
    if (abort_step_from_tmp(ctx, false)) return;

    if (ctx.elasto_ws != nullptr) {
        auto *ws = ctx.elasto_ws;
        if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, context_step_end_time(ctx, step_start_time, dt), false, nullptr)) return;
        } else {
            if (ws->has_any_barnett && ws->d_cell_dm_dt != nullptr) {
                if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k1, ws->d_cell_dm_dt, nullptr)) return;
                ws->has_dm_dt = true;
            }
            if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_stage_b, nullptr) ||
                !elastodynamics::elasto_advance_stage_subcycled(
                    ctx, step_start_time, dt, ws->d_hermite_m0, ws->d_cell_m_stage_b, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, nullptr) ||
                !elastodynamics::elasto_compute_h_mel_and_energies(ctx, context_step_end_time(ctx, step_start_time, dt), true, nullptr)) {
                return;
            }
        }
    }

    // --- Step 4: Compute field contributions at predicted m ---
    if (ctx.enable_exchange) {
        launch_exchange_field_fp64(ctx);
    }
    if (ctx.enable_demag) {
        launch_demag_field_fp64(ctx);
        if (!ctx.last_error.empty()) {
            restore_m_from_tmp(ctx);
            return;
        }
    }
    // --- Step 5: Compute k2 = RHS(m_pred, H_eff_pred) ---
    // Store k2 in h_ex (reuse buffer after H_eff has been formed in work)
    {
        const IncomingRegionalPulse incoming(ctx);
        if (!compute_heun_stage_rhs_fp64(
                ctx, ctx.h_ex, n, grid, gamma_bar, alpha, context_step_end_time(ctx, step_start_time, dt), 2,
                SlonczewskiEventLimit::LeftLimit, "minimize fp64 LLG RHS launch")) {
            return;
        }
    }

    // --- Step 6: Corrector: m_new = normalize(m_orig + 0.5·dt·(k1 + k2)) ---
    heun_corrector_fp64_kernel<<<grid, BLOCK_SIZE>>>(
        static_cast<double*>(ctx.m.x),
        static_cast<double*>(ctx.m.y),
        static_cast<double*>(ctx.m.z),
        static_cast<const double*>(ctx.tmp.x),
        static_cast<const double*>(ctx.tmp.y),
        static_cast<const double*>(ctx.tmp.z),
        static_cast<const double*>(ctx.k1.x),
        static_cast<const double*>(ctx.k1.y),
        static_cast<const double*>(ctx.k1.z),
        static_cast<const double*>(ctx.h_ex.x),  // k2
        static_cast<const double*>(ctx.h_ex.y),
        static_cast<const double*>(ctx.h_ex.z),
        n, 0.5 * dt);
    if (ctx.has_frozen_mask) {
        project_frozen_fp64_kernel<<<grid, BLOCK_SIZE>>>(
            static_cast<double*>(ctx.m.x),
            static_cast<double*>(ctx.m.y),
            static_cast<double*>(ctx.m.z),
            ctx.frozen_mask,
            static_cast<const double*>(ctx.frozen_reference.x),
            static_cast<const double*>(ctx.frozen_reference.y),
            static_cast<const double*>(ctx.frozen_reference.z),
            n);
    }
    if (abort_step_from_tmp(ctx, false)) return;

    if (ctx.elasto_ws != nullptr) {
        auto *ws = ctx.elasto_ws;
        if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, context_step_end_time(ctx, step_start_time, dt), false, nullptr)) return;
        } else {
            const uint32_t m3_blocks = static_cast<uint32_t>((3u * ws->n_cells + 255u) / 256u);
            if (!elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.k1, ws->d_hermite_h_dm0, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_hermite_m1, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.h_ex, ws->d_hermite_h_dm1, nullptr)) {
                return;
            }
            heun_elasto_scale_buf_kernel<<<m3_blocks, 256u>>>(ws->d_hermite_h_dm0, 3u * ws->n_cells, dt);
            heun_elasto_scale_buf_kernel<<<m3_blocks, 256u>>>(ws->d_hermite_h_dm1, 3u * ws->n_cells, dt);
            constexpr double c_heun[2] = {0.0, 1.0};
            double eta_u = 0.0;
            if (!elastodynamics::elasto_advance_hermite_corrector_on_stages(
                    ctx, step_start_time, dt, c_heun, 2u,
                    ws->d_hermite_m0, ws->d_hermite_h_dm0,
                    ws->d_hermite_m1, ws->d_hermite_h_dm1,
                    ws->adaptive_u_atol_m, ws->adaptive_u_rtol, eta_u, nullptr) ||
                !elastodynamics::elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, nullptr) ||
                !elastodynamics::elasto_compute_h_mel_and_energies(ctx, context_step_end_time(ctx, step_start_time, dt), true, nullptr)) {
                return;
            }
        }
    }

    // Persist the spin solution associated with the final accepted
    // magnetization independently of the diagnostic policy.  Diagnostics may
    // consume this torque view, but must never trigger another spin solve.
    if (!context_evaluate_gpu_transport_rhs(
            ctx, ctx.m, context_step_end_time(ctx, step_start_time, dt),
            ctx.gpu_transport_active_attempt_id, 3,
            GpuTransportStageRole::EndpointCandidate)) return;

    const uint64_t accepted_step = ctx.step_count + 1;
    const bool fill_control_stats =
        fullmag_fdm_should_fill_control_stats_for_step(ctx, accepted_step);
    if (!fullmag_fdm_should_fill_step_stats_for_step(ctx, accepted_step) &&
        !fill_control_stats) {
        if (!context_complete_gpu_transport_rhs(ctx)) return;
        context_stage_accepted_step(ctx, dt);
        fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt);
        return;
    }
    if (fill_control_stats) {
        if (!context_complete_gpu_transport_rhs(ctx)) return;
        context_stage_accepted_step(ctx, dt);
        if (context_fill_current_stats(ctx, stats)) {
            stats->dt_seconds = dt;
            stats->suggested_next_dt = 0.0;
        }
        return;
    }

    // --- Step 7: Compute diagnostics on the new state ---
    // Field contributions for diagnostics
    if (ctx.enable_exchange) {
        launch_exchange_field_fp64(ctx);
    }
    if (ctx.enable_demag) {
        launch_demag_field_fp64(ctx);
        if (!ctx.last_error.empty()) {
            restore_m_from_tmp(ctx);
            return;
        }
    }
    launch_effective_field_fp64(ctx, context_step_end_time(ctx, step_start_time, dt));

    // Exchange energy
    double e_ex = 0.0;
    if (ctx.enable_exchange) {
        e_ex = launch_exchange_energy_fp64(ctx);
    }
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
    double e_total = e_ex + e_demag + e_ext + e_aniso + e_cubic + e_dmi + e_mel + e_el + e_kin_el;

    // Max |H_eff|
    double max_h_eff = reduce_max_norm_fp64(ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
    double max_h_demag =
        ctx.enable_demag
            ? reduce_max_norm_fp64(ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z, ctx.cell_count)
            : 0.0;

    // Max |m × H_eff| — native torque metric (A/m)
    double max_torque = reduce_max_cross_norm_fp64(ctx,
        ctx.m.x, ctx.m.y, ctx.m.z,
        ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);

    // Max |dm/dt| — full accepted-state RHS, including direct torques.
    double max_dm_dt = reduce_rhs_norm_from_evaluated_transport_at_time_fp64(
        ctx, context_step_end_time(ctx, step_start_time, dt), SlonczewskiEventLimit::LeftLimit);

    // Update context time
    context_stage_accepted_step(ctx, dt);

    // Fill stats
    stats->step = ctx.pending_step_count;
    stats->time_seconds = ctx.pending_time;
    stats->dt_seconds = dt;
    stats->exchange_energy_joules = e_ex;
    stats->demag_energy_joules = e_demag;
    stats->external_energy_joules = e_ext;
    stats->anisotropy_energy_joules = e_aniso;
    stats->cubic_energy_joules = e_cubic;
    stats->dmi_energy_joules = e_dmi;
    stats->total_energy_joules = e_total;
    stats->max_effective_field_amplitude = max_h_eff;
    stats->max_demag_field_amplitude = max_h_demag;
    stats->max_rhs_amplitude = max_dm_dt;
    stats->max_torque_Apm = max_torque;
}

} // namespace fdm
} // namespace fullmag
