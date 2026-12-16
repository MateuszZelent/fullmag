/*
 * llb_heun_fp64.cu — GPU FP64 singularity-free Brillouin-Landau LLB Heun integrator in R^3.
 *
 * Physics contract: docs/physics/1070-strained-vdw-curvilinear-shells-thermodynamics-llb-and-mfm.md
 *   - eq-vdw-llb-pde-decomposition:
 *       dm/dt = -gamma0 * (m x H_tot)
 *               + gamma0 * alpha_perp * H_tot
 *               + gamma0 * (alpha_par - alpha_perp) * ((m . H_tot) / (m^2 + m_reg^2)) * m   [T < Tc]
 *               + zeta_par
 *     For T >= Tc, alpha_perp == alpha_par identically so the 1/m^2 term cancels algebraically.
 *   - eq-vdw-llb-brillouin-field:
 *       H_par = (k_B / (mu_0 * mu_at)) * [Tc(r) - ((S+1)/(3S)) * T * (B_S^{-1}(|m|)/|m|)] * m
 *     with exact Taylor series for |m| < 1e-4, overflow-safe expm1(-2z) safeguarded Newton-Raphson
 *     for 1e-4 <= |m| <= 1 - 1e-9, and a continuous saturation wall past 1 - 1e-9 so low-T states
 *     (e.g. T = 4 K, Tc = 331 K) remain stably bounded at |m| = 1.
 *   - eq-vdw-llb-stochastic-fdt:
 *       Counter-based SplitMix64 + Box-Muller FDT transverse (vanishing for T >= Tc) and
 *       longitudinal thermal noise held constant across predictor and corrector stages.
 *   - Unprojected R^3 updates (NO unit-sphere normalization; only radial cap |m| <= 1).
 */

#include "context.hpp"
#include "fsal_policy.hpp"

#include <cuda_runtime.h>
#include <cmath>
#include <cstdint>

