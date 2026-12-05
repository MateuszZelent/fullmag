#ifndef FULLMAG_FDM_CORE_PIEZO_COMMON_HPP
#define FULLMAG_FDM_CORE_PIEZO_COMMON_HPP

/*
 * piezo_common.hpp — Shared FP64 quasi-electrostatic piezoelectric math helpers
 * (Track B1 / Gate G12), compiled identically on host C++ (CPU HPC, Floquet 1D,
 * Harmonic Balance 3D) and CUDA device kernels (GPU Virieux / cuDSS).
 *
 * Exact IEEE Std 176-1987 SI stress-charge constitutive equations:
 *   T_V = C^E_V * eps_V - e_V^T * E = C^E_V * eps_V + e_V^T * grad(phi_e)
 *   D   = e_V   * eps_V + eps^S * E = e_V   * eps_V - eps^S * grad(phi_e)
 *   div(D) = rho_free
 *
 * Voigt order: [11, 22, 33, 23, 13, 12] with engineering shear gamma_ij = 2*eps_ij.
 * Permittivity layout: row-major upper triangle [xx, xy, xz, yy, yz, zz] [F/m].
 */

#include "fullmag_fdm.h"

#include <cmath>
#include <cstdint>

#if defined(__CUDACC__)
#define FULLMAG_PIEZO_HD __host__ __device__
#else
#define FULLMAG_PIEZO_HD
#endif

namespace fullmag {
namespace fdm {
namespace piezo_common {

static constexpr double kPi = 3.14159265358979323846;
static constexpr double kVacuumPermittivity = 8.8541878128e-12; /* eps_0 [F/m] */
static constexpr double kEps0 = kVacuumPermittivity;

FULLMAG_PIEZO_HD inline bool piezo_isfinite(double x) {
#if defined(__CUDA_ARCH__)
    return isfinite(x);
#else
    return std::isfinite(x);
#endif
}

FULLMAG_PIEZO_HD inline double piezo_fabs(double x) {
#if defined(__CUDA_ARCH__)
    return fabs(x);
#else
    return std::fabs(x);
#endif
}

FULLMAG_PIEZO_HD inline double piezo_sqrt(double x) {
#if defined(__CUDA_ARCH__)
    return sqrt(x);
#else
    return std::sqrt(x);
#endif
}

FULLMAG_PIEZO_HD inline double piezo_sin(double x) {
#if defined(__CUDA_ARCH__)
    return sin(x);
#else
    return std::sin(x);
#endif
}

FULLMAG_PIEZO_HD inline double piezo_cos(double x) {
#if defined(__CUDA_ARCH__)
    return cos(x);
#else
    return std::cos(x);
#endif
}

FULLMAG_PIEZO_HD inline int64_t piezo_llround(double x) {
#if defined(__CUDA_ARCH__)
    return static_cast<int64_t>(llround(x));
#else
    return static_cast<int64_t>(std::llround(x));
#endif
}

enum SlotKindCode : uint8_t {
    kSlotInterior = 0u,
    kSlotDirichlet = 1u,
    kSlotFloating = 2u,
    kSlotOpenCircuit = 3u,
};

FULLMAG_PIEZO_HD inline void unpack_eps_s_upper(
    const double u[6],
    double eps[3][3])
{
    eps[0][0] = u[0];
    eps[0][1] = u[1];
    eps[0][2] = u[2];
    eps[1][0] = u[1];
    eps[1][1] = u[3];
    eps[1][2] = u[4];
    eps[2][0] = u[2];
    eps[2][1] = u[4];
    eps[2][2] = u[5];
}

FULLMAG_PIEZO_HD inline bool is_spd_3x3(const double a[3][3]) {
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            if (!piezo_isfinite(a[i][j])) return false;
        }
    }
    const double d1 = a[0][0];
    const double d2 = a[0][0] * a[1][1] - a[0][1] * a[0][1];
    const double d3 = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[1][2])
                    - a[0][1] * (a[0][1] * a[2][2] - a[1][2] * a[0][2])
                    + a[0][2] * (a[0][1] * a[1][2] - a[1][1] * a[0][2]);
    return (d1 > 0.0) && (d2 > 0.0) && (d3 > 0.0) &&
           piezo_isfinite(d1) && piezo_isfinite(d2) && piezo_isfinite(d3);
}

