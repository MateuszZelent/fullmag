/*
 * FEM elastic material, Bond congruence rotation, traceless v2 magnetoelastic
 * constitutive laws, and Melcher O(omega^2) rotational coupling implementation.
 */

#include "core/fem_elastic_material_bond.hpp"

#include <algorithm>
#include <cmath>
#include <limits>

namespace fullmag::fem {
namespace {

constexpr double kOneThird = 1.0 / 3.0;

inline Vec3 mat3_vec(const Mat3 &a, const Vec3 &v) noexcept {
    return {
        a[0][0] * v[0] + a[0][1] * v[1] + a[0][2] * v[2],
        a[1][0] * v[0] + a[1][1] * v[1] + a[1][2] * v[2],
        a[2][0] * v[0] + a[2][1] * v[1] + a[2][2] * v[2],
    };
}

inline Vec3 mat3_t_vec(const Mat3 &a, const Vec3 &v) noexcept {
    return {
        a[0][0] * v[0] + a[1][0] * v[1] + a[2][0] * v[2],
        a[0][1] * v[0] + a[1][1] * v[1] + a[2][1] * v[2],
        a[0][2] * v[0] + a[1][2] * v[1] + a[2][2] * v[2],
    };
}

inline Vec6 mat6_vec(const Mat6 &a, const Vec6 &v) noexcept {
    Vec6 out{};
    for (int i = 0; i < 6; ++i) {
        double sum = 0.0;
        for (int j = 0; j < 6; ++j) {
            sum += a[i][j] * v[j];
        }
        out[i] = sum;
    }
    return out;
}

inline Vec6 mat6_t_vec(const Mat6 &a, const Vec6 &v) noexcept {
    Vec6 out{};
    for (int i = 0; i < 6; ++i) {
        double sum = 0.0;
        for (int j = 0; j < 6; ++j) {
            sum += a[j][i] * v[j];
        }
        out[i] = sum;
    }
    return out;
}

inline double dot3(const Vec3 &a, const Vec3 &b) noexcept {
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

inline Vec3 cross3(const Vec3 &a, const Vec3 &b) noexcept {
    return {
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    };
}

inline double dot6(const Vec6 &a, const Vec6 &b) noexcept {
    double sum = 0.0;
    for (int i = 0; i < 6; ++i) {
        sum += a[i] * b[i];
    }
    return sum;
}

// Diagonalize A / scale and return the physical scale of the eigenvalues.
double symmetric_eigen_6x6(const Mat6 &a_in, std::array<double, 6> &evals, Mat6 &evecs) {
    double scale = 0.0;
    for (const auto &row : a_in) for (double v : row) scale = std::max(scale, std::abs(v));
    Mat6 a = a_in;
    if (scale > 0) for (auto &row : a) for (double &v : row) v /= scale;
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            evecs[i][j] = (i == j) ? 1.0 : 0.0;
        }
    }
    for (int sweep = 0; sweep < 64; ++sweep) {
        double max_off = 0.0;
        int p = 0;
        int q = 1;
        for (int i = 0; i < 6; ++i) {
            for (int j = i + 1; j < 6; ++j) {
                const double val = std::abs(a[i][j]);
                if (val > max_off) {
                    max_off = val;
                    p = i;
                    q = j;
                }
            }
        }
        if (max_off <= 1e-15 * std::max(1.0, std::abs(a[p][p]) + std::abs(a[q][q]))) {
            break;
        }
        const double diff = a[q][q] - a[p][p];
        double t = 0.0;
        if (std::abs(a[p][q]) < 1e-30 * std::abs(diff)) {
            t = a[p][q] / diff;
        } else {
            const double phi = diff / (2.0 * a[p][q]);
            t = 1.0 / (std::abs(phi) + std::sqrt(phi * phi + 1.0));
            if (phi < 0.0) {
                t = -t;
            }
        }
        const double c = 1.0 / std::sqrt(1.0 + t * t);
        const double s = t * c;
        const double tau = s / (1.0 + c);
        const double h = t * a[p][q];
        a[p][p] -= h;
        a[q][q] += h;
        a[p][q] = 0.0;
        a[q][p] = 0.0;
        for (int r = 0; r < 6; ++r) {
            if (r == p || r == q) {
                continue;
            }
            const double arp = a[r][p];
            const double arq = a[r][q];
            a[r][p] = arp - s * (arq + tau * arp);
            a[p][r] = a[r][p];
            a[r][q] = arq + s * (arp - tau * arq);
            a[q][r] = a[r][q];
        }
        for (int r = 0; r < 6; ++r) {
            const double vrp = evecs[r][p];
            const double vrq = evecs[r][q];
            evecs[r][p] = vrp - s * (vrq + tau * vrp);
            evecs[r][q] = vrq + s * (vrp - tau * vrq);
        }
    }
    for (int i = 0; i < 6; ++i) {
        evals[i] = a[i][i];
    }
    return scale;
}

// Evaluate magnetocrystalline anisotropy energy density e_ani(m), gradient g = d(e_ani)/dm,
// and Hessian H = d^2(e_ani)/(dm dm) in the lab frame.
void evaluate_anisotropy_derivatives(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab,
    Vec3 &grad_lab,
    Mat3 &hess_lab) noexcept
{
    grad_lab = {0.0, 0.0, 0.0};
    hess_lab = {};

    // Uniaxial anisotropy: e_u = Ku1 * (1 - s^2) + Ku2 * (1 - s^2)^2, s = m . e_u
    if (mat.ku1_j_m3 != 0.0 || mat.ku2_j_m3 != 0.0) {
        const Vec3 &eu = mat.easy_axis_lab;
        const double s = dot3(m_lab, eu);
        const double one_m_s2 = 1.0 - s * s;
        // de/ds = -2*Ku1*s - 4*Ku2*s*(1 - s^2)
        const double de_ds = -2.0 * mat.ku1_j_m3 * s - 4.0 * mat.ku2_j_m3 * s * one_m_s2;
        // d^2e/ds^2 = -2*Ku1 - 4*Ku2*(1 - 3*s^2)
        const double d2e_ds2 = -2.0 * mat.ku1_j_m3 - 4.0 * mat.ku2_j_m3 * (1.0 - 3.0 * s * s);
        for (int i = 0; i < 3; ++i) {
            grad_lab[i] += de_ds * eu[i];
            for (int j = 0; j < 3; ++j) {
                hess_lab[i][j] += d2e_ds2 * eu[i] * eu[j];
            }
        }
    }

    // Cubic anisotropy: e_c = Kc1 * (mc0^2 mc1^2 + mc1^2 mc2^2 + mc2^2 mc0^2), mc = R^T * m
    if (mat.kc1_j_m3 != 0.0) {
        const Vec3 mc = mat3_t_vec(mat.crystal_rotation, m_lab);
        const double x2 = mc[0] * mc[0];
        const double y2 = mc[1] * mc[1];
        const double z2 = mc[2] * mc[2];
        const Vec3 gc{
            2.0 * mat.kc1_j_m3 * mc[0] * (y2 + z2),
            2.0 * mat.kc1_j_m3 * mc[1] * (z2 + x2),
            2.0 * mat.kc1_j_m3 * mc[2] * (x2 + y2),
        };
        Mat3 hc{};
        hc[0][0] = 2.0 * mat.kc1_j_m3 * (y2 + z2);
        hc[1][1] = 2.0 * mat.kc1_j_m3 * (z2 + x2);
        hc[2][2] = 2.0 * mat.kc1_j_m3 * (x2 + y2);
        hc[0][1] = hc[1][0] = 4.0 * mat.kc1_j_m3 * mc[0] * mc[1];
        hc[1][2] = hc[2][1] = 4.0 * mat.kc1_j_m3 * mc[1] * mc[2];
        hc[0][2] = hc[2][0] = 4.0 * mat.kc1_j_m3 * mc[0] * mc[2];

        const Vec3 gl = mat3_vec(mat.crystal_rotation, gc);
        for (int i = 0; i < 3; ++i) {
            grad_lab[i] += gl[i];
        }
        // H_lab += R * H_c * R^T
        Mat3 tmp{};
        for (int i = 0; i < 3; ++i) {
            for (int j = 0; j < 3; ++j) {
                double s = 0.0;
                for (int k = 0; k < 3; ++k) {
                    s += mat.crystal_rotation[i][k] * hc[k][j];
                }
                tmp[i][j] = s;
            }
        }
        for (int i = 0; i < 3; ++i) {
            for (int j = 0; j < 3; ++j) {
                double s = 0.0;
                for (int k = 0; k < 3; ++k) {
                    s += tmp[i][k] * mat.crystal_rotation[j][k];
                }
                hess_lab[i][j] += s;
            }
        }
    }
}

// Third derivative contraction: d/dm_p [ 0.5 * g_i * d2m_i + 0.5 * d1m_i * H_ik * d1m_k ]
// where d1m = -omega * m = theta x m (Wait: omega*m = -theta x m => -omega*m = +theta x m!
// Let's keep exact omega_ij = -eps_ijk theta_k so (-omega*m)_i = -omega_ij m_j = (theta x m)_i,
// and (0.5 * omega^2 * m)_i = 0.5 * omega_ik omega_kj m_j = 0.5 * (theta x (theta x m))_i!).
// We evaluate e_rot(m, theta) = g(m) . d1m + 0.5 * g(m) . d2m + 0.5 * d1m . H(m) . d1m
// and its EXACT analytical derivative d(e_rot)/dm_p (including third derivative of cubic/Ku2!).
void evaluate_anisotropy_third_deriv_contracted(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab,
    const Vec3 &v_lab,
    Vec3 &out_d_vhv_dm) noexcept
{
    // Computes d/dm_p ( 0.5 * v^T H(m) v ) = 0.5 * (dH_ij/dm_p) v_i v_j.
    out_d_vhv_dm = {0.0, 0.0, 0.0};

    if (mat.ku2_j_m3 != 0.0) {
        const Vec3 &eu = mat.easy_axis_lab;
        const double s = dot3(m_lab, eu);
        const double ve = dot3(v_lab, eu);
        // d^3e/ds^3 = 24 * Ku2 * s
        const double coeff = 0.5 * 24.0 * mat.ku2_j_m3 * s * ve * ve;
        for (int p = 0; p < 3; ++p) {
            out_d_vhv_dm[p] += coeff * eu[p];
        }
    }

    if (mat.kc1_j_m3 != 0.0) {
        const Vec3 mc = mat3_t_vec(mat.crystal_rotation, m_lab);
        const Vec3 vc = mat3_t_vec(mat.crystal_rotation, v_lab);
        // 0.5 * vc^T H_c(mc) vc = Kc1 * [ vc0^2*(mc1^2+mc2^2) + vc1^2*(mc2^2+mc0^2) + vc2^2*(mc0^2+mc1^2)
        //                                 + 4*vc0*vc1*mc0*mc1 + 4*vc1*vc2*mc1*mc2 + 4*vc0*vc2*mc0*mc2 ]
        const Vec3 gc_3{
            2.0 * mat.kc1_j_m3 * (mc[0] * (vc[1] * vc[1] + vc[2] * vc[2]) +
                                  2.0 * vc[0] * (vc[1] * mc[1] + vc[2] * mc[2])),
            2.0 * mat.kc1_j_m3 * (mc[1] * (vc[2] * vc[2] + vc[0] * vc[0]) +
                                  2.0 * vc[1] * (vc[2] * mc[2] + vc[0] * mc[0])),
            2.0 * mat.kc1_j_m3 * (mc[2] * (vc[0] * vc[0] + vc[1] * vc[1]) +
                                  2.0 * vc[2] * (vc[0] * mc[0] + vc[1] * mc[1])),
        };
        const Vec3 gl_3 = mat3_vec(mat.crystal_rotation, gc_3);
        for (int p = 0; p < 3; ++p) {
            out_d_vhv_dm[p] += gl_3[p];
        }
    }
}

} // namespace