namespace fullmag {
namespace fdm {

extern void launch_exchange_field_fp64(Context &ctx);
extern void launch_demag_field_fp64(Context &ctx);
extern void launch_effective_field_fp64(Context &ctx, double evaluation_time);
extern double launch_exchange_energy_fp64(Context &ctx);
extern double launch_demag_energy_fp64(Context &ctx);
extern double launch_external_energy_fp64(Context &ctx);
extern double reduce_uniaxial_anisotropy_energy_fp64(Context &ctx);
extern double reduce_cubic_anisotropy_energy_fp64(Context &ctx);
extern double reduce_dmi_energy_fp64(Context &ctx);
extern double reduce_magnetoelastic_energy_fp64(Context &ctx);
extern double reduce_max_norm_fp64(
    Context &ctx, const void *vx, const void *vy, const void *vz, uint64_t n);
extern double reduce_max_cross_norm_fp64(
    Context &ctx,
    const void *ax, const void *ay, const void *az,
    const void *bx, const void *by, const void *bz, uint64_t n);
extern void launch_project_frozen_fp64(Context &ctx, cudaStream_t stream);

namespace {

constexpr int LLB_BLOCK_SIZE = 256;
constexpr double LLB_MU0 = 4.0 * kFullmagPi * 1.0e-7;
constexpr double LLB_KB = 1.380649e-23;
constexpr double LLB_TWO_PI = 2.0 * kFullmagPi;

__device__ __forceinline__ void brillouin_and_derivative_fp64(
    double spin_s, double y, double &b_out, double &db_out)
{
    const double a = (2.0 * spin_s + 1.0) / (2.0 * spin_s);
    const double b = 1.0 / (2.0 * spin_s);
    const double ay = a * y;
    if (ay < 1.0e-2) {
        const double a2 = a * a;
        const double b2 = b * b;
        const double a4 = a2 * a2;
        const double b4 = b2 * b2;
        const double a6 = a4 * a2;
        const double b6 = b4 * b2;
        const double y2 = y * y;
        const double c1 = (a2 - b2) / 3.0;
        const double c3 = (a4 - b4) / 45.0;
        const double c5 = 2.0 * (a6 - b6) / 945.0;
        b_out = y * (c1 + y2 * (-c3 + y2 * c5));
        db_out = c1 + y2 * (-3.0 * c3 + y2 * 5.0 * c5);
        return;
    }
    const double by = b * y;
    const double ea = exp(-2.0 * ay);
    const double da = -expm1(-2.0 * ay);
    const double eb = exp(-2.0 * by);
    const double db = -expm1(-2.0 * by);
    b_out = 1.0 + 2.0 * (a * ea / da - b * eb / db);
    const double csch2_a = (4.0 * ea) / (da * da);
    const double csch2_b = (4.0 * eb) / (db * db);
    db_out = b * b * csch2_b - a * a * csch2_a;
}

__device__ __forceinline__ double inv_brillouin_over_m_fp64(double spin_s, double m_norm)
{
    double m = m_norm;
    if (m < 0.0) m = 0.0;
    const double m_cap = 1.0 - 1.0e-9;
    if (m > m_cap) m = m_cap;

    const double sp1 = spin_s + 1.0;
    const double a1 = (3.0 * spin_s) / sp1;
    const double a3 = 9.0 * spin_s * (2.0 * spin_s * spin_s + 2.0 * spin_s + 1.0)
        / (10.0 * sp1 * sp1 * sp1);
    if (m < 1.0e-4) {
        return a1 + a3 * m * m;
    }

    double y_lo = a1 * m;
    double y_hi = 0.0;
    bool has_hi = false;

    double y = m * (a1 + a3 * m * m) / (1.0 - m * m + 0.1);
    if (y < y_lo) y = y_lo;

    for (int iter = 0; iter < 24; ++iter) {
        double b_val = 0.0, db_val = 0.0;
        brillouin_and_derivative_fp64(spin_s, y, b_val, db_val);
        const double f = b_val - m;
        if (f < 0.0) {
            if (y > y_lo) y_lo = y;
        } else {
            if (!has_hi || y < y_hi) {
                y_hi = y;
                has_hi = true;
            }
        }
        if (fabs(f) <= 1.0e-15 * m) break;
        double y_next = 0.0;
        if (db_val > 1.0e-300) {
            y_next = y - f / db_val;
        } else if (has_hi) {
            y_next = 0.5 * (y_lo + y_hi);
        } else {
            y_next = 2.0 * y;
        }
        if (!isfinite(y_next) || y_next <= y_lo || (has_hi && y_next >= y_hi)) {
            y = has_hi ? 0.5 * (y_lo + y_hi) : (2.0 * y_lo);
        } else {
            y = y_next;
        }
    }
    return y / m;
}

__device__ __forceinline__ uint64_t llb_splitmix64(uint64_t z)
{
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
    return z ^ (z >> 31);
}

__device__ __forceinline__ double llb_counter_uniform(
    uint64_t seed, uint64_t step, uint64_t cell, uint64_t stream)
{
    const uint64_t key = seed
        + step * 0x9E3779B97F4A7C15ULL
        + cell * 0x517CC1B727220A95ULL
        + stream * 0x6C62272E07BB0142ULL;
    const uint64_t bits = llb_splitmix64(key);
    return (static_cast<double>(bits >> 11) + 1.0) / (static_cast<double>(1ULL << 53) + 1.0);
}

__device__ __forceinline__ void llb_counter_normal_vec3(
    uint64_t seed, uint64_t step, uint64_t cell, uint64_t stream_base,
    double &gx, double &gy, double &gz)
{
    double u1 = llb_counter_uniform(seed, step, cell, stream_base);
    const double u2 = llb_counter_uniform(seed, step, cell, stream_base + 1ULL);
    double u3 = llb_counter_uniform(seed, step, cell, stream_base + 2ULL);
    const double u4 = llb_counter_uniform(seed, step, cell, stream_base + 3ULL);
    if (u1 < 1.0e-300) u1 = 1.0e-300;
    if (u3 < 1.0e-300) u3 = 1.0e-300;
    const double r1 = sqrt(-2.0 * log(u1));
    const double r2 = sqrt(-2.0 * log(u3));
    const double t1 = LLB_TWO_PI * u2;
    const double t2 = LLB_TWO_PI * u4;
    gx = r1 * cos(t1);
    gy = r1 * sin(t1);
    gz = r2 * cos(t2);
}

__global__ void llb_copy_vec3_fp64_kernel(
    const double * __restrict__ sx,
    const double * __restrict__ sy,
    const double * __restrict__ sz,
    double * __restrict__ dx,
    double * __restrict__ dy,
    double * __restrict__ dz,
    int n)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    dx[idx] = sx[idx];
    dy[idx] = sy[idx];
    dz[idx] = sz[idx];
}

__global__ void llb_rhs_fp64_kernel(
    const double * __restrict__ mx_in,
    const double * __restrict__ my_in,
    const double * __restrict__ mz_in,
    const double * __restrict__ hx_in,
    const double * __restrict__ hy_in,
    const double * __restrict__ hz_in,
    const uint8_t * __restrict__ active_mask,
    const uint8_t * __restrict__ frozen_mask,
    const double * __restrict__ ms_field,
    const double * __restrict__ tc_field,
    double * __restrict__ out_x,
    double * __restrict__ out_y,
    double * __restrict__ out_z,
    int n,
    int has_active_mask,
    int has_frozen_mask,
    int disable_precession,
    double ms_scalar,
    double gamma0,
    double temperature_k,
    double spin_s,
    double lambda_damp,
    double mu_at,
    double tc_scalar,
    double m_reg,
    int enable_thermal_noise,
    uint64_t thermal_seed,
    uint64_t step_index,
    double cell_volume,
    double dt)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    const double ms0 = ms_field ? ms_field[idx] : ms_scalar;
    if ((has_active_mask && active_mask[idx] == 0) ||
        (has_frozen_mask && frozen_mask[idx] != 0) ||
        ms0 <= 0.0) {
        out_x[idx] = 0.0;
        out_y[idx] = 0.0;
        out_z[idx] = 0.0;
        return;
    }