FULLMAG_PIEZO_HD inline double eval_envelope(
    uint32_t env_kind,
    const double env_params[4],
    uint32_t env_interp_extrap,
    uint32_t table_offset,
    uint32_t table_count,
    const double *env_times,
    const double *env_values,
    double t_s)
{
    switch (env_kind) {
        case 0u:
            return 1.0;
        case 1u:
            return env_params[0];
        case 2u:
            return env_params[3] +
                   env_params[0] * piezo_sin(2.0 * kPi * env_params[1] * t_s + env_params[2]);
        case 3u:
            return (t_s >= env_params[1] && t_s <= env_params[2]) ? env_params[0] : 0.0;
        case 4u:
        case 6u: {
            if (table_count == 0u || env_times == nullptr || env_values == nullptr) return 0.0;
            const uint32_t interp_mode = env_interp_extrap & 0xFFFFu;
            const uint32_t extrap_mode = (env_interp_extrap >> 16u) & 0xFFFFu;
            const double t_first = env_times[table_offset];
            const double t_last = env_times[table_offset + table_count - 1u];
            if (t_s < t_first) {
                return (env_kind == 4u || extrap_mode == 1u) ? env_values[table_offset] : 0.0;
            }
            if (t_s > t_last) {
                return (env_kind == 4u || extrap_mode == 1u)
                    ? env_values[table_offset + table_count - 1u] : 0.0;
            }
            if (t_s == t_first) return env_values[table_offset];
            if (t_s == t_last) return env_values[table_offset + table_count - 1u];
            uint32_t lo = 0u;
            uint32_t hi = table_count - 1u;
            while (lo + 1u < hi) {
                const uint32_t mid = lo + ((hi - lo) >> 1u);
                if (env_times[table_offset + mid] <= t_s) lo = mid; else hi = mid;
            }
            if (env_kind == 6u && interp_mode == 1u) {
                return env_values[table_offset + lo];
            }
            const double dt = env_times[table_offset + hi] - env_times[table_offset + lo];
            const double denom = (dt > 1.0e-300) ? dt : 1.0e-300;
            const double frac = (t_s - env_times[table_offset + lo]) / denom;
            return env_values[table_offset + lo] +
                   frac * (env_values[table_offset + hi] - env_values[table_offset + lo]);
        }
        case 5u: {
            const double x = 2.0 * kPi * env_params[2] * (t_s - env_params[1]);
            const double s = (piezo_fabs(x) < 1.0e-12) ? 1.0 : (piezo_sin(x) / x);
            return env_params[3] + env_params[0] * s;
        }
        default:
            return 1.0;
    }
}

FULLMAG_PIEZO_HD inline double eval_electric_bc_voltage(
    const fullmag_fdm_electric_bc_desc_v1 &bc,
    const double *env_times,
    const double *env_values,
    double t_s)
{
    if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_DIRICHLET_POTENTIAL) {
        const double env = eval_envelope(
            bc.env_kind, bc.env_params, bc.env_interp_extrap,
            bc.env_table_offset, bc.env_table_count,
            env_times, env_values, t_s);
        return bc.voltage_v * env;
    }
    if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_IDT_VOLTAGE) {
        const double env = eval_envelope(
            bc.env_kind, bc.env_params, bc.env_interp_extrap,
            bc.env_table_offset, bc.env_table_count,
            env_times, env_values, t_s);
        const double carrier = piezo_cos(2.0 * kPi * bc.frequency_hz * t_s + bc.phase_rad);
        return bc.voltage_v * env * carrier;
    }
    return 0.0;
}

/*
 * Canonical IDT alternating-finger strip predicate (matches Rust piezo.rs & FEM).
 * pitch_m = spatial period Lambda; half_pitch = 0.5 * Lambda; n_fingers = 2 * finger_pairs.
 * Returns true when face center `pos` lies inside a metallized finger strip:
 *   out_weight = +/-0.5 (bipolar != 0) or +1.0 / 0.0 (bipolar == 0).
 */