Mat6 compute_bond_m_sigma(const Mat3 &r) {
    Mat6 m{};
    // Rows 0..2: normal stresses (xx, yy, zz)
    for (int i = 0; i < 3; ++i) {
        m[i][0] = r[i][0] * r[i][0];
        m[i][1] = r[i][1] * r[i][1];
        m[i][2] = r[i][2] * r[i][2];
        m[i][3] = 2.0 * r[i][1] * r[i][2];
        m[i][4] = 2.0 * r[i][0] * r[i][2];
        m[i][5] = 2.0 * r[i][0] * r[i][1];
    }
    // Rows 3..5: shear stresses (yz, xz, xy)
    constexpr int shear_pairs[3][2] = {{1, 2}, {0, 2}, {0, 1}};
    for (int s = 0; s < 3; ++s) {
        const int a = shear_pairs[s][0];
        const int b = shear_pairs[s][1];
        const int row = 3 + s;
        m[row][0] = r[a][0] * r[b][0];
        m[row][1] = r[a][1] * r[b][1];
        m[row][2] = r[a][2] * r[b][2];
        m[row][3] = r[a][1] * r[b][2] + r[a][2] * r[b][1];
        m[row][4] = r[a][0] * r[b][2] + r[a][2] * r[b][0];
        m[row][5] = r[a][0] * r[b][1] + r[a][1] * r[b][0];
    }
    return m;
}