    const double tc_k = tc_field ? tc_field[idx] : tc_scalar;
    if (tc_k <= 0.0) {
        out_x[idx] = 0.0;
        out_y[idx] = 0.0;
        out_z[idx] = 0.0;
        return;
    }

    const double mx = mx_in[idx];
    const double my = my_in[idx];
    const double mz = mz_in[idx];
    const double m_sq = mx * mx + my * my + mz * mz;
    const double m_norm = sqrt(m_sq);

    // Smooth Brillouin-Landau longitudinal field with continuous saturation wall past m_cap
    const double m_cap = 1.0 - 1.0e-9;
    const double pre = (spin_s + 1.0) / (3.0 * spin_s);
    double eff_t_q = 0.0;
    if (m_norm <= m_cap) {
        eff_t_q = pre * temperature_k * inv_brillouin_over_m_fp64(spin_s, m_norm);
    } else {
        const double eff_t_q_cap = pre * temperature_k * inv_brillouin_over_m_fp64(spin_s, m_cap);
        const double wall_base = (eff_t_q_cap > tc_k) ? eff_t_q_cap : tc_k;
        eff_t_q = wall_base + (tc_k / 0.01) * (m_norm - m_cap);
    }
    const double h_par_coeff = (LLB_KB / (LLB_MU0 * mu_at)) * (tc_k - eff_t_q);

    // Damping parameters with exact algebraic cancellation of 1/m^2 when T >= Tc
    const double ratio = temperature_k / tc_k;
    const double alpha_par = lambda_damp * (2.0 / 3.0) * ratio;
    const bool is_below_tc = ratio < 1.0;
    const double alpha_perp = is_below_tc ? (lambda_damp * (1.0 - ratio / 3.0)) : alpha_par;