FULLMAG_PIEZO_HD inline bool eval_idt_finger_weight(
    const double pos[3],
    int norm_axis,
    const double center_m[3],
    const double direction_unit[3],
    double pitch_m,
    uint32_t finger_pairs,
    double metallization_ratio,
    double aperture_m,
    uint32_t bipolar,
    double &out_weight)
{
    out_weight = 0.0;
    if (!(pitch_m > 0.0) || finger_pairs == 0u) return false;

    double d[3] = {direction_unit[0], direction_unit[1], direction_unit[2]};
    d[norm_axis] = 0.0;
    const double d_norm = piezo_sqrt(d[0] * d[0] + d[1] * d[1] + d[2] * d[2]);
    if (!(d_norm > 1.0e-30)) return false;
    const double dir[3] = {d[0] / d_norm, d[1] / d_norm, d[2] / d_norm};

    const double n_vec[3] = {
        (norm_axis == 0) ? 1.0 : 0.0,
        (norm_axis == 1) ? 1.0 : 0.0,
        (norm_axis == 2) ? 1.0 : 0.0,
    };
    const double trans[3] = {
        n_vec[1] * dir[2] - n_vec[2] * dir[1],
        n_vec[2] * dir[0] - n_vec[0] * dir[2],
        n_vec[0] * dir[1] - n_vec[1] * dir[0],
    };

    const double rel[3] = {
        pos[0] - center_m[0],
        pos[1] - center_m[1],
        pos[2] - center_m[2],
    };
    const double s_long = rel[0] * dir[0] + rel[1] * dir[1] + rel[2] * dir[2];
    const double s_trans = rel[0] * trans[0] + rel[1] * trans[1] + rel[2] * trans[2];
    if (aperture_m > 0.0 && piezo_fabs(s_trans) > 0.5 * aperture_m + 1.0e-12 * aperture_m) {
        return false;
    }

    const int64_t n_fingers = static_cast<int64_t>(2u * finger_pairs);
    const double half_pitch = 0.5 * pitch_m;
    double mr = metallization_ratio;
    if (mr < 1.0e-6) mr = 1.0e-6;
    if (mr > 1.0 - 1.0e-6) mr = 1.0 - 1.0e-6;
    const double half_finger_w = 0.5 * mr * half_pitch;
    const double shifted = s_long / half_pitch + 0.5 * static_cast<double>(n_fingers - 1);
    const int64_t k = piezo_llround(shifted);
    if (k < 0 || k >= n_fingers) return false;

    const double dist = piezo_fabs(shifted - static_cast<double>(k)) * half_pitch;
    if (dist <= half_finger_w + 1.0e-12 * half_pitch) {
        const bool even = ((k & 1) == 0);
        if (bipolar != 0u) {
            out_weight = even ? 0.5 : -0.5;
        } else {
            out_weight = even ? 1.0 : 0.0;
        }
        return true;
    }
    return false;
}

inline bool invert_small_spd_6(
    const double a[6][6],
    int m,
    double inv_out[6][6])
{
    double aug[6][12]{};
    for (int i = 0; i < m; ++i) {
        for (int j = 0; j < m; ++j) aug[i][j] = a[i][j];
        aug[i][m + i] = 1.0;
    }
    for (int col = 0; col < m; ++col) {
        int piv = col;
        double best = std::fabs(aug[col][col]);
        for (int r = col + 1; r < m; ++r) {
            const double v = std::fabs(aug[r][col]);
            if (v > best) {
                best = v;
                piv = r;
            }
        }
        if (!std::isfinite(best) || best <= 1.0e-300) return false;
        if (piv != col) {
            for (int k = 0; k < 2 * m; ++k) {
                const double tmp = aug[col][k];
                aug[col][k] = aug[piv][k];
                aug[piv][k] = tmp;
            }
        }
        const double inv_p = 1.0 / aug[col][col];
        for (int k = col; k < 2 * m; ++k) aug[col][k] *= inv_p;
        for (int r = 0; r < m; ++r) {
            if (r == col) continue;
            const double f = aug[r][col];
            if (f == 0.0) continue;
            for (int k = col; k < 2 * m; ++k) aug[r][k] -= f * aug[col][k];
        }
    }
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) inv_out[i][j] = 0.0;
    }
    for (int i = 0; i < m; ++i) {
        for (int j = 0; j < m; ++j) inv_out[i][j] = aug[i][m + j];
    }
    return true;
}