Mat6 rotate_voigt_tensor_to_lab(const Mat6 &t_cryst, const Mat6 &m_sigma) {
    Mat6 tmp{};
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            double s = 0.0;
            for (int k = 0; k < 6; ++k) {
                s += m_sigma[i][k] * t_cryst[k][j];
            }
            tmp[i][j] = s;
        }
    }
    Mat6 out{};
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            double s = 0.0;
            for (int k = 0; k < 6; ++k) {
                s += tmp[i][k] * m_sigma[j][k];
            }
            out[i][j] = s;
        }
    }
    // Enforce exact floating-point symmetry.
    for (int i = 0; i < 6; ++i) {
        for (int j = i + 1; j < 6; ++j) {
            const double sym = 0.5 * (out[i][j] + out[j][i]);
            out[i][j] = sym;
            out[j][i] = sym;
        }
    }
    return out;
}

Mat6 make_isotropic_voigt(double young_modulus_pa, double poisson_ratio) {
    const double mu = young_modulus_pa / (2.0 * (1.0 + poisson_ratio));
    const double lambda =
        young_modulus_pa * poisson_ratio / ((1.0 + poisson_ratio) * (1.0 - 2.0 * poisson_ratio));
    return make_cubic_voigt(lambda + 2.0 * mu, lambda, mu);
}

Mat6 make_cubic_voigt(double c11_pa, double c12_pa, double c44_pa) {
    Mat6 c{};
    c[0][0] = c[1][1] = c[2][2] = c11_pa;
    c[0][1] = c[1][0] = c[0][2] = c[2][0] = c[1][2] = c[2][1] = c12_pa;
    c[3][3] = c[4][4] = c[5][5] = c44_pa;
    return c;
}