    // FDT transverse and longitudinal noise (constant across Heun stages for a given step_index)
    double h_th_x = 0.0, h_th_y = 0.0, h_th_z = 0.0;
    double zeta_x = 0.0, zeta_y = 0.0, zeta_z = 0.0;
    if (enable_thermal_noise && temperature_k > 0.0 && dt > 0.0) {
        const double kbt = LLB_KB * temperature_k;
        const double denom_mv_dt = LLB_MU0 * ms0 * cell_volume * dt;
        if (denom_mv_dt > 0.0) {
            if (alpha_par > 0.0) {
                const double sigma_zeta = sqrt(2.0 * gamma0 * alpha_par * kbt / denom_mv_dt);
                double gx = 0.0, gy = 0.0, gz = 0.0;
                llb_counter_normal_vec3(
                    thermal_seed, step_index, static_cast<uint64_t>(idx), 4ULL, gx, gy, gz);
                zeta_x = sigma_zeta * gx;
                zeta_y = sigma_zeta * gy;
                zeta_z = sigma_zeta * gz;
            }
            if (is_below_tc && alpha_perp > alpha_par && alpha_perp > 0.0) {
                const double sigma_h = sqrt(
                    (2.0 * kbt / (gamma0 * denom_mv_dt))
                    * ((alpha_perp - alpha_par) / (alpha_perp * alpha_perp)));
                double gx = 0.0, gy = 0.0, gz = 0.0;
                llb_counter_normal_vec3(
                    thermal_seed, step_index, static_cast<uint64_t>(idx), 0ULL, gx, gy, gz);
                h_th_x = sigma_h * gx;
                h_th_y = sigma_h * gy;
                h_th_z = sigma_h * gz;
            }
        }
    }

    const double h_tot_x = hx_in[idx] + h_par_coeff * mx + h_th_x;
    const double h_tot_y = hy_in[idx] + h_par_coeff * my + h_th_y;
    const double h_tot_z = hz_in[idx] + h_par_coeff * mz + h_th_z;

    double px = 0.0, py = 0.0, pz = 0.0;
    if (!disable_precession) {
        px = my * h_tot_z - mz * h_tot_y;
        py = mz * h_tot_x - mx * h_tot_z;
        pz = mx * h_tot_y - my * h_tot_x;
    }

    double long_coeff = 0.0;
    if (is_below_tc) {
        const double m_dot_h = mx * h_tot_x + my * h_tot_y + mz * h_tot_z;
        long_coeff = gamma0 * (alpha_par - alpha_perp) * m_dot_h / (m_sq + m_reg * m_reg);
    }

    out_x[idx] = -gamma0 * px + gamma0 * alpha_perp * h_tot_x + long_coeff * mx + zeta_x;
    out_y[idx] = -gamma0 * py + gamma0 * alpha_perp * h_tot_y + long_coeff * my + zeta_y;
    out_z[idx] = -gamma0 * pz + gamma0 * alpha_perp * h_tot_z + long_coeff * mz + zeta_z;
}

__global__ void llb_heun_predictor_fp64_kernel(
    const double * __restrict__ m0_x,
    const double * __restrict__ m0_y,
    const double * __restrict__ m0_z,
    const double * __restrict__ k1_x,
    const double * __restrict__ k1_y,
    const double * __restrict__ k1_z,
    const uint8_t * __restrict__ active_mask,
    const double * __restrict__ ms_field,
    double * __restrict__ out_x,
    double * __restrict__ out_y,
    double * __restrict__ out_z,
    int n,
    int has_active_mask,
    double ms_scalar,
    double dt)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    const double ms0 = ms_field ? ms_field[idx] : ms_scalar;
    if ((has_active_mask && active_mask[idx] == 0) || ms0 <= 0.0) {
        out_x[idx] = 0.0;
        out_y[idx] = 0.0;
        out_z[idx] = 0.0;
        return;
    }

    double px = m0_x[idx] + dt * k1_x[idx];
    double py = m0_y[idx] + dt * k1_y[idx];
    double pz = m0_z[idx] + dt * k1_z[idx];

    // Unprojected in R^3; enforce only the physical Brillouin domain upper bound |m| <= 1.
    const double r = sqrt(px * px + py * py + pz * pz);
    if (r > 1.0) {
        const double inv_r = 1.0 / r;
        px *= inv_r;
        py *= inv_r;
        pz *= inv_r;
    }
    out_x[idx] = px;
    out_y[idx] = py;
    out_z[idx] = pz;
}