inline bool build_cell_piezo_schur(
    const double e_voigt[18],
    const double eps_s[3][3],
    const uint8_t slot_kind[6],
    uint8_t &k_count_out,
    uint8_t k_slots_out[6],
    uint8_t &oc_count_out,
    uint8_t oc_slots_out[6],
    double e6_out[6][6],
    double e_tilde_out[6][6],
    double p_tilde_out[6][6],
    double c_oc_out[6][6],
    double oc_from_k_out[6][6],
    double oc_from_eps_out[6][6])
{
    for (int s1 = 0; s1 < 6; ++s1) {
        const int a1 = s1 / 2;
        for (int s2 = 0; s2 < 6; ++s2) {
            const int a2 = s2 / 2;
            if (s1 == s2) e6_out[s1][s2] = 0.5 * eps_s[a1][a1];
            else if (a1 == a2) e6_out[s1][s2] = 0.0;
            else e6_out[s1][s2] = 0.25 * eps_s[a1][a2];
        }
    }
    double p6[6][6]{};
    for (int s = 0; s < 6; ++s) {
        const int a = s / 2;
        for (int i = 0; i < 6; ++i) {
            p6[s][i] = 0.5 * e_voigt[a * 6 + i];
        }
    }

    uint8_t kc = 0u, occ = 0u;
    for (uint8_t s = 0u; s < 6u; ++s) {
        k_slots_out[s] = 0u;
        oc_slots_out[s] = 0u;
    }
    for (uint8_t s = 0u; s < 6u; ++s) {
        if (slot_kind[s] == kSlotOpenCircuit) {
            oc_slots_out[occ++] = s;
        } else {
            k_slots_out[kc++] = s;
        }
    }
    k_count_out = kc;
    oc_count_out = occ;

    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            e_tilde_out[i][j] = 0.0;
            p_tilde_out[i][j] = 0.0;
            c_oc_out[i][j] = 0.0;
            oc_from_k_out[i][j] = 0.0;
            oc_from_eps_out[i][j] = 0.0;
        }
    }

    if (occ == 0u) {
        for (int i = 0; i < 6; ++i) {
            for (int j = 0; j < 6; ++j) {
                e_tilde_out[i][j] = e6_out[i][j];
                p_tilde_out[i][j] = p6[i][j];
            }
        }
        return true;
    }

    double e_oo[6][6]{};
    for (int a = 0; a < static_cast<int>(occ); ++a) {
        for (int b = 0; b < static_cast<int>(occ); ++b) {
            e_oo[a][b] = e6_out[oc_slots_out[a]][oc_slots_out[b]];
        }
    }
    double e_oo_inv[6][6]{};
    if (!invert_small_spd_6(e_oo, static_cast<int>(occ), e_oo_inv)) {
        return false;
    }

    for (int a = 0; a < static_cast<int>(occ); ++a) {
        for (int b = 0; b < static_cast<int>(kc); ++b) {
            const int sk = k_slots_out[b];
            double sum = 0.0;
            for (int r = 0; r < static_cast<int>(occ); ++r) {
                sum += e_oo_inv[a][r] * e6_out[oc_slots_out[r]][sk];
            }
            oc_from_k_out[a][b] = sum;
        }
        for (int i = 0; i < 6; ++i) {
            double sum = 0.0;
            for (int r = 0; r < static_cast<int>(occ); ++r) {
                sum += e_oo_inv[a][r] * p6[oc_slots_out[r]][i];
            }
            oc_from_eps_out[a][i] = sum;
        }
    }

    for (int a = 0; a < static_cast<int>(kc); ++a) {
        const int sa = k_slots_out[a];
        for (int b = 0; b < static_cast<int>(kc); ++b) {
            const int sb = k_slots_out[b];
            double corr = 0.0;
            for (int r = 0; r < static_cast<int>(occ); ++r) {
                corr += e6_out[sa][oc_slots_out[r]] * oc_from_k_out[r][b];
            }
            e_tilde_out[sa][sb] = e6_out[sa][sb] - corr;
        }
        for (int i = 0; i < 6; ++i) {
            double corr = 0.0;
            for (int r = 0; r < static_cast<int>(occ); ++r) {
                corr += e6_out[sa][oc_slots_out[r]] * oc_from_eps_out[r][i];
            }
            p_tilde_out[sa][i] = p6[sa][i] - corr;
        }
    }

    for (int a = 0; a < static_cast<int>(kc); ++a) {
        const int sa = k_slots_out[a];
        for (int b = a + 1; b < static_cast<int>(kc); ++b) {
            const int sb = k_slots_out[b];
            const double avg = 0.5 * (e_tilde_out[sa][sb] + e_tilde_out[sb][sa]);
            e_tilde_out[sa][sb] = avg;
            e_tilde_out[sb][sa] = avg;
        }
    }

    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            double sum = 0.0;
            for (int r = 0; r < static_cast<int>(occ); ++r) {
                sum += p6[oc_slots_out[r]][i] * oc_from_eps_out[r][j];
            }
            c_oc_out[i][j] = sum;
        }
    }
    return true;
}