void compute_effective_isotropic_params(
    const Mat6 &c_lab,
    double density_kg_m3,
    double &lambda_eff_pa,
    double &mu_eff_pa,
    double &nu_eff,
    double &c_l_m_s,
    double &c_t_m_s)
{
    // Exact Voigt isotropic projection:
    // K_V = (1/9) * [ (C11+C22+C33) + 2*(C12+C23+C13) ]
    // mu_V = (1/15) * [ (C11+C22+C33) - (C12+C23+C13) + 3*(C44+C55+C66) ]
    const double a = c_lab[0][0] + c_lab[1][1] + c_lab[2][2];
    const double b = c_lab[0][1] + c_lab[1][2] + c_lab[0][2];
    const double d = c_lab[3][3] + c_lab[4][4] + c_lab[5][5];
    const double bulk_v = (a + 2.0 * b) / 9.0;
    const double mu_v = (a - b + 3.0 * d) / 15.0;
    mu_eff_pa = std::max(mu_v, 0.0);
    lambda_eff_pa = bulk_v - (2.0 / 3.0) * mu_eff_pa;
    const double denom = 3.0 * bulk_v + mu_eff_pa;
    nu_eff = (denom > 0.0) ? ((3.0 * bulk_v - 2.0 * mu_eff_pa) / (2.0 * denom)) : 0.0;
    if (density_kg_m3 > 0.0) {
        c_l_m_s = std::sqrt(std::max(0.0, (lambda_eff_pa + 2.0 * mu_eff_pa) / density_kg_m3));
        c_t_m_s = std::sqrt(std::max(0.0, mu_eff_pa / density_kg_m3));
    } else {
        c_l_m_s = 0.0;
        c_t_m_s = 0.0;
    }
}

