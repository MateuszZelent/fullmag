#pragma once

#include "fullmag_fdm.h"

#ifdef __CUDACC__
#define FULLMAG_MEL_HD __host__ __device__
#else
#define FULLMAG_MEL_HD
#endif

namespace fullmag::fdm::mel {

constexpr double vacuum_permeability = 1.2566370614359173e-6;
// Matches the mechanical magnetostriction law codes in the native descriptor.
enum { kMelNone = 0, kMelCubic = 1, kMelIsotropic = 2, kMelHexagonal = 3 };

inline const fullmag_fdm_elastodynamics_magnetic_ext_v2 *magnetic_extension(
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext)
{
    if (!ext || ext->struct_size != sizeof(fullmag_fdm_elastodynamics_magnetic_ext_v2)) return nullptr;
    return reinterpret_cast<const fullmag_fdm_elastodynamics_magnetic_ext_v2 *>(ext);
}

struct MagneticQuadrature {
    const uint32_t *offsets = nullptr;
    const fullmag_fdm_magnetic_sample_v1 *samples = nullptr;
    FULLMAG_MEL_HD uint64_t begin(uint64_t c) const { return offsets ? offsets[c] : c; }
    FULLMAG_MEL_HD uint64_t end(uint64_t c) const { return offsets ? offsets[c + 1] : c + 1; }
};

template <class Material>
FULLMAG_MEL_HD inline void symmetric_mel(
    const Material &mat,
    const double m_lab[3],
    const double e_voigt_lab[6],
    double &e_mel_out,
    double sig_lab_out[6],
    double de_dm_lab_out[3])
{
    e_mel_out = 0.0;
    for (int i = 0; i < 6; ++i) sig_lab_out[i] = 0.0;
    de_dm_lab_out[0] = de_dm_lab_out[1] = de_dm_lab_out[2] = 0.0;
    if (mat.mel_law_kind == kMelNone) return;

    const double m_c[3] = {
        mat.crystal_rot[0][0] * m_lab[0] + mat.crystal_rot[1][0] * m_lab[1] + mat.crystal_rot[2][0] * m_lab[2],
        mat.crystal_rot[0][1] * m_lab[0] + mat.crystal_rot[1][1] * m_lab[1] + mat.crystal_rot[2][1] * m_lab[2],
        mat.crystal_rot[0][2] * m_lab[0] + mat.crystal_rot[1][2] * m_lab[1] + mat.crystal_rot[2][2] * m_lab[2],
    };
    double e_c[6]{};
    for (int j = 0; j < 6; ++j) {
        double s = 0.0;
        for (int i = 0; i < 6; ++i) s += mat.bond_m_sigma[i][j] * e_voigt_lab[i];
        e_c[j] = s;
    }
    const double e11 = e_c[0], e22 = e_c[1], e33 = e_c[2];
    const double eps23 = 0.5 * e_c[3], eps13 = 0.5 * e_c[4], eps12 = 0.5 * e_c[5];
    const double m1 = m_c[0], m2 = m_c[1], m3 = m_c[2];
    constexpr double kThird = 1.0 / 3.0;

    double sig_c[6]{};
    double dm_c[3]{};
    if (mat.mel_law_kind == kMelCubic) {
        const double b1 = mat.b1, b2 = mat.b2;
        sig_c[0] = b1 * (m1 * m1 - kThird);
        sig_c[1] = b1 * (m2 * m2 - kThird);
        sig_c[2] = b1 * (m3 * m3 - kThird);
        sig_c[3] = b2 * m2 * m3;
        sig_c[4] = b2 * m1 * m3;
        sig_c[5] = b2 * m1 * m2;
        dm_c[0] = 2.0 * b1 * e11 * m1 + 2.0 * b2 * (eps12 * m2 + eps13 * m3);
        dm_c[1] = 2.0 * b1 * e22 * m2 + 2.0 * b2 * (eps12 * m1 + eps23 * m3);
        dm_c[2] = 2.0 * b1 * e33 * m3 + 2.0 * b2 * (eps13 * m1 + eps23 * m2);
    } else if (mat.mel_law_kind == kMelIsotropic) {
        const double b = mat.iso_b_pa;
        sig_c[0] = b * (m1 * m1 - kThird);
        sig_c[1] = b * (m2 * m2 - kThird);
        sig_c[2] = b * (m3 * m3 - kThird);
        sig_c[3] = b * m2 * m3;
        sig_c[4] = b * m1 * m3;
        sig_c[5] = b * m1 * m2;
        dm_c[0] = 2.0 * b * (e11 * m1 + eps12 * m2 + eps13 * m3);
        dm_c[1] = 2.0 * b * (e22 * m2 + eps12 * m1 + eps23 * m3);
        dm_c[2] = 2.0 * b * (e33 * m3 + eps13 * m1 + eps23 * m2);
    } else if (mat.mel_law_kind == kMelHexagonal) {
        const double b1 = mat.b1, b2 = mat.b2, b3 = mat.b3, b4 = mat.b4;
        sig_c[0] = b1 * (m1 * m1 - kThird) + b2 * (m3 * m3 - kThird);
        sig_c[1] = b1 * (m2 * m2 - kThird) + b2 * (m3 * m3 - kThird);
        sig_c[2] = b3 * (m3 * m3 - kThird);
        sig_c[3] = b4 * m2 * m3;
        sig_c[4] = b4 * m1 * m3;
        sig_c[5] = b1 * m1 * m2;
        dm_c[0] = 2.0 * b1 * (e11 * m1 + eps12 * m2) + 2.0 * b4 * eps13 * m3;
        dm_c[1] = 2.0 * b1 * (e22 * m2 + eps12 * m1) + 2.0 * b4 * eps23 * m3;
        dm_c[2] = 2.0 * b2 * (e11 + e22) * m3 + 2.0 * b3 * e33 * m3
                  + 2.0 * b4 * (eps13 * m1 + eps23 * m2);
    }

    e_mel_out = sig_c[0] * e_c[0] + sig_c[1] * e_c[1] + sig_c[2] * e_c[2]
              + sig_c[3] * e_c[3] + sig_c[4] * e_c[4] + sig_c[5] * e_c[5];

    for (int i = 0; i < 6; ++i) {
        double s = 0.0;
        for (int j = 0; j < 6; ++j) s += mat.bond_m_sigma[i][j] * sig_c[j];
        sig_lab_out[i] = s;
    }
    for (int i = 0; i < 3; ++i) {
        de_dm_lab_out[i] = mat.crystal_rot[i][0] * dm_c[0]
                         + mat.crystal_rot[i][1] * dm_c[1]
                         + mat.crystal_rot[i][2] * dm_c[2];
    }
}

template <class Anisotropy>
FULLMAG_MEL_HD inline void rotational_mel(
    const Anisotropy &mat,
    const double m_lab[3],
    const double omega_vec[3],
    double &e_rot_out,
    double sig_rot_out[3],
    double de_dm_out[3])
{
    /* Exact Melcher-Bonsall O(omega^2) rotational coupling matching
     * `staggered_grid.rs::eval_melcher_rotational_o2` (`03:257-290`, `0700:171-188`).
     * Stress `sig_rot_out` is strictly affine in `omega_vec` so `sig_rot(w) - sig_rot(0) = K_rot(m) w`! */
    e_rot_out = 0.0;
    sig_rot_out[0] = sig_rot_out[1] = sig_rot_out[2] = 0.0;
    de_dm_out[0] = de_dm_out[1] = de_dm_out[2] = 0.0;
    if (mat.ku1 == 0.0 && mat.kc1 == 0.0) return;

    const double wyz = omega_vec[0];
    const double wxz = omega_vec[1];
    const double wxy = omega_vec[2];

    auto mul_w = [&](const double v[3], double out[3]) {
        out[0] =  wxy * v[1] + wxz * v[2];
        out[1] = -wxy * v[0] + wyz * v[2];
        out[2] = -wxz * v[0] - wyz * v[1];
    };

    /* 1. Uniaxial K_u1 exact O(omega^2) expansion */
    if (mat.ku1 != 0.0) {
        const double ku = mat.ku1;
        const double nu[3] = {mat.u_axis[0], mat.u_axis[1], mat.u_axis[2]};
        const double d0 = m_lab[0] * nu[0] + m_lab[1] * nu[1] + m_lab[2] * nu[2];
        double v1[3]{}, v2[3]{}, wm[3]{};
        mul_w(nu, v1);
        mul_w(v1, v2);
        mul_w(m_lab, wm);
        const double s1 = m_lab[0] * v1[0] + m_lab[1] * v1[1] + m_lab[2] * v1[2];
        const double s2 = m_lab[0] * v2[0] + m_lab[1] * v2[1] + m_lab[2] * v2[2];

        e_rot_out += -2.0 * ku * d0 * s1 - ku * (s1 * s1 + d0 * s2);
        for (int a = 0; a < 3; ++a) {
            de_dm_out[a] += -2.0 * ku * (nu[a] * s1 + d0 * v1[a])
                            - ku * (2.0 * s1 * v1[a] + nu[a] * s2 + d0 * v2[a]);
        }
        constexpr int kPairs[3][2] = {{1, 2}, {0, 2}, {0, 1}};
        for (int idx = 0; idx < 3; ++idx) {
            const int a = kPairs[idx][0];
            const int b = kPairs[idx][1];
            sig_rot_out[idx] +=
                -ku * (d0 + s1) * (m_lab[a] * nu[b] - m_lab[b] * nu[a])
                - 0.5 * ku * d0 * (m_lab[a] * v1[b] - m_lab[b] * v1[a] - wm[a] * nu[b] + wm[b] * nu[a]);
        }
    }

    /* 2. Cubic K_c1 exact O(omega^2) expansion */
    if (mat.kc1 != 0.0) {
        const double kc = mat.kc1;
        /* Columns of R are mat.c1, mat.c2, mat.c3 (matching `cubic_rot` in staggered_grid.rs!) */
        const double r[3][3] = {
            {mat.c1[0], mat.c2[0], mat.c3[0]},
            {mat.c1[1], mat.c2[1], mat.c3[1]},
            {mat.c1[2], mat.c2[2], mat.c3[2]},
        };
        const double mc[3] = {
            r[0][0] * m_lab[0] + r[1][0] * m_lab[1] + r[2][0] * m_lab[2],
            r[0][1] * m_lab[0] + r[1][1] * m_lab[1] + r[2][1] * m_lab[2],
            r[0][2] * m_lab[0] + r[1][2] * m_lab[1] + r[2][2] * m_lab[2],
        };
        const double w_mat[3][3] = {
            {0.0, wxy, wxz},
            {-wxy, 0.0, wyz},
            {-wxz, -wyz, 0.0},
        };
        double wr[3][3]{}, wc[3][3]{};
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                wr[i][j] = w_mat[i][0] * r[0][j] + w_mat[i][1] * r[1][j] + w_mat[i][2] * r[2][j];
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                wc[i][j] = r[0][i] * wr[0][j] + r[1][i] * wr[1][j] + r[2][i] * wr[2][j];

        const double wc_yz = 0.5 * (wc[1][2] - wc[2][1]);
        const double wc_xz = 0.5 * (wc[0][2] - wc[2][0]);
        const double wc_xy = 0.5 * (wc[0][1] - wc[1][0]);
        auto mul_wc = [&](const double v[3], double out[3]) {
            out[0] =  wc_xy * v[1] + wc_xz * v[2];
            out[1] = -wc_xy * v[0] + wc_yz * v[2];
            out[2] = -wc_xz * v[0] - wc_yz * v[1];
        };

        const double m1 = mc[0], m2 = mc[1], m3 = mc[2];
        const double g[3] = {
            2.0 * kc * m1 * (m2 * m2 + m3 * m3),
            2.0 * kc * m2 * (m1 * m1 + m3 * m3),
            2.0 * kc * m3 * (m1 * m1 + m2 * m2),
        };
        const double h[3][3] = {
            {2.0 * kc * (m2 * m2 + m3 * m3), 4.0 * kc * m1 * m2, 4.0 * kc * m1 * m3},
            {4.0 * kc * m1 * m2, 2.0 * kc * (m1 * m1 + m3 * m3), 4.0 * kc * m2 * m3},
            {4.0 * kc * m1 * m3, 4.0 * kc * m2 * m3, 2.0 * kc * (m1 * m1 + m2 * m2)},
        };
        double a_vec[3]{}, b_vec[3]{}, wg[3]{}, w2g[3]{}, ha[3]{}, hb[3]{}, wha[3]{};
        mul_wc(mc, a_vec);
        mul_wc(a_vec, b_vec);
        for (int i = 0; i < 3; ++i) {
            ha[i] = h[i][0] * a_vec[0] + h[i][1] * a_vec[1] + h[i][2] * a_vec[2];
            hb[i] = h[i][0] * b_vec[0] + h[i][1] * b_vec[1] + h[i][2] * b_vec[2];
        }
        mul_wc(g, wg);
        mul_wc(wg, w2g);
        mul_wc(ha, wha);

        e_rot_out += -(g[0] * a_vec[0] + g[1] * a_vec[1] + g[2] * a_vec[2])
                     + 0.5 * (g[0] * b_vec[0] + g[1] * b_vec[1] + g[2] * b_vec[2])
                     + 0.5 * (a_vec[0] * ha[0] + a_vec[1] * ha[1] + a_vec[2] * ha[2]);

        double de_dmc[3]{};
        for (int k = 0; k < 3; ++k) {
            double sum_a2_other = 0.0, sum_ma_other = 0.0;
            for (int i = 0; i < 3; ++i) {
                if (i != k) {
                    sum_a2_other += a_vec[i] * a_vec[i];
                    sum_ma_other += mc[i] * a_vec[i];
                }
            }
            const double d_quad_h = 2.0 * kc * (mc[k] * sum_a2_other + 2.0 * a_vec[k] * sum_ma_other);
            de_dmc[k] = -ha[k] + wg[k] + 0.5 * hb[k] + 0.5 * w2g[k] - wha[k] + d_quad_h;
        }
        for (int i = 0; i < 3; ++i) {
            de_dm_out[i] += r[i][0] * de_dmc[0] + r[i][1] * de_dmc[1] + r[i][2] * de_dmc[2];
        }

        const double p[3] = {
            -g[0] + ha[0] - 0.5 * wg[0],
            -g[1] + ha[1] - 0.5 * wg[1],
            -g[2] + ha[2] - 0.5 * wg[2],
        };
        double sc_mat[3][3]{};
        constexpr int kPairs[3][2] = {{1, 2}, {0, 2}, {0, 1}};
        for (int idx = 0; idx < 3; ++idx) {
            const int a = kPairs[idx][0];
            const int b = kPairs[idx][1];
            const double val = 0.5 * (p[a] * mc[b] - p[b] * mc[a] + 0.5 * (g[a] * a_vec[b] - g[b] * a_vec[a]));
            sc_mat[a][b] = val;
            sc_mat[b][a] = -val;
        }
        double sr[3][3]{}, s_lab[3][3]{};
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                sr[i][j] = sc_mat[i][0] * r[j][0] + sc_mat[i][1] * r[j][1] + sc_mat[i][2] * r[j][2];
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                s_lab[i][j] = r[i][0] * sr[0][j] + r[i][1] * sr[1][j] + r[i][2] * sr[2][j];
        sig_rot_out[0] += 0.5 * (s_lab[1][2] - s_lab[2][1]);
        sig_rot_out[1] += 0.5 * (s_lab[0][2] - s_lab[2][0]);
        sig_rot_out[2] += 0.5 * (s_lab[0][1] - s_lab[1][0]);
    }
}


struct MagneticCellResult {
    double energy = 0.0;
    double stress[6]{};
    double rotation_stress[3]{};
};

template <class Material>
FULLMAG_MEL_HD inline void magnetic_cell_stress(
    const Material &mat, MagneticQuadrature q, uint64_t c, const double *spins, double out[6])
{
    for (int j = 0; j < 6; ++j) out[j] = 0.0;
    if (!spins || !mat.is_magnetic) return;
    const double zero[6]{};
    for (uint64_t k = q.begin(c); k < q.end(c); ++k) {
        const auto *sample = q.samples ? q.samples + k : nullptr;
        if ((sample ? sample->ms : mat.ms) <= 0.0) continue;
        const double w = sample ? sample->cell_weight : 1.0;
        double e, stress[6], dm[3];
        symmetric_mel(mat, spins + 3*k, zero, e, stress, dm);
        for (int j = 0; j < 6; ++j) out[j] += w * stress[j];
    }
}

template <class Material>
FULLMAG_MEL_HD inline void magnetic_cell_rotation(
    const Material &mat, MagneticQuadrature q, uint64_t c, const double *spins,
    const double omega[3], double out[3])
{
    for (int j = 0; j < 3; ++j) out[j] = 0.0;
    if (!spins || !mat.is_magnetic || !mat.include_rotation) return;
    for (uint64_t k = q.begin(c); k < q.end(c); ++k) {
        const auto *sample = q.samples ? q.samples + k : nullptr;
        if ((sample ? sample->ms : mat.ms) <= 0.0) continue;
        double e, stress[3], dm[3];
        if (sample) rotational_mel(*sample, spins + 3*k, omega, e, stress, dm);
        else rotational_mel(mat, spins + 3*k, omega, e, stress, dm);
        const double w = sample ? sample->cell_weight : 1.0;
        for (int j = 0; j < 3; ++j) out[j] += w * stress[j];
    }
}

template <class Material>
FULLMAG_MEL_HD inline MagneticCellResult evaluate_magnetic_cell(
    const Material &mat, MagneticQuadrature q, uint64_t c, const double *spins,
    const double strain[6], const double omega[3], double *sample_field, double *sample_density = nullptr)
{
    MagneticCellResult total{};
    for (uint64_t k = q.begin(c); k < q.end(c); ++k) {
        const auto *sample = q.samples ? q.samples + k : nullptr;
        const double ms = sample ? sample->ms : mat.ms;
        double *field = sample_field ? sample_field + 3*k : nullptr;
        if (field) for (int j = 0; j < 3; ++j) field[j] = 0.0;
        if (sample_density) sample_density[k] = 0.0;
        if (!spins || !mat.is_magnetic || ms <= 0.0) continue;
        const double *m = spins + 3*k;
        const double w = sample ? sample->cell_weight : 1.0;
        double es, sig[6], ds[3];
        symmetric_mel(mat, m, strain, es, sig, ds);
        double er = 0.0, sr[3]{}, dr[3]{};
        if (mat.include_rotation) {
            if (sample) rotational_mel(*sample, m, omega, er, sr, dr);
            else rotational_mel(mat, m, omega, er, sr, dr);
        }
        if (sample_density) sample_density[k] = es + er;
        total.energy += w * (es + er);
        for (int j = 0; j < 6; ++j) total.stress[j] += w * sig[j];
        for (int j = 0; j < 3; ++j) {
            total.rotation_stress[j] += w * sr[j];
            // The magnetic transpose multiplies H by overlap/native volume.
            if (field) field[j] = -(ds[j] + dr[j]) / (vacuum_permeability * ms);
        }
    }
    return total;
}

} // namespace fullmag::fdm::mel

#undef FULLMAG_MEL_HD