FULLMAG_PIEZO_HD inline void reconstruct_cell_piezo_fields(
    const double e_voigt[18],
    const double eps_s[3][3],
    const double eps_v[6],
    uint8_t k_count,
    const uint8_t k_slots[6],
    uint8_t oc_count,
    const uint8_t oc_slots[6],
    const double e6[6][6],
    const double oc_from_k[6][6],
    const double oc_from_eps[6][6],
    const double g_k[6],
    double vc,
    double e_field_out[3],
    double d_field_out[3],
    double sigma_piezo_out[6],
    double &e_elec_cell_out,
    double &e_coup_cell_out)
{
    double g6[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    for (int a = 0; a < static_cast<int>(k_count); ++a) {
        g6[k_slots[a]] = g_k[a];
    }
    for (int a = 0; a < static_cast<int>(oc_count); ++a) {
        double go = 0.0;
        for (int i = 0; i < 6; ++i) go += oc_from_eps[a][i] * eps_v[i];
        for (int b = 0; b < static_cast<int>(k_count); ++b) go -= oc_from_k[a][b] * g_k[b];
        g6[oc_slots[a]] = go;
    }

    const double g_avg[3] = {
        0.5 * (g6[0] + g6[1]),
        0.5 * (g6[2] + g6[3]),
        0.5 * (g6[4] + g6[5]),
    };
    e_field_out[0] = -g_avg[0];
    e_field_out[1] = -g_avg[1];
    e_field_out[2] = -g_avg[2];

    double p_vec[3] = {0.0, 0.0, 0.0};
    for (int k = 0; k < 3; ++k) {
        double s = 0.0;
        for (int i = 0; i < 6; ++i) s += e_voigt[k * 6 + i] * eps_v[i];
        p_vec[k] = s;
    }
    for (int k = 0; k < 3; ++k) {
        d_field_out[k] = p_vec[k] +
                         eps_s[k][0] * e_field_out[0] +
                         eps_s[k][1] * e_field_out[1] +
                         eps_s[k][2] * e_field_out[2];
    }
    for (int i = 0; i < 6; ++i) {
        sigma_piezo_out[i] = e_voigt[0 * 6 + i] * g_avg[0] +
                             e_voigt[1 * 6 + i] * g_avg[1] +
                             e_voigt[2 * 6 + i] * g_avg[2];
    }

    double quad = 0.0;
    for (int s1 = 0; s1 < 6; ++s1) {
        const double g1 = g6[s1];
        if (g1 == 0.0) continue;
        double row_dot = 0.0;
        for (int s2 = 0; s2 < 6; ++s2) row_dot += e6[s1][s2] * g6[s2];
        quad += g1 * row_dot;
    }
    e_elec_cell_out = 0.5 * vc * quad;
    e_coup_cell_out = vc * (g_avg[0] * p_vec[0] + g_avg[1] * p_vec[1] + g_avg[2] * p_vec[2]);
}

} // namespace piezo_common
} // namespace fdm
} // namespace fullmag

#endif /* FULLMAG_FDM_CORE_PIEZO_COMMON_HPP */