bool import_elastic_region_material(
    const fullmag_fem_elastic_region_desc_v1 &desc,
    bool is_ferromagnet,
    double default_ms_a_m,
    double default_ku1_j_m3,
    double default_ku2_j_m3,
    const Vec3 &default_easy_axis_lab,
    double default_kc1_j_m3,
    ElasticRegionMaterial &out,
    std::string &error)
{
    error.clear();
    if (desc.cell_marker == 0u) {
        error = "FEM elastic region cell_marker must be non-zero (0 is reserved for air)";
        return false;
    }
    if (!std::isfinite(desc.density_kg_per_m3) || !(desc.density_kg_per_m3 > 0.0)) {
        error = "FEM elastic region density_kg_per_m3 must be finite and positive";
        return false;
    }
    if (!std::isfinite(desc.eta_mass_per_s) || desc.eta_mass_per_s < 0.0) {
        error = "FEM elastic region eta_mass_per_s must be finite and non-negative";
        return false;
    }

    ElasticRegionMaterial mat{};
    mat.element_marker = desc.cell_marker;
    mat.is_ferromagnet = is_ferromagnet;
    mat.include_lattice_rotation = (desc.include_lattice_rotation != 0u);
    mat.density_kg_m3 = desc.density_kg_per_m3;
    mat.eta_m_per_s = desc.eta_mass_per_s;
    mat.rayleigh_beta_s = 0.0;

    // Unpack upper-triangular 21-entry Voigt stiffness C_lab and Kelvin-Voigt viscosity eta_lab.
    double max_eta = 0.0;
    int idx21 = 0;
    for (int i = 0; i < 6; ++i) {
        for (int j = i; j < 6; ++j, ++idx21) {
            const double cij = desc.c_voigt_upper_pa[idx21];
            const double eij = desc.eta_kv_voigt_upper_pa_s[idx21];
            if (!std::isfinite(cij) || !std::isfinite(eij)) {
                error = "FEM elastic region stiffness/viscosity contains non-finite entry";
                return false;
            }
            mat.c_lab[i][j] = mat.c_lab[j][i] = cij;
            mat.eta_lab[i][j] = mat.eta_lab[j][i] = eij;
            max_eta = std::max(max_eta, std::abs(eij));
        }
    }
    std::array<double, 6> c_evals{};
    Mat6 c_evecs{};
    symmetric_eigen_6x6(mat.c_lab, c_evals, c_evecs);
    double c_min = c_evals[0];
    for (int i = 1; i < 6; ++i) {
        c_min = std::min(c_min, c_evals[i]);
    }
    if (!(c_min > 0.0)) {
        error = "FEM elastic region c_voigt_upper_pa must be strictly positive definite";
        return false;
    }

    mat.has_kelvin_voigt = (max_eta > 0.0);
    if (mat.has_kelvin_voigt) {
        std::array<double, 6> e_evals{};
        Mat6 e_evecs{};
        symmetric_eigen_6x6(mat.eta_lab, e_evals, e_evecs);
        double e_min = e_evals[0];
        for (int i = 1; i < 6; ++i) {
            e_min = std::min(e_min, e_evals[i]);
        }
        if (e_min < -1e-12) {
            error = "FEM elastic region Kelvin-Voigt viscosity must be positive semi-definite";
            return false;
        }
    }

    // Crystal rotation R (default identity if all zeros).
    double r_norm_sq = 0.0;
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            const double rij = desc.crystal_rotation_row_major[i * 3 + j];
            if (!std::isfinite(rij)) {
                error = "FEM elastic region crystal_rotation_row_major contains non-finite entry";
                return false;
            }
            mat.crystal_rotation[i][j] = rij;
            r_norm_sq += rij * rij;
        }
    }
    if (r_norm_sq < 1e-12) {
        mat.crystal_rotation = {{{1.0, 0.0, 0.0}, {0.0, 1.0, 0.0}, {0.0, 0.0, 1.0}}};
    } else {
        // Validate strict SO(3) orthogonality (R^T R = I) and det(R) = +1.
        double max_orth_err = 0.0;
        for (int i = 0; i < 3; ++i) {
            for (int j = 0; j < 3; ++j) {
                double s = 0.0;
                for (int k = 0; k < 3; ++k) {
                    s += mat.crystal_rotation[k][i] * mat.crystal_rotation[k][j];
                }
                const double target = (i == j) ? 1.0 : 0.0;
                max_orth_err = std::max(max_orth_err, std::abs(s - target));
            }
        }
        const auto &r = mat.crystal_rotation;
        const double det_r =
            r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1]) -
            r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0]) +
            r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0]);
        if (max_orth_err > 1e-10 || std::abs(det_r - 1.0) > 1e-10) {
            error =
                "FEM elastic region crystal_rotation_row_major must be a proper SO(3) rotation "
                "(R^T R = I, det(R) = +1 within 1e-10)";
            return false;
        }
    }
    mat.bond_m_sigma = compute_bond_m_sigma(mat.crystal_rotation);

    compute_effective_isotropic_params(
        mat.c_lab,
        mat.density_kg_m3,
        mat.lambda_eff_pa,
        mat.mu_eff_pa,
        mat.nu_eff,
        mat.c_l_m_s,
        mat.c_t_m_s);

    mat.b1_j_m3 = desc.b_mel_constants_pa[0];
    mat.b2_j_m3 = desc.b_mel_constants_pa[1];
    mat.b3_j_m3 = desc.b_mel_constants_pa[2];
    mat.b4_j_m3 = desc.b_mel_constants_pa[3];
    if (!std::isfinite(mat.b1_j_m3) || !std::isfinite(mat.b2_j_m3) ||
        !std::isfinite(mat.b3_j_m3) || !std::isfinite(mat.b4_j_m3)) {
        error = "FEM elastic region b_mel_constants_pa must be finite";
        return false;
    }
    const bool any_b = (mat.b1_j_m3 != 0.0 || mat.b2_j_m3 != 0.0 ||
                        mat.b3_j_m3 != 0.0 || mat.b4_j_m3 != 0.0);
    if (!mat.is_ferromagnet || !any_b) {
        mat.mel_kind = MagnetostrictionKind::None;
    } else if (desc.symmetry_class == 2u) {
        mat.mel_kind = MagnetostrictionKind::Hexagonal;
    } else if (desc.symmetry_class == 0u && mat.b2_j_m3 == mat.b1_j_m3) {
        mat.mel_kind = MagnetostrictionKind::Isotropic;
    } else {
        mat.mel_kind = MagnetostrictionKind::Cubic;
    }

    mat.ms_a_m = mat.is_ferromagnet ? default_ms_a_m : 0.0;
    mat.ku1_j_m3 = mat.is_ferromagnet ? default_ku1_j_m3 : 0.0;
    mat.ku2_j_m3 = mat.is_ferromagnet ? default_ku2_j_m3 : 0.0;
    const double ea_norm = std::sqrt(dot3(default_easy_axis_lab, default_easy_axis_lab));
    mat.easy_axis_lab = (ea_norm > 1e-12)
        ? Vec3{default_easy_axis_lab[0] / ea_norm,
               default_easy_axis_lab[1] / ea_norm,
               default_easy_axis_lab[2] / ea_norm}
        : Vec3{0.0, 0.0, 1.0};
    mat.kc1_j_m3 = mat.is_ferromagnet ? default_kc1_j_m3 : 0.0;

    out = mat;
    return true;
}