__global__ void llb_heun_corrector_fp64_kernel(
    const double * __restrict__ m0_x,
    const double * __restrict__ m0_y,
    const double * __restrict__ m0_z,
    const double * __restrict__ k1_x,
    const double * __restrict__ k1_y,
    const double * __restrict__ k1_z,
    const double * __restrict__ k2_x,
    const double * __restrict__ k2_y,
    const double * __restrict__ k2_z,
    const uint8_t * __restrict__ active_mask,
    const double * __restrict__ ms_field,
    double * __restrict__ out_x,
    double * __restrict__ out_y,
    double * __restrict__ out_z,
    int n,
    int has_active_mask,
    double ms_scalar,
    double half_dt)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    const double ms0 = ms_field ? ms_field[idx] : ms_scalar;
    if ((has_active_mask && active_mask[idx] == 0) || ms0 <= 0.0) {
        out_x[idx] = 0.0;
        out_y[idx] = 0.0;
        out_z[idx] = 0.0;
        return;
    }

    double px = m0_x[idx] + half_dt * (k1_x[idx] + k2_x[idx]);
    double py = m0_y[idx] + half_dt * (k1_y[idx] + k2_y[idx]);
    double pz = m0_z[idx] + half_dt * (k1_z[idx] + k2_z[idx]);

    // Unprojected in R^3; enforce only the physical Brillouin domain upper bound |m| <= 1.
    const double r = sqrt(px * px + py * py + pz * pz);
    if (r > 1.0) {
        const double inv_r = 1.0 / r;
        px *= inv_r;
        py *= inv_r;
        pz *= inv_r;
    }
    out_x[idx] = px;
    out_y[idx] = py;
    out_z[idx] = pz;
}

static bool compute_llb_stage_rhs_fp64(
    Context &ctx,
    DeviceVectorField &rhs_out,
    int n,
    int grid,
    double evaluation_time,
    double dt,
    bool include_thermal_noise)
{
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
    launch_effective_field_fp64(ctx, evaluation_time);
    if (poll_interrupt(ctx)) {
        abort_step_after_interrupt(ctx, false);
        return false;
    }

    const double cell_volume = ctx.dx * ctx.dy * ctx.dz;
    llb_rhs_fp64_kernel<<<grid, LLB_BLOCK_SIZE>>>(
        static_cast<const double *>(ctx.m.x),
        static_cast<const double *>(ctx.m.y),
        static_cast<const double *>(ctx.m.z),
        static_cast<const double *>(ctx.work.x),
        static_cast<const double *>(ctx.work.y),
        static_cast<const double *>(ctx.work.z),
        ctx.active_mask,
        ctx.frozen_mask,
        ctx.ms_field,
        ctx.llb_tc_field,
        static_cast<double *>(rhs_out.x),
        static_cast<double *>(rhs_out.y),
        static_cast<double *>(rhs_out.z),
        n,
        ctx.has_active_mask ? 1 : 0,
        ctx.has_frozen_mask ? 1 : 0,
        ctx.disable_precession ? 1 : 0,
        ctx.Ms,
        ctx.gamma,
        ctx.llb_temperature_k,
        ctx.llb_spin_s,
        ctx.llb_lambda_damp,
        ctx.llb_mu_at_j_per_t,
        ctx.llb_curie_temperature_k,
        ctx.llb_m_reg,
        (include_thermal_noise && ctx.llb_enable_thermal_noise) ? 1 : 0,
        ctx.llb_thermal_seed,
        ctx.accepted_step_index,
        cell_volume,
        dt);
    return !abort_step_from_tmp(ctx, false);
}

} // namespace

