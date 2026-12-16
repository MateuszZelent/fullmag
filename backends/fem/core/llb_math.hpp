#pragma once

/*
 * Shared FP64 Brillouin-Landau LLB constitutive math (__host__ __device__).
 *
 * Implements the singularity-free Brillouin-Landau longitudinal field,
 * exact 1/m^2-cancelled R^3 LLB RHS decomposition, and Evans FDT stochastic
 * thermal noise helpers defined in:
 *   docs/physics/1070-strained-vdw-curvilinear-shells-thermodynamics-llb-and-mfm.md
 *
 * Shared verbatim between FEM CPU and FEM GPU FP64 kernels so both lanes
 * satisfy machine-precision parity across T < Tc, T == Tc, and T > Tc.
 */

#include <cmath>
#include <cstdint>

#if defined(__CUDACC__)
#define FULLMAG_LLB_HD __host__ __device__
#else
#define FULLMAG_LLB_HD
#endif

namespace fullmag::fem::llb_math {

inline constexpr double kMu0 = 1.2566370614359172953850573533118e-6;
inline constexpr double kBoltzmann = 1.380649e-23;
inline constexpr double kTwoPi = 6.283185307179586476925286766559;
inline constexpr double kDefaultMReg = 1.0e-12;
inline constexpr double kMaxMClamp = 1.0 - 1.0e-9;

FULLMAG_LLB_HD inline double safe_coth(double z) noexcept
{
    if (z >= 1.0) {
        const double e = exp(-2.0 * z);
        return (1.0 + e) / (1.0 - e);
    }
    return 1.0 / tanh(z);
}

FULLMAG_LLB_HD inline double safe_csch_sq(double z) noexcept
{
    if (z >= 1.0) {
        const double e = exp(-2.0 * z);
        const double denom = 1.0 - e;
        return (4.0 * e) / (denom * denom);
    }
    const double s = sinh(z);
    return 1.0 / (s * s);
}

FULLMAG_LLB_HD inline double brillouin_value(double spin_s, double y) noexcept
{
    if (y <= 0.0) {
        return 0.0;
    }
    const double a = (2.0 * spin_s + 1.0) / (2.0 * spin_s);
    const double b = 1.0 / (2.0 * spin_s);
    const double ay = a * y;
    const double by = b * y;
    if (ay < 0.2) {
        // Cancellation-free Maclaurin series where 1/y poles cancel analytically.
        const double a2 = a * a;
        const double b2 = b * b;
        const double a4 = a2 * a2;
        const double b4 = b2 * b2;
        const double a6 = a4 * a2;
        const double b6 = b4 * b2;
        const double a8 = a4 * a4;
        const double b8 = b4 * b4;
        const double a10 = a8 * a2;
        const double b10 = b8 * b2;
        const double a12 = a6 * a6;
        const double b12 = b6 * b6;
        const double y2 = y * y;
        const double p2 = a2 - b2;
        const double p4 = a4 - b4;
        const double p6 = a6 - b6;
        const double p8 = a8 - b8;
        const double p10 = a10 - b10;
        const double p12 = a12 - b12;
        return y * (p2 / 3.0 - y2 * (p4 / 45.0 - y2 * (2.0 * p6 / 945.0 -
            y2 * (p8 / 4725.0 - y2 * (2.0 * p10 / 93555.0 -
            y2 * (1382.0 * p12 / 638512875.0))))));
    }
    if (by >= 1.0) {
        // Compute 1 - (1 - B_S(y)) to avoid cancellation near B_S = 1.
        const double ea = exp(-2.0 * ay);
        const double eb = exp(-2.0 * by);
        const double one_minus_b =
            (2.0 * b * eb) / (1.0 - eb) - (2.0 * a * ea) / (1.0 - ea);
        return 1.0 - one_minus_b;
    }
    return a * safe_coth(ay) - b * safe_coth(by);
}

FULLMAG_LLB_HD inline double brillouin_derivative(double spin_s, double y) noexcept
{
    if (y <= 0.0) {
        return (spin_s + 1.0) / (3.0 * spin_s);
    }
    const double a = (2.0 * spin_s + 1.0) / (2.0 * spin_s);
    const double b = 1.0 / (2.0 * spin_s);
    const double ay = a * y;
    const double by = b * y;
    if (ay < 0.2) {
        // Cancellation-free derivative of Maclaurin series (1/y^2 poles cancel).
        const double a2 = a * a;
        const double b2 = b * b;
        const double a4 = a2 * a2;
        const double b4 = b2 * b2;
        const double a6 = a4 * a2;
        const double b6 = b4 * b2;
        const double a8 = a4 * a4;
        const double b8 = b4 * b4;
        const double a10 = a8 * a2;
        const double b10 = b8 * b2;
        const double a12 = a6 * a6;
        const double b12 = b6 * b6;
        const double y2 = y * y;
        const double p2 = a2 - b2;
        const double p4 = a4 - b4;
        const double p6 = a6 - b6;
        const double p8 = a8 - b8;
        const double p10 = a10 - b10;
        const double p12 = a12 - b12;
        return p2 / 3.0 - y2 * (p4 / 15.0 - y2 * (2.0 * p6 / 189.0 -
            y2 * (p8 / 675.0 - y2 * (2.0 * p10 / 10395.0 -
            y2 * (15202.0 * p12 / 638512875.0)))));
    }
    return -(a * a) * safe_csch_sq(ay) + (b * b) * safe_csch_sq(by);
}

/*
 * Exact smooth ratio B_S^{-1}(m) / m for m >= 0.
 *
 * Uses exact Taylor series for m < 1e-4 (error < 1e-15 in FP64) and
 * bracket-safeguarded Newton-Raphson for m >= 1e-4 (clamped at 1 - 1e-9).
 */
FULLMAG_LLB_HD inline double inv_brillouin_over_m(double spin_s, double m_norm) noexcept
{
    const double m_clamped =
        (m_norm <= 0.0) ? 0.0 : ((m_norm > kMaxMClamp) ? kMaxMClamp : m_norm);
    const double sp1 = spin_s + 1.0;
    const double a1 = (3.0 * spin_s) / sp1;
    const double a3 =
        9.0 * spin_s * (2.0 * spin_s * spin_s + 2.0 * spin_s + 1.0) /
        (10.0 * sp1 * sp1 * sp1);

    if (m_clamped < 1.0e-4) {
        return a1 + a3 * (m_clamped * m_clamped);
    }

    // Strict bracket [y_lo, y_hi] because B_S(y) is strictly increasing and concave.
    double y_lo = 0.0;
    double y = (m_clamped < 0.99)
        ? m_clamped * (a1 + a3 * (m_clamped * m_clamped)) / (1.0 - m_clamped * m_clamped + 0.1)
        : -spin_s * log((1.0 - m_clamped) * spin_s + 1.0e-30);
    if (!(y > 0.0)) {
        y = a1 * m_clamped;
    }

    double y_hi = y;
    if (y_hi < a1 * m_clamped) {
        y_hi = a1 * m_clamped;
    }
    for (int expand = 0; expand < 64; ++expand) {
        if (brillouin_value(spin_s, y_hi) >= m_clamped) {
            break;
        }
        y_lo = y_hi;
        y_hi *= 2.0;
    }
    if (y <= y_lo || y >= y_hi) {
        y = 0.5 * (y_lo + y_hi);
    }

    for (int iter = 0; iter < 24; ++iter) {
        const double f = brillouin_value(spin_s, y) - m_clamped;
        if (f < 0.0) {
            if (y > y_lo) {
                y_lo = y;
            }
        } else {
            if (y < y_hi) {
                y_hi = y;
            }
        }
        if (fabs(f) <= 1.0e-15 * m_clamped) {
            break;
        }
        const double df = brillouin_derivative(spin_s, y);
        double y_next = y;
        if (df > 1.0e-300) {
            y_next = y - f / df;
        } else {
            y_next = 0.5 * (y_lo + y_hi);
        }
        if (!(y_next > y_lo && y_next < y_hi)) {
            y_next = 0.5 * (y_lo + y_hi);
        }
        const double step = fabs(y_next - y);
        y = y_next;
        if (step <= 1.0e-15 * fabs(y)) {
            break;
        }
    }
    return y / m_clamped;
}

/*
 * Longitudinal restoring field coefficient C_par such that
 * H_parallel = C_par * m [A/m], C^infinity across T == Tc(r).
 */
FULLMAG_LLB_HD inline double longitudinal_field_coeff(
    double spin_s,
    double mu_at_j_per_t,
    double temperature_k,
    double tc_k,
    double m_norm) noexcept
{
    const double scale = kBoltzmann / (kMu0 * mu_at_j_per_t);
    const double slope = (spin_s + 1.0) / (3.0 * spin_s);
    if (m_norm <= kMaxMClamp) {
        const double inv_b_over_m = inv_brillouin_over_m(spin_s, m_norm);
        return scale * (tc_k - slope * temperature_k * inv_b_over_m);
    }
    // At ultra-low T << Tc, B_S^{-1}(kMaxMClamp) can satisfy
    // ((S+1)/(3S))*T*B_S^{-1}(m_cap)/m_cap < Tc. Continue with a restoring
    // saturation wall above m_cap so |m| remains bounded near 1.0 while
    // keeping m <= m_cap (including T == Tc and T > Tc Curie-Weiss) exact.
    const double eff_cap = slope * temperature_k * inv_brillouin_over_m(spin_s, kMaxMClamp);
    const double eff_base = (eff_cap > tc_k) ? eff_cap : tc_k;
    const double eff_t_inv_b = eff_base + (tc_k / 0.01) * (m_norm - kMaxMClamp);
    return scale * (tc_k - eff_t_inv_b);
}

FULLMAG_LLB_HD inline uint64_t splitmix64(uint64_t x) noexcept
{
    x += 0x9e3779b97f4a7c15ULL;
    x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9ULL;
    x = (x ^ (x >> 27)) * 0x94d049bb133111ebULL;
    return x ^ (x >> 31);
}

FULLMAG_LLB_HD inline double u64_to_uniform_open01(uint64_t x) noexcept
{
    return (static_cast<double>(x >> 11) + 0.5) * (1.0 / 9007199254740992.0);
}

FULLMAG_LLB_HD inline void sample_gaussian_pair(
    uint64_t seed,
    uint64_t step_index,
    uint64_t node_key,
    uint64_t pair_tag,
    double &z0,
    double &z1) noexcept
{
    const uint64_t base =
        splitmix64(seed ^ (step_index * 0x9e3779b97f4a7c15ULL) ^ (node_key * 0xbf58476d1ce4e5b9ULL));
    const double u1 = u64_to_uniform_open01(splitmix64(base ^ (pair_tag * 2ULL + 0ULL)));
    const double u2 = u64_to_uniform_open01(splitmix64(base ^ (pair_tag * 2ULL + 1ULL)));
    const double r = sqrt(-2.0 * log(u1));
    const double theta = kTwoPi * u2;
    z0 = r * cos(theta);
    z1 = r * sin(theta);
}

/*
 * Evaluate singularity-free R^3 LLB RHS at a single node (including optional
 * Evans FDT transverse + longitudinal stochastic terms).
 *
 * h_eff already contains H_parallel(m, T, Tc).
 */
FULLMAG_LLB_HD inline void evaluate_llb_node_rhs(
    double mx, double my, double mz,
    double hx, double hy, double hz,
    double gamma0,
    double lambda_damp,
    double temperature_k,
    double tc_k,
    double m_reg,
    bool precession_enabled,
    bool enable_thermal_noise,
    double ms0,
    double node_volume,
    double dt_seconds,
    uint64_t thermal_seed,
    uint64_t step_index,
    uint64_t noise_node_key,
    double &rx, double &ry, double &rz) noexcept
{
    const double ratio = temperature_k / tc_k;
    const double alpha_par = lambda_damp * (2.0 / 3.0) * ratio;
    const bool below_tc = (ratio < 1.0);
    const double alpha_perp = below_tc
        ? (lambda_damp * (1.0 - ratio / 3.0))
        : alpha_par;
    // Identically 0.0 when T >= Tc -> exact cancellation of 1/m^2 at and above Tc!
    const double delta_alpha = below_tc ? (alpha_par - alpha_perp) : 0.0;

    // p = m x H_eff
    const double px = my * hz - mz * hy;
    const double py = mz * hx - mx * hz;
    const double pz = mx * hy - my * hx;

    const double m_sq = mx * mx + my * my + mz * mz;
    const double m_dot_h = mx * hx + my * hy + mz * hz;
    const double inv_m_sq = below_tc ? (1.0 / (m_sq + m_reg * m_reg)) : 0.0;

    const double prec = precession_enabled ? 1.0 : 0.0;
    const double par_scale = gamma0 * delta_alpha * m_dot_h * inv_m_sq;

    rx = -gamma0 * prec * px + gamma0 * alpha_perp * hx + par_scale * mx;
    ry = -gamma0 * prec * py + gamma0 * alpha_perp * hy + par_scale * my;
    rz = -gamma0 * prec * pz + gamma0 * alpha_perp * hz + par_scale * mz;

    if (enable_thermal_noise && temperature_k > 0.0 && dt_seconds > 0.0 &&
        ms0 > 0.0 && node_volume > 0.0) {
        const double moment_i = ms0 * node_volume;
        const double denom_mu0_moment_dt = kMu0 * moment_i * dt_seconds;

        // Longitudinal noise drift zeta_par (channels 0..2), active for all T > 0.
        if (alpha_par > 0.0) {
            double g0 = 0.0, g1 = 0.0, g2 = 0.0, g3 = 0.0;
            sample_gaussian_pair(thermal_seed, step_index, noise_node_key, 1ULL, g0, g1);
            sample_gaussian_pair(thermal_seed, step_index, noise_node_key, 2ULL, g2, g3);
            const double sigma_par = sqrt(
                (2.0 * gamma0 * alpha_par * kBoltzmann * temperature_k) / denom_mu0_moment_dt);
            rx += sigma_par * g0;
            ry += sigma_par * g1;
            rz += sigma_par * g2;
        }

        // Transverse thermal field H_th_perp (channels 3..5), active only for T < Tc.
        if (below_tc && alpha_perp > alpha_par && alpha_perp > 0.0) {
            double g0 = 0.0, g1 = 0.0, g2 = 0.0, g3 = 0.0;
            sample_gaussian_pair(thermal_seed, step_index, noise_node_key, 3ULL, g0, g1);
            sample_gaussian_pair(thermal_seed, step_index, noise_node_key, 4ULL, g2, g3);
            const double sigma_h_perp = sqrt(
                ((2.0 * kBoltzmann * temperature_k) / (gamma0 * denom_mu0_moment_dt)) *
                ((alpha_perp - alpha_par) / (alpha_perp * alpha_perp)));
            const double htx = sigma_h_perp * g0;
            const double hty = sigma_h_perp * g1;
            const double htz = sigma_h_perp * g2;
            const double m_dot_ht = mx * htx + my * hty + mz * htz;
            const double proj = m_dot_ht * inv_m_sq;
            rx += gamma0 * alpha_perp * (htx - proj * mx);
            ry += gamma0 * alpha_perp * (hty - proj * my);
            rz += gamma0 * alpha_perp * (htz - proj * mz);
        }
    }
}

} // namespace fullmag::fem::llb_math