Vec6 evaluate_symmetric_mel_stress_lab(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab)
{
    if (!mat.is_ferromagnet || mat.mel_kind == MagnetostrictionKind::None) {
        return {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    }

    // Rotate magnetization into crystal frame: m' = R^T m.
    const Vec3 mc = mat3_t_vec(mat.crystal_rotation, m_lab);
    Vec6 sig_cryst{};

    if (mat.mel_kind == MagnetostrictionKind::Cubic ||
        mat.mel_kind == MagnetostrictionKind::Isotropic) {
        const double b1 = mat.b1_j_m3;
        const double b2 = (mat.mel_kind == MagnetostrictionKind::Isotropic)
            ? mat.b1_j_m3
            : mat.b2_j_m3;
        // e_mel^sym = B1 * sum_i (m_i^2 - 1/3) eps_ii + B2 * (m_y m_z gamma_yz + m_x m_z gamma_xz + m_x m_y gamma_xy)
        sig_cryst[0] = b1 * (mc[0] * mc[0] - kOneThird);
        sig_cryst[1] = b1 * (mc[1] * mc[1] - kOneThird);
        sig_cryst[2] = b1 * (mc[2] * mc[2] - kOneThird);
        sig_cryst[3] = b2 * (mc[1] * mc[2]);
        sig_cryst[4] = b2 * (mc[0] * mc[2]);
        sig_cryst[5] = b2 * (mc[0] * mc[1]);
    } else if (mat.mel_kind == MagnetostrictionKind::Hexagonal) {
        // docs/physics/0700 §2.3:
        // e_mel^hex = B1*(eps_11 m1^2 + gamma_12 m1 m2 + eps_22 m2^2 - 1/3*(eps_11 + eps_22))
        //           + B2*(eps_11 + eps_22)*(m3^2 - 1/3)
        //           + B3*eps_33*(m3^2 - 1/3)
        //           + B4*(gamma_13 m1 m3 + gamma_23 m2 m3)
        const double m3_dev = mc[2] * mc[2] - kOneThird;
        sig_cryst[0] = mat.b1_j_m3 * (mc[0] * mc[0] - kOneThird) + mat.b2_j_m3 * m3_dev;
        sig_cryst[1] = mat.b1_j_m3 * (mc[1] * mc[1] - kOneThird) + mat.b2_j_m3 * m3_dev;
        sig_cryst[2] = mat.b3_j_m3 * m3_dev;
        sig_cryst[3] = mat.b4_j_m3 * (mc[1] * mc[2]);
        sig_cryst[4] = mat.b4_j_m3 * (mc[0] * mc[2]);
        sig_cryst[5] = mat.b1_j_m3 * (mc[0] * mc[1]);
    }

    // Rotate crystal stress to lab frame via stress Bond matrix: sigma_V^lab = M_sigma * sigma_V^cryst.
    return mat6_vec(mat.bond_m_sigma, sig_cryst);
}

void evaluate_symmetric_mel_energy_and_neg_dm(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab,
    const Vec6 &eps_voigt_lab,
    double &out_energy_j_m3,
    Vec3 &out_neg_de_dm)
{
    out_energy_j_m3 = 0.0;
    out_neg_de_dm = {0.0, 0.0, 0.0};
    if (!mat.is_ferromagnet || mat.mel_kind == MagnetostrictionKind::None) {
        return;
    }

    // eps_V^cryst = M_sigma^T * eps_V^lab (exact Voigt dual isometry!).
    const Vec6 ec = mat6_t_vec(mat.bond_m_sigma, eps_voigt_lab);
    const Vec3 mc = mat3_t_vec(mat.crystal_rotation, m_lab);

    Vec3 de_dmc{0.0, 0.0, 0.0};
    if (mat.mel_kind == MagnetostrictionKind::Cubic ||
        mat.mel_kind == MagnetostrictionKind::Isotropic) {
        const double b1 = mat.b1_j_m3;
        const double b2 = (mat.mel_kind == MagnetostrictionKind::Isotropic)
            ? mat.b1_j_m3
            : mat.b2_j_m3;
        out_energy_j_m3 =
            b1 * ((mc[0] * mc[0] - kOneThird) * ec[0] +
                  (mc[1] * mc[1] - kOneThird) * ec[1] +
                  (mc[2] * mc[2] - kOneThird) * ec[2]) +
            b2 * (mc[1] * mc[2] * ec[3] +
                  mc[0] * mc[2] * ec[4] +
                  mc[0] * mc[1] * ec[5]);
        de_dmc[0] = 2.0 * b1 * mc[0] * ec[0] + b2 * (mc[2] * ec[4] + mc[1] * ec[5]);
        de_dmc[1] = 2.0 * b1 * mc[1] * ec[1] + b2 * (mc[2] * ec[3] + mc[0] * ec[5]);
        de_dmc[2] = 2.0 * b1 * mc[2] * ec[2] + b2 * (mc[1] * ec[3] + mc[0] * ec[4]);
    } else if (mat.mel_kind == MagnetostrictionKind::Hexagonal) {
        const double m3_dev = mc[2] * mc[2] - kOneThird;
        out_energy_j_m3 =
            mat.b1_j_m3 * ((mc[0] * mc[0] - kOneThird) * ec[0] +
                           (mc[1] * mc[1] - kOneThird) * ec[1] +
                           mc[0] * mc[1] * ec[5]) +
            mat.b2_j_m3 * (ec[0] + ec[1]) * m3_dev +
            mat.b3_j_m3 * ec[2] * m3_dev +
            mat.b4_j_m3 * (mc[1] * mc[2] * ec[3] + mc[0] * mc[2] * ec[4]);
        de_dmc[0] = 2.0 * mat.b1_j_m3 * mc[0] * ec[0] +
                    mat.b1_j_m3 * mc[1] * ec[5] +
                    mat.b4_j_m3 * mc[2] * ec[4];
        de_dmc[1] = 2.0 * mat.b1_j_m3 * mc[1] * ec[1] +
                    mat.b1_j_m3 * mc[0] * ec[5] +
                    mat.b4_j_m3 * mc[2] * ec[3];
        de_dmc[2] = 2.0 * mat.b2_j_m3 * mc[2] * (ec[0] + ec[1]) +
                    2.0 * mat.b3_j_m3 * mc[2] * ec[2] +
                    mat.b4_j_m3 * (mc[1] * ec[3] + mc[0] * ec[4]);
    }

    // Chain rule: de/dm_lab = R * de/dm_cryst.
    const Vec3 de_dml = mat3_vec(mat.crystal_rotation, de_dmc);
    out_neg_de_dm = {-de_dml[0], -de_dml[1], -de_dml[2]};
}

bool invert_symmetric_6x6(const Mat6 &a, Mat6 &inv_a) {
    double aug[6][12];
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            aug[i][j] = a[i][j];
            aug[i][6 + j] = (i == j) ? 1.0 : 0.0;
        }
    }
    for (int col = 0; col < 6; ++col) {
        int pivot = col;
        double max_abs = std::abs(aug[col][col]);
        for (int r = col + 1; r < 6; ++r) {
            const double val = std::abs(aug[r][col]);
            if (val > max_abs) {
                max_abs = val;
                pivot = r;
            }
        }
        if (!std::isfinite(max_abs) || max_abs <= 1e-30) {
            return false;
        }
        if (pivot != col) {
            for (int c = 0; c < 12; ++c) {
                std::swap(aug[col][c], aug[pivot][c]);
            }
        }
        const double inv_piv = 1.0 / aug[col][col];
        for (int c = col; c < 12; ++c) {
            aug[col][c] *= inv_piv;
        }
        for (int r = 0; r < 6; ++r) {
            if (r == col) {
                continue;
            }
            const double factor = aug[r][col];
            if (factor == 0.0) {
                continue;
            }
            for (int c = col; c < 12; ++c) {
                aug[r][c] -= factor * aug[col][c];
            }
        }
    }
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            if (!std::isfinite(aug[i][6 + j])) {
                return false;
            }
            inv_a[i][j] = aug[i][6 + j];
        }
    }
    for (int i = 0; i < 6; ++i) {
        for (int j = i + 1; j < 6; ++j) {
            const double sym = 0.5 * (inv_a[i][j] + inv_a[j][i]);
            inv_a[i][j] = inv_a[j][i] = sym;
        }
    }
    return true;
}