void launch_llb_heun_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats)
{
    const int n = static_cast<int>(ctx.cell_count);
    const int grid = (n + LLB_BLOCK_SIZE - 1) / LLB_BLOCK_SIZE;
    const double step_start_time = ctx.current_time;

    // Save original m in tmp via device kernel (zero host-transfer callsites).
    llb_copy_vec3_fp64_kernel<<<grid, LLB_BLOCK_SIZE>>>(
        static_cast<const double *>(ctx.m.x),
        static_cast<const double *>(ctx.m.y),
        static_cast<const double *>(ctx.m.z),
        static_cast<double *>(ctx.tmp.x),
        static_cast<double *>(ctx.tmp.y),
        static_cast<double *>(ctx.tmp.z),
        n);

    // Stage 1: k1 = RHS_LLB(m0, H_eff(m0); noise(step))
    if (!compute_llb_stage_rhs_fp64(ctx, ctx.k1, n, grid, step_start_time, dt, true)) {
        return;
    }

    // Unprojected predictor: m_pred = m0 + dt * k1 (with |m| <= 1 upper-bound safeguard)
    llb_heun_predictor_fp64_kernel<<<grid, LLB_BLOCK_SIZE>>>(
        static_cast<const double *>(ctx.tmp.x),
        static_cast<const double *>(ctx.tmp.y),
        static_cast<const double *>(ctx.tmp.z),
        static_cast<const double *>(ctx.k1.x),
        static_cast<const double *>(ctx.k1.y),
        static_cast<const double *>(ctx.k1.z),
        ctx.active_mask,
        ctx.ms_field,
        static_cast<double *>(ctx.m.x),
        static_cast<double *>(ctx.m.y),
        static_cast<double *>(ctx.m.z),
        n,
        ctx.has_active_mask ? 1 : 0,
        ctx.Ms,
        dt);
    if (ctx.has_frozen_mask) {
        launch_project_frozen_fp64(ctx, nullptr);
    }
    if (abort_step_from_tmp(ctx, false)) return;

    // Stage 2: k2 = RHS_LLB(m_pred, H_eff(m_pred); same noise(step)), stored in ctx.h_ex
    if (!compute_llb_stage_rhs_fp64(ctx, ctx.h_ex, n, grid, step_start_time + dt, dt, true)) {
        return;
    }

    // Unprojected corrector: m_new = m0 + 0.5 * dt * (k1 + k2)
    llb_heun_corrector_fp64_kernel<<<grid, LLB_BLOCK_SIZE>>>(
        static_cast<const double *>(ctx.tmp.x),
        static_cast<const double *>(ctx.tmp.y),
        static_cast<const double *>(ctx.tmp.z),
        static_cast<const double *>(ctx.k1.x),
        static_cast<const double *>(ctx.k1.y),
        static_cast<const double *>(ctx.k1.z),
        static_cast<const double *>(ctx.h_ex.x),
        static_cast<const double *>(ctx.h_ex.y),
        static_cast<const double *>(ctx.h_ex.z),
        ctx.active_mask,
        ctx.ms_field,
        static_cast<double *>(ctx.m.x),
        static_cast<double *>(ctx.m.y),
        static_cast<double *>(ctx.m.z),
        n,
        ctx.has_active_mask ? 1 : 0,
        ctx.Ms,
        0.5 * dt);
    if (ctx.has_frozen_mask) {
        launch_project_frozen_fp64(ctx, nullptr);
    }
    if (abort_step_from_tmp(ctx, false)) return;

    const uint64_t accepted_step = ctx.step_count + 1;
    const bool fill_control_stats =
        fullmag_fdm_should_fill_control_stats_for_step(ctx, accepted_step);
    if (!fullmag_fdm_should_fill_step_stats_for_step(ctx, accepted_step) &&
        !fill_control_stats) {
        context_stage_accepted_step(ctx, dt);
        fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt);
        return;
    }

    // Diagnostics on accepted state (deterministic LLB RHS for max_rhs_amplitude)
    if (!compute_llb_stage_rhs_fp64(ctx, ctx.k1, n, grid, step_start_time + dt, dt, false)) {
        return;
    }

    double e_ex = 0.0;
    if (ctx.enable_exchange) {
        e_ex = launch_exchange_energy_fp64(ctx);
    }
    const double e_demag = launch_demag_energy_fp64(ctx);
    const double e_ext = launch_external_energy_fp64(ctx);
    const double e_aniso = reduce_uniaxial_anisotropy_energy_fp64(ctx);
    const double e_cubic = reduce_cubic_anisotropy_energy_fp64(ctx);
    const double e_dmi = reduce_dmi_energy_fp64(ctx);
    const double e_mel = reduce_magnetoelastic_energy_fp64(ctx);
    const double e_total = e_ex + e_demag + e_ext + e_aniso + e_cubic + e_dmi + e_mel;

    const double max_h_eff = reduce_max_norm_fp64(
        ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
    const double max_h_demag = ctx.enable_demag
        ? reduce_max_norm_fp64(ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z, ctx.cell_count)
        : 0.0;
    const double max_torque = reduce_max_cross_norm_fp64(
        ctx, ctx.m.x, ctx.m.y, ctx.m.z,
        ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
    const double max_dm_dt = reduce_max_norm_fp64(
        ctx, ctx.k1.x, ctx.k1.y, ctx.k1.z, ctx.cell_count);

    context_stage_accepted_step(ctx, dt);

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