bool compute_stress_free_eigenstrain_lab(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab,
    Vec6 &out_eps_mag_voigt_lab)
{
    Mat6 c_inv{};
    if (!invert_symmetric_6x6(mat.c_lab, c_inv)) {
        return false;
    }
    const Vec6 sig = evaluate_symmetric_mel_stress_lab(mat, m_lab);
    const Vec6 neg_sig{-sig[0], -sig[1], -sig[2], -sig[3], -sig[4], -sig[5]};
    out_eps_mag_voigt_lab = mat6_vec(c_inv, neg_sig);
    return true;
}

bool compute_psd_sqrt_6x6(const Mat6 &eta_lab, Mat6 &out_l) {
    out_l = {};
    for (const auto &row : eta_lab)
        for (double value : row) if (!std::isfinite(value)) return false;
    std::array<double, 6> evals{};
    Mat6 evecs{};
    const double scale = symmetric_eigen_6x6(eta_lab, evals, evecs);
    const double root_scale = std::sqrt(scale);
    for (int k = 0; k < 6; ++k) {
        if (evals[k] < -1e-12) {
            return false;
        }
        const double root = root_scale * std::sqrt(std::max(0.0, evals[k]));
        for (int i = 0; i < 6; ++i) {
            out_l[i][k] = evecs[i][k] * root;
        }
    }
    return true;
}

MelcherRotationalPointEval evaluate_melcher_rotational_coupling(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab,
    const Vec3 &theta_lab)
{
    MelcherRotationalPointEval out{};
    if (!mat.is_ferromagnet || !mat.include_lattice_rotation) {
        return out;
    }
    if (mat.ku1_j_m3 == 0.0 && mat.ku2_j_m3 == 0.0 && mat.kc1_j_m3 == 0.0) {
        return out;
    }

    // Objectivity under lattice rotation R_lat = exp(omega):
    // m_lat = R_lat^T m = m - omega*m + 0.5 * omega^2 * m + O(omega^3),
    // where omega_ij = -eps_ijk theta_k, so:
    //   d1m = -omega * m = theta x m,
    //   d2m = omega^2 * m = theta x (theta x m).
    // Taylor expansion of e_ani(m_lat) to O(theta^2):
    //   e_rot^(1) = g(m) . (theta x m) = (m x g(m)) . theta,
    //   e_rot^(2) = 0.5 * g(m) . (theta x (theta x m)) + 0.5 * (theta x m)^T H(m) (theta x m)
    //             = 0.5 * theta^T K_rot_theta(m) theta.
    Vec3 g{};
    Mat3 h{};
    evaluate_anisotropy_derivatives(mat, m_lab, g, h);

    // Build exact 3x3 symmetric K_rot_theta(m):
    // Let [m]_x v = m x v, so theta x m = -[m]_x theta = M_skew * theta where M_skew = -[m]_x.
    // Note: M_skew^T = +[m]_x.
    // Term A: g . (theta x (theta x m)) = (g . theta)(m . theta) - (g . m)(theta . theta)
    //   => symmetric Hessian A_ab = 0.5*(g_a m_b + g_b m_a) - (g . m) delta_ab.
    // Term B: (theta x m)^T H (theta x m) = theta^T (M_skew^T H M_skew) theta.
    const double g_dot_m = dot3(g, m_lab);
    // M_skew * e_b = e_b x m
    Vec3 cols[3] = {
        cross3({1.0, 0.0, 0.0}, m_lab),
        cross3({0.0, 1.0, 0.0}, m_lab),
        cross3({0.0, 0.0, 1.0}, m_lab),
    };
    for (int a = 0; a < 3; ++a) {
        const Vec3 h_col_a = mat3_vec(h, cols[a]);
        for (int b = 0; b < 3; ++b) {
            const double term_a =
                0.5 * (g[a] * m_lab[b] + g[b] * m_lab[a]) - ((a == b) ? g_dot_m : 0.0);
            const double term_b = dot3(cols[b], h_col_a);
            out.k_rot_theta[a][b] = term_a + term_b;
        }
    }
    for (int a = 0; a < 3; ++a) {
        for (int b = a + 1; b < 3; ++b) {
            const double sym = 0.5 * (out.k_rot_theta[a][b] + out.k_rot_theta[b][a]);
            out.k_rot_theta[a][b] = out.k_rot_theta[b][a] = sym;
        }
    }

    // Torque vector tau_rot = d(e_rot)/d(theta) = (g x m) + K_rot_theta * theta,
    // because m_lat = (I - omega + 0.5*omega^2) m with omega_ij = -eps_ijk theta_k
    // gives -omega*m = m x theta, so e_rot^(1) = g . (m x theta) = (g x m) . theta.
    const Vec3 k_theta = mat3_vec(out.k_rot_theta, theta_lab);
    const Vec3 g_cross_m = cross3(g, m_lab);
    const Vec3 tau_rot_exact{
        g_cross_m[0] + k_theta[0],
        g_cross_m[1] + k_theta[1],
        g_cross_m[2] + k_theta[2],
    };

    out.energy_density_j_m3 =
        dot3(g_cross_m, theta_lab) + 0.5 * dot3(theta_lab, k_theta);

    // sigma_rot_ij = d(e_rot)/d(du_i/dx_j) = -0.5 * eps_ijk * tau_rot_exact_k
    out.sigma_rot = {{
        {0.0, -0.5 * tau_rot_exact[2], +0.5 * tau_rot_exact[1]},
        {+0.5 * tau_rot_exact[2], 0.0, -0.5 * tau_rot_exact[0]},
        {-0.5 * tau_rot_exact[1], +0.5 * tau_rot_exact[0], 0.0},
    }};

    // Exact analytical derivative d(e_rot)/dm_p for discrete variational adjoint H_mel^rot:
    // e_rot(m, theta) = g(m) . d1m + 0.5 * g(m) . d2m + 0.5 * d1m^T H(m) d1m,
    // where d1m = m x theta = -omega * m, d2m = theta x (theta x m) = omega^2 * m.
    // Differentiating w.r.t. m_p:
    //   1) d/dm_p [ g(m) . d1m ] = (H * d1m)_p + (theta x g)_p
    //      (since d(d1m)/dm_p = e_p x theta, g . (e_p x theta) = (theta x g)_p)
    //   2) d/dm_p [ 0.5 * g(m) . d2m ] = 0.5 * (H * d2m)_p + 0.5 * (theta x (theta x g))_p
    //      (since omega^2 is symmetric: g . (omega^2 e_p) = (omega^2 g)_p = (theta x (theta x g))_p)
    //   3) d/dm_p [ 0.5 * d1m^T H(m) d1m ] = (theta x (H * d1m))_p + 0.5 * (dH_ij/dm_p) d1m_i d1m_j
    //      (since (H d1m) . (e_p x theta) = (theta x (H d1m))_p)
    const Vec3 d1m = cross3(m_lab, theta_lab);
    const Vec3 d2m = cross3(theta_lab, cross3(theta_lab, m_lab));
    const Vec3 h_d1m = mat3_vec(h, d1m);
    const Vec3 h_d2m = mat3_vec(h, d2m);
    const Vec3 theta_x_g = cross3(theta_lab, g);
    const Vec3 theta_x_theta_x_g = cross3(theta_lab, theta_x_g);
    const Vec3 theta_x_hd1m = cross3(theta_lab, h_d1m);
    Vec3 d3_term{};
    evaluate_anisotropy_third_deriv_contracted(mat, m_lab, d1m, d3_term);

    for (int p = 0; p < 3; ++p) {
        const double de_dm_p =
            h_d1m[p] + theta_x_g[p] +
            0.5 * h_d2m[p] + 0.5 * theta_x_theta_x_g[p] +
            theta_x_hd1m[p] + d3_term[p];
        out.neg_de_rot_dm[p] = -de_dm_p;
    }
    return out;
}

} // namespace fullmag::fem
