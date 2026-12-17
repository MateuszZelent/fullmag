/*
 * floquet_dispersion_1d.cpp — Task 14 Congruently-Scaled FDM Spectral Solvers:
 *   1. Exact Virieux Staggered 1D-in-z Multilayer Floquet-Bloch Eigensolver
 *      (CPU: oneMKL LAPACK zgeev via Fullmag::MklGnuThread; GPU: cusolverDnXgeev).
 *   2. Exact 3D Virieux Harmonic Balance Driven Frequency-Response Solver
 *      (CPU: oneMKL PARDISO mtype=13; GPU: cuDSS CUDSS_C_64F with NPIVOTS==0).
 *   3. Physics certification probes (`pma_goldstone_and_demag_{cpu,gpu}`,
 *      `yig_anticrossing_{cpu,gpu}`).
 *
 * Conventions (`02` §6, `03` §3.4, `04` §3.4.5):
 *   - Time dependence: exp(+i * omega * t), Im(omega) = +Gamma >= 0 (damping).
 *   - Spatial Bloch phase: exp(-i * k . dr), d_hat_a = -(2i/dx_a) sin(k_a dx_a / 2),
 *     mu_hat_a = cos(k_a dx_a / 2).
 *   - Gyromagnetic ratio: gamma0 in m/(A*s) (default 2.211e5), c_k = mu0 * Ms_k * V_c / gamma0.
 */

#include "floquet_dispersion_1d.hpp"
#include "fullmag_coupled_susceptibility.hpp"
#include "harmonic_tensor_fields.hpp"
#include "elastodynamics_cpu.hpp"
#include "../../core/piezo_common.hpp"

#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
#include <mkl_lapack.h>
#endif

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
#include <omp.h>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdint>
#include <cstring>
#include <iomanip>
#include <limits>
#include <map>
#include <numeric>
#include <sstream>
#include <string>
#include <utility>
#include <vector>

namespace fullmag {
namespace fdm {
namespace spectral {

using cpu::CpuElasticMaterial;
using cpu::CpuHpcWorkspace;
using cpu::MklPardisoElasticSolver;
using cpu::kEdgeAir;
using cpu::kEdgeCornerBothDirichlet;
using cpu::kEdgeCornerBothFree;
using cpu::kEdgeDirichletP;
using cpu::kEdgeDirichletQ;
using cpu::kEdgeGhostP;
using cpu::kEdgeGhostQ;
using cpu::kEdgeInterior;
using cpu::kEdgeXy;
using cpu::kEdgeXz;
using cpu::kEdgeYz;
using cpu::kMelCubic;
using cpu::kMelHexagonal;
using cpu::kMelIsotropic;
using cpu::kMelNone;
using cpu::kMu0;
using cpu::kPi;

namespace {

static constexpr double kTwoPi = 2.0 * kPi;
static constexpr double kEpsMinResidual = 1.0e-300;
static constexpr double kDefaultGamma0 = 2.211e5;

static constexpr uint32_t kBcFree = 0u;
static constexpr uint32_t kBcClamped = 1u;
static constexpr uint32_t kBcRoller = 2u;
static constexpr uint32_t kBcLk = 7u;

static constexpr uint32_t kTargetLowest = 0u;
static constexpr uint32_t kTargetNearest = 1u;
static constexpr uint32_t kTargetWindow = 2u;

/* ============================================================================
 * 1. Linear Algebra & Tangent-Frame Helpers
 * ============================================================================ */

inline void cross3(const double a[3], const double b[3], double out[3]) {
    out[0] = a[1] * b[2] - a[2] * b[1];
    out[1] = a[2] * b[0] - a[0] * b[2];
    out[2] = a[0] * b[1] - a[1] * b[0];
}

inline double dot3(const double a[3], const double b[3]) {
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

inline void normalize3(double v[3]) {
    const double n = std::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
    if (n > 1.0e-30) {
        v[0] /= n;
        v[1] /= n;
        v[2] /= n;
    }
}

/* Right-handed orthonormal frame (e1, e2, m0) with e1 x e2 = m0 */
void build_tangent_basis(const double m0_in[3], double e1[3], double e2[3], double m0[3]) {
    m0[0] = m0_in[0];
    m0[1] = m0_in[1];
    m0[2] = m0_in[2];
    normalize3(m0);
    if (std::sqrt(dot3(m0, m0)) < 0.5) {
        m0[0] = 0.0; m0[1] = 0.0; m0[2] = 1.0;
    }
    /* Choose reference axis well-separated from m0 */
    double ref[3] = {1.0, 0.0, 0.0};
    if (std::fabs(m0[0]) > 0.9) {
        ref[0] = 0.0; ref[1] = 1.0; ref[2] = 0.0;
    }
    /* Make e1 perpendicular to m0, then e2 = m0 x e1 so e1 x e2 = m0!
     * Check: m0 = (0,0,1), ref = (1,0,0) -> e1 = (1,0,0), e2 = m0 x e1 = (0,1,0) -> e1 x e2 = (0,0,1) = m0! */
    const double proj = dot3(ref, m0);
    e1[0] = ref[0] - proj * m0[0];
    e1[1] = ref[1] - proj * m0[1];
    e1[2] = ref[2] - proj * m0[2];
    normalize3(e1);
    cross3(m0, e1, e2);
    normalize3(e2);
}

/* Bond stress matrix M_sigma (lab <- crystal) matching cpu_hpc_workspace.cpp:
 * sig_lab = M_sigma * sig_cryst;  eps_cryst = M_sigma^T * eps_lab (engineering shear Voigt [xx,yy,zz,2yz,2xz,2xy]). */
void build_bond_m_sigma(const double r[9], double m_sig[6][6]) {
    const double R[3][3] = {
        {r[0], r[1], r[2]},
        {r[3], r[4], r[5]},
        {r[6], r[7], r[8]},
    };
    static constexpr int p[6] = {0, 1, 2, 1, 0, 0};
    static constexpr int q[6] = {0, 1, 2, 2, 2, 1};
    for (int I = 0; I < 6; ++I) {
        for (int J = 0; J < 6; ++J) {
            if (J < 3) {
                m_sig[I][J] = R[p[I]][p[J]] * R[q[I]][q[J]];
            } else {
                m_sig[I][J] = R[p[I]][p[J]] * R[q[I]][q[J]] + R[p[I]][q[J]] * R[q[I]][p[J]];
            }
        }
    }
}

/* Dense complex matrix stored column-major for LAPACK/cuSOLVER */
struct DenseCMat {
    int rows = 0;
    int cols = 0;
    std::vector<Complex> data;

    DenseCMat() = default;
    DenseCMat(int r, int c) : rows(r), cols(c), data(static_cast<size_t>(r) * static_cast<size_t>(c), Complex(0.0, 0.0)) {}

    inline Complex &operator()(int r, int c) {
        return data[static_cast<size_t>(c) * static_cast<size_t>(rows) + static_cast<size_t>(r)];
    }
    inline const Complex &operator()(int r, int c) const {
        return data[static_cast<size_t>(c) * static_cast<size_t>(rows) + static_cast<size_t>(r)];
    }
    inline void add(int r, int c, Complex v) {
        if (r >= 0 && r < rows && c >= 0 && c < cols) {
            (*this)(r, c) += v;
        }
    }
    double frob_norm() const {
        double s = 0.0;
        for (const auto &v : data) s += std::norm(v);
        return std::sqrt(s);
    }
};

std::vector<Complex> matvec(const DenseCMat &A, const std::vector<Complex> &x) {
    std::vector<Complex> y(static_cast<size_t>(A.rows), Complex(0.0, 0.0));
    for (int c = 0; c < A.cols; ++c) {
        const Complex xc = x[static_cast<size_t>(c)];
        if (xc == Complex(0.0, 0.0)) continue;
        for (int r = 0; r < A.rows; ++r) {
            y[static_cast<size_t>(r)] += A(r, c) * xc;
        }
    }
    return y;
}

double vec_l2(const std::vector<Complex> &v) {
    double s = 0.0;
    for (const auto &c : v) s += std::norm(c);
    return std::sqrt(s);
}

Complex quad_form(const DenseCMat &A, const std::vector<Complex> &x) {
    const auto ax = matvec(A, x);
    Complex s(0.0, 0.0);
    for (size_t i = 0; i < x.size(); ++i) s += std::conj(x[i]) * ax[i];
    return s;
}

/* Small dense complex linear solve A * X = B (Gaussian elimination with partial pivoting) */
bool solve_small_complex_system(DenseCMat A, DenseCMat &B) {
    const int n = A.rows;
    const int nrhs = B.cols;
    for (int col = 0; col < n; ++col) {
        int piv = col;
        double best = std::abs(A(col, col));
        for (int r = col + 1; r < n; ++r) {
            const double v = std::abs(A(r, col));
            if (v > best) {
                best = v;
                piv = r;
            }
        }
        if (best <= 1.0e-300) return false;
        if (piv != col) {
            for (int k = col; k < n; ++k) std::swap(A(col, k), A(piv, k));
            for (int k = 0; k < nrhs; ++k) std::swap(B(col, k), B(piv, k));
        }
        const Complex inv_p = Complex(1.0, 0.0) / A(col, col);
        for (int r = col + 1; r < n; ++r) {
            const Complex f = A(r, col) * inv_p;
            if (f == Complex(0.0, 0.0)) continue;
            for (int k = col + 1; k < n; ++k) A(r, k) -= f * A(col, k);
            for (int k = 0; k < nrhs; ++k) B(r, k) -= f * B(col, k);
        }
    }
    for (int i = n - 1; i >= 0; --i) {
        const Complex inv_d = Complex(1.0, 0.0) / A(i, i);
        for (int rhs = 0; rhs < nrhs; ++rhs) {
            Complex s = B(i, rhs);
            for (int j = i + 1; j < n; ++j) s -= A(i, j) * B(j, rhs);
            B(i, rhs) = s * inv_d;
        }
    }
    return true;
}

/* ============================================================================
 * 2. Exact Anisotropy, Magnetoelastic, & Melcher Rotational Derivatives
 * ============================================================================ */

struct AnisotropyGradHess {
    double g[3]{};       /* df_anis / dm_i (J/m^3) */
    double H[3][3]{};    /* d^2 f_anis / (dm_i dm_j) (J/m^3) */
};

void eval_anisotropy_grad_hess(
    bool has_uniaxial, double ku1, double ku2, const double u_axis_in[3],
    bool has_cubic, double kc1, double kc2, double kc3,
    const double c1_in[3], const double c2_in[3], const double c3_in[3],
    bool stress_free_ref, double delta_kc1_ms, const double crystal_rot[9],
    const double m[3],
    AnisotropyGradHess &out)
{
    out = AnisotropyGradHess{};

    /* 1. Uniaxial (canonical FullMag fields.rs:54,117):
     *    f_u(m) = -Ku1 * s^2 - Ku2 * s^4,  s = m . u
     *    df/ds = -2 Ku1 s - 4 Ku2 s^3
     *    d^2f/ds^2 = -2 Ku1 - 12 Ku2 s^2 */
    if (has_uniaxial && (ku1 != 0.0 || ku2 != 0.0)) {
        double u[3] = {u_axis_in[0], u_axis_in[1], u_axis_in[2]};
        normalize3(u);
        const double s = dot3(m, u);
        const double s2 = s * s;
        const double df_ds = -2.0 * ku1 * s - 4.0 * ku2 * s2 * s;
        const double d2f_ds2 = -2.0 * ku1 - 12.0 * ku2 * s2;
        for (int i = 0; i < 3; ++i) {
            out.g[i] += df_ds * u[i];
            for (int j = 0; j < 3; ++j) {
                out.H[i][j] += d2f_ds2 * u[i] * u[j];
            }
        }
    }

    auto add_cubic_term = [&](double k1, double k2, double k3,
                              const double a1[3], const double a2[3], const double a3[3]) {
        if (k1 == 0.0 && k2 == 0.0 && k3 == 0.0) return;
        const double ax[3][3] = {
            {a1[0], a1[1], a1[2]},
            {a2[0], a2[1], a2[2]},
            {a3[0], a3[1], a3[2]},
        };
        const double c[3] = {dot3(m, ax[0]), dot3(m, ax[1]), dot3(m, ax[2])};
        const double c2v[3] = {c[0] * c[0], c[1] * c[1], c[2] * c[2]};
        double gc[3]{};
        double hc[3][3]{};
        if (k1 != 0.0) {
            gc[0] += 2.0 * k1 * c[0] * (c2v[1] + c2v[2]);
            gc[1] += 2.0 * k1 * c[1] * (c2v[0] + c2v[2]);
            gc[2] += 2.0 * k1 * c[2] * (c2v[0] + c2v[1]);
            hc[0][0] += 2.0 * k1 * (c2v[1] + c2v[2]);
            hc[1][1] += 2.0 * k1 * (c2v[0] + c2v[2]);
            hc[2][2] += 2.0 * k1 * (c2v[0] + c2v[1]);
            hc[0][1] += 4.0 * k1 * c[0] * c[1]; hc[1][0] += 4.0 * k1 * c[0] * c[1];
            hc[0][2] += 4.0 * k1 * c[0] * c[2]; hc[2][0] += 4.0 * k1 * c[0] * c[2];
            hc[1][2] += 4.0 * k1 * c[1] * c[2]; hc[2][1] += 4.0 * k1 * c[1] * c[2];
        }
        if (k2 != 0.0) {
            gc[0] += 2.0 * k2 * c[0] * c2v[1] * c2v[2];
            gc[1] += 2.0 * k2 * c[1] * c2v[0] * c2v[2];
            gc[2] += 2.0 * k2 * c[2] * c2v[0] * c2v[1];
            hc[0][0] += 2.0 * k2 * c2v[1] * c2v[2];
            hc[1][1] += 2.0 * k2 * c2v[0] * c2v[2];
            hc[2][2] += 2.0 * k2 * c2v[0] * c2v[1];
            hc[0][1] += 4.0 * k2 * c[0] * c[1] * c2v[2]; hc[1][0] += 4.0 * k2 * c[0] * c[1] * c2v[2];
            hc[0][2] += 4.0 * k2 * c[0] * c[2] * c2v[1]; hc[2][0] += 4.0 * k2 * c[0] * c[2] * c2v[1];
            hc[1][2] += 4.0 * k2 * c[1] * c[2] * c2v[0]; hc[2][1] += 4.0 * k2 * c[1] * c[2] * c2v[0];
        }
        if (k3 != 0.0) {
            /* Canonical FullMag fields.rs:63-64,142:
             *   sigma = c0^2 c1^2 + c1^2 c2^2 + c2^2 c0^2
             *   f_c3 = Kc3 * sigma^2
             *   df_c3/dc_a = 2 * Kc3 * sigma * g_sig[a]
             *   d^2f_c3/(dc_a dc_b) = 2 * Kc3 * (g_sig[a] * g_sig[b] + sigma * H_sig[a][b]) */
            const double sigma = c2v[0] * c2v[1] + c2v[1] * c2v[2] + c2v[2] * c2v[0];
            const double g_sig[3] = {
                2.0 * c[0] * (c2v[1] + c2v[2]),
                2.0 * c[1] * (c2v[0] + c2v[2]),
                2.0 * c[2] * (c2v[0] + c2v[1]),
            };
            const double h_sig[3][3] = {
                {2.0 * (c2v[1] + c2v[2]), 4.0 * c[0] * c[1], 4.0 * c[0] * c[2]},
                {4.0 * c[0] * c[1], 2.0 * (c2v[0] + c2v[2]), 4.0 * c[1] * c[2]},
                {4.0 * c[0] * c[2], 4.0 * c[1] * c[2], 2.0 * (c2v[0] + c2v[1])},
            };
            for (int a = 0; a < 3; ++a) {
                gc[a] += 2.0 * k3 * sigma * g_sig[a];
                for (int b = 0; b < 3; ++b) {
                    hc[a][b] += 2.0 * k3 * (g_sig[a] * g_sig[b] + sigma * h_sig[a][b]);
                }
            }
        }
        for (int i = 0; i < 3; ++i) {
            for (int a = 0; a < 3; ++a) {
                out.g[i] += gc[a] * ax[a][i];
                for (int j = 0; j < 3; ++j) {
                    for (int b = 0; b < 3; ++b) {
                        out.H[i][j] += hc[a][b] * ax[a][i] * ax[b][j];
                    }
                }
            }
        }
    };

    if (has_cubic) {
        add_cubic_term(kc1, kc2, kc3, c1_in, c2_in, c3_in);
    }

    /* Stress-free cubic anisotropy reference offset: +delta_kc1_ms * (m1^2 m2^2 + m2^2 m3^2 + m3^2 m1^2)
     * in crystal axes (columns of crystal_rot_row_major, matching cpu_hpc_workspace.cpp:4743-4754) */
    if (stress_free_ref && std::fabs(delta_kc1_ms) > 0.0) {
        const double rc1[3] = {crystal_rot[0], crystal_rot[3], crystal_rot[6]};
        const double rc2[3] = {crystal_rot[1], crystal_rot[4], crystal_rot[7]};
        const double rc3[3] = {crystal_rot[2], crystal_rot[5], crystal_rot[8]};
        add_cubic_term(delta_kc1_ms, 0.0, 0.0, rc1, rc2, rc3);
    }
}

/* Exact SO(3) static lattice rotation pullback for f_ani(R_0^T m) with R_0 = exp(W(rot0_xyz)),
 * where rot0_xyz = [omega_yz, omega_xz, omega_xy] matches Melcher W_p conventions. */
void eval_anisotropy_grad_hess_with_rot0(
    bool has_uniaxial, double ku1, double ku2, const double u_axis_in[3],
    bool has_cubic, double kc1, double kc2, double kc3,
    const double c1_in[3], const double c2_in[3], const double c3_in[3],
    bool stress_free_ref, double delta_kc1_ms, const double crystal_rot[9],
    bool apply_rot0, const double rot0_xyz[3],
    const double m[3],
    AnisotropyGradHess &out)
{
    if (!apply_rot0 || rot0_xyz == nullptr) {
        eval_anisotropy_grad_hess(
            has_uniaxial, ku1, ku2, u_axis_in,
            has_cubic, kc1, kc2, kc3, c1_in, c2_in, c3_in,
            stress_free_ref, delta_kc1_ms, crystal_rot, m, out);
        return;
    }
    const double wyz = rot0_xyz[0];
    const double wxz = rot0_xyz[1];
    const double wxy = rot0_xyz[2];
    const double th2 = wyz * wyz + wxz * wxz + wxy * wxy;
    if (!(th2 > 0.0)) {
        eval_anisotropy_grad_hess(
            has_uniaxial, ku1, ku2, u_axis_in,
            has_cubic, kc1, kc2, kc3, c1_in, c2_in, c3_in,
            stress_free_ref, delta_kc1_ms, crystal_rot, m, out);
        return;
    }
    const double th = std::sqrt(th2);
    const double c1 = (th < 1.0e-6) ? (1.0 - th2 / 6.0 + (th2 * th2) / 120.0) : (std::sin(th) / th);
    const double c2 = (th < 1.0e-6) ? (0.5 - th2 / 24.0 + (th2 * th2) / 720.0) : ((1.0 - std::cos(th)) / th2);
    const double W[3][3] = {
        {0.0, wxy, wxz},
        {-wxy, 0.0, wyz},
        {-wxz, -wyz, 0.0},
    };
    double R[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            double w2_ij = 0.0;
            for (int k = 0; k < 3; ++k) w2_ij += W[i][k] * W[k][j];
            R[i][j] = ((i == j) ? 1.0 : 0.0) + c1 * W[i][j] + c2 * w2_ij;
        }
    }
    /* Pull back m_ref = R^T m */
    double m_ref[3]{};
    for (int i = 0; i < 3; ++i) {
        m_ref[i] = R[0][i] * m[0] + R[1][i] * m[1] + R[2][i] * m[2];
    }
    AnisotropyGradHess ani_ref{};
    eval_anisotropy_grad_hess(
        has_uniaxial, ku1, ku2, u_axis_in,
        has_cubic, kc1, kc2, kc3, c1_in, c2_in, c3_in,
        stress_free_ref, delta_kc1_ms, crystal_rot, m_ref, ani_ref);
    /* Push forward g = R g_ref, H = R H_ref R^T */
    out = AnisotropyGradHess{};
    for (int i = 0; i < 3; ++i) {
        for (int a = 0; a < 3; ++a) {
            out.g[i] += R[i][a] * ani_ref.g[a];
            for (int j = 0; j < 3; ++j) {
                for (int b = 0; b < 3; ++b) {
                    out.H[i][j] += R[i][a] * ani_ref.H[a][b] * R[j][b];
                }
            }
        }
    }
}

/* Exact magnetoelastic local derivatives at (m0, eps0):
 *   - kqq_mel0[2][2]: tangent Hessian of f_mel(m, eps0) on S^2 (J/m^3), disjoint (no H_par double-count!)
 *   - G_qu[2][6]:     d^2 f_mel / (dq_a d(eps_voigt_lab_I)) (Pa = J/m^3) */
void eval_mel_local_derivatives(
    uint32_t mel_law_kind,
    double b1, double b2, double b3, double b4, double iso_b,
    const double crystal_rot[9],
    const double m0[3], const double e1[3], const double e2[3],
    const double eps0_voigt_lab[6],
    double kqq_mel0[2][2],
    double G_qu[2][6])
{
    for (int a = 0; a < 2; ++a) {
        for (int b = 0; b < 2; ++b) kqq_mel0[a][b] = 0.0;
        for (int I = 0; I < 6; ++I) G_qu[a][I] = 0.0;
    }
    if (mel_law_kind == kMelNone) return;

    double bond[6][6]{};
    build_bond_m_sigma(crystal_rot, bond);

    const double R[3][3] = {
        {crystal_rot[0], crystal_rot[1], crystal_rot[2]},
        {crystal_rot[3], crystal_rot[4], crystal_rot[5]},
        {crystal_rot[6], crystal_rot[7], crystal_rot[8]},
    };
    auto to_cryst = [&](const double v_lab[3], double v_c[3]) {
        v_c[0] = R[0][0] * v_lab[0] + R[1][0] * v_lab[1] + R[2][0] * v_lab[2];
        v_c[1] = R[0][1] * v_lab[0] + R[1][1] * v_lab[1] + R[2][1] * v_lab[2];
        v_c[2] = R[0][2] * v_lab[0] + R[1][2] * v_lab[1] + R[2][2] * v_lab[2];
    };

    double mc[3]{}, e1c[3]{}, e2c[3]{};
    to_cryst(m0, mc);
    to_cryst(e1, e1c);
    to_cryst(e2, e2c);

    /* 1. Static strain in crystal frame: e_c[J] = sum_I bond[I][J] * eps0_lab[I] */
    double ec[6]{};
    for (int J = 0; J < 6; ++J) {
        double s = 0.0;
        for (int I = 0; I < 6; ++I) s += bond[I][J] * eps0_voigt_lab[I];
        ec[J] = s;
    }

    /* Symmetric 3x3 crystal-frame matrix M_c(ec) such that f_mel(m_c, ec) = m_c^T M_c m_c + const(ec) */
    double Mc[3][3]{};
    if (mel_law_kind == kMelCubic) {
        Mc[0][0] = b1 * ec[0];
        Mc[1][1] = b1 * ec[1];
        Mc[2][2] = b1 * ec[2];
        Mc[1][2] = Mc[2][1] = 0.5 * b2 * ec[3];
        Mc[0][2] = Mc[2][0] = 0.5 * b2 * ec[4];
        Mc[0][1] = Mc[1][0] = 0.5 * b2 * ec[5];
    } else if (mel_law_kind == kMelIsotropic) {
        Mc[0][0] = iso_b * ec[0];
        Mc[1][1] = iso_b * ec[1];
        Mc[2][2] = iso_b * ec[2];
        Mc[1][2] = Mc[2][1] = 0.5 * iso_b * ec[3];
        Mc[0][2] = Mc[2][0] = 0.5 * iso_b * ec[4];
        Mc[0][1] = Mc[1][0] = 0.5 * iso_b * ec[5];
    } else if (mel_law_kind == kMelHexagonal) {
        Mc[0][0] = b1 * ec[0];
        Mc[1][1] = b1 * ec[1];
        Mc[2][2] = b2 * (ec[0] + ec[1]) + b3 * ec[2];
        Mc[1][2] = Mc[2][1] = 0.5 * b4 * ec[3];
        Mc[0][2] = Mc[2][0] = 0.5 * b4 * ec[4];
        Mc[0][1] = Mc[1][0] = 0.5 * b1 * ec[5];
    }

    auto bilin = [&](const double u[3], const double v[3]) -> double {
        double s = 0.0;
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                s += u[i] * Mc[i][j] * v[j];
        return s;
    };
    const double mMm = bilin(mc, mc);
    const double *ec_basis[2] = {e1c, e2c};
    for (int a = 0; a < 2; ++a) {
        for (int b = 0; b < 2; ++b) {
            kqq_mel0[a][b] = 2.0 * (bilin(ec_basis[a], ec_basis[b]) - ((a == b) ? mMm : 0.0));
        }
    }

    /* 2. Coupling tensor G_qu[a][I_lab] = d(sig_mel_lab[I_lab]) / dq_a */
    for (int a = 0; a < 2; ++a) {
        const double *d = ec_basis[a];
        double dsig_c[6]{};
        if (mel_law_kind == kMelCubic) {
            dsig_c[0] = 2.0 * b1 * mc[0] * d[0];
            dsig_c[1] = 2.0 * b1 * mc[1] * d[1];
            dsig_c[2] = 2.0 * b1 * mc[2] * d[2];
            dsig_c[3] = b2 * (mc[1] * d[2] + mc[2] * d[1]);
            dsig_c[4] = b2 * (mc[0] * d[2] + mc[2] * d[0]);
            dsig_c[5] = b2 * (mc[0] * d[1] + mc[1] * d[0]);
        } else if (mel_law_kind == kMelIsotropic) {
            dsig_c[0] = 2.0 * iso_b * mc[0] * d[0];
            dsig_c[1] = 2.0 * iso_b * mc[1] * d[1];
            dsig_c[2] = 2.0 * iso_b * mc[2] * d[2];
            dsig_c[3] = iso_b * (mc[1] * d[2] + mc[2] * d[1]);
            dsig_c[4] = iso_b * (mc[0] * d[2] + mc[2] * d[0]);
            dsig_c[5] = iso_b * (mc[0] * d[1] + mc[1] * d[0]);
        } else if (mel_law_kind == kMelHexagonal) {
            dsig_c[0] = 2.0 * b1 * mc[0] * d[0] + 2.0 * b2 * mc[2] * d[2];
            dsig_c[1] = 2.0 * b1 * mc[1] * d[1] + 2.0 * b2 * mc[2] * d[2];
            dsig_c[2] = 2.0 * b3 * mc[2] * d[2];
            dsig_c[3] = b4 * (mc[1] * d[2] + mc[2] * d[1]);
            dsig_c[4] = b4 * (mc[0] * d[2] + mc[2] * d[0]);
            dsig_c[5] = b1 * (mc[0] * d[1] + mc[1] * d[0]);
        }
        for (int I = 0; I < 6; ++I) {
            double s = 0.0;
            for (int J = 0; J < 6; ++J) s += bond[I][J] * dsig_c[J];
            G_qu[a][I] = s;
        }
    }
}

/* Exact Melcher-Bonsall 2nd-order rotational coupling tensors at cell (J/m^3):
 *   omega_vec = [omega_yz, omega_xz, omega_xy] where omega_ij = 0.5*(du_i/dx_j - du_j/dx_i),
 *   so (W * v) = [wxy*vy + wxz*vz, -wxy*vx + wyz*vz, -wxz*vx - wyz*vy].
 *   Second variation of f_anis(exp(-W) * m) around (m0, W=0):
 *     delta^2 f = 0.5 q^T A_qq q + q^T G_qw omega_vec + 0.5 omega_vec^T K_ww omega_vec.
 *   Note: A_qq is ALREADY added to K_qq from anisotropy; this returns G_qw[2][3] and K_ww[3][3]! */
void eval_melcher_rotation_tensors(
    const AnisotropyGradHess &ani,
    const double m0[3], const double e1[3], const double e2[3],
    double A_ani_2x2[2][2],
    double G_qw[2][3],
    double K_ww[3][3])
{
    const double gm0 = dot3(ani.g, m0);
    const double g1 = dot3(ani.g, e1);
    const double g2 = dot3(ani.g, e2);
    const double *eb[2] = {e1, e2};
    for (int a = 0; a < 2; ++a) {
        for (int b = 0; b < 2; ++b) {
            double h_ab = 0.0;
            for (int i = 0; i < 3; ++i)
                for (int j = 0; j < 3; ++j)
                    h_ab += eb[a][i] * ani.H[i][j] * eb[b][j];
            A_ani_2x2[a][b] = h_ab - ((a == b) ? gm0 : 0.0);
        }
    }

    /* Basis antisymmetric matrices W_p for p in {0: yz, 1: xz, 2: xy}:
     * W_0(v) = (0, vz, -vy);  W_1(v) = (vz, 0, -vx);  W_2(v) = (vy, -vx, 0). */
    auto apply_Wp = [](int p, const double v[3], double out[3]) {
        if (p == 0) { out[0] = 0.0;   out[1] = v[2];  out[2] = -v[1]; }
        else if (p == 1) { out[0] = v[2]; out[1] = 0.0;   out[2] = -v[0]; }
        else { out[0] = v[1]; out[1] = -v[0]; out[2] = 0.0; }
    };

    /* Omega_a(p) = e_a . (W_p m0),  w12(p) = e1 . (W_p e2) */
    double Om[2][3]{};
    double w12[3]{};
    for (int p = 0; p < 3; ++p) {
        double wm[3]{}, we2[3]{};
        apply_Wp(p, m0, wm);
        apply_Wp(p, e2, we2);
        Om[0][p] = dot3(e1, wm);
        Om[1][p] = dot3(e2, wm);
        w12[p] = dot3(e1, we2);
    }

    /* From delta^2 f = 0.5 (q - Om)^T A (q - Om) - (g1 q2 - g2 q1) w12 - 0.5 (g2 Om1 - g1 Om2) w12:
     *   G_qw[a][p] = -(A[a][0]*Om[0][p] + A[a][1]*Om[1][p]) + (a==0 ? +g2*w12[p] : -g1*w12[p])
     *   K_ww[p][q] = sum_{a,b} Om[a][p]*A[a][b]*Om[b][q]
     *                - 0.5*( (g2*Om[0][p] - g1*Om[1][p])*w12[q] + (g2*Om[0][q] - g1*Om[1][q])*w12[p] ) */
    for (int a = 0; a < 2; ++a) {
        for (int p = 0; p < 3; ++p) {
            double val = -(A_ani_2x2[a][0] * Om[0][p] + A_ani_2x2[a][1] * Om[1][p]);
            val += (a == 0) ? (+g2 * w12[p]) : (-g1 * w12[p]);
            G_qw[a][p] = val;
        }
    }
    for (int p = 0; p < 3; ++p) {
        for (int q = 0; q < 3; ++q) {
            double val = 0.0;
            for (int a = 0; a < 2; ++a)
                for (int b = 0; b < 2; ++b)
                    val += Om[a][p] * A_ani_2x2[a][b] * Om[b][q];
            val -= 0.5 * ((g2 * Om[0][p] - g1 * Om[1][p]) * w12[q] +
                          (g2 * Om[0][q] - g1 * Om[1][q]) * w12[p]);
            K_ww[p][q] = val;
        }
    }
}

/* ============================================================================
 * 3. Exact 1D-z Layer-Averaged Dynamic Demagnetizing Kernel N_hat(k, k'; kx, ky, kz)
 * ============================================================================ */

double demag_I0_scalar(int n, double x) {
    const int an = std::abs(n);
    if (x <= 1.0e-5) {
        if (an == 0) {
            return x * (0.5 - x * (1.0 / 6.0 - x * (1.0 / 24.0 - x / 120.0)));
        }
        const double ex = std::exp(-static_cast<double>(an - 1) * x);
        const double one_m_e = -std::expm1(-x);
        return 0.5 * ex * (one_m_e * one_m_e) / std::max(x, 1.0e-300);
    }
    if (an == 0) {
        return 1.0 - (-std::expm1(-x)) / x;
    }
    const double one_m_e = -std::expm1(-x);
    return (0.5 / x) * std::exp(-static_cast<double>(an - 1) * x) * (one_m_e * one_m_e);
}

/* Evaluate 3x3 Hermitian complex demagnetizing block N_hat(k, k') for layers k, k'
 * in phase convention exp(-i*(kx*x + ky*y + kz*z)), H_d(k) = -sum_{k'} N_hat(k, k') M(k'). */
void eval_demag_1d_kernel_block(
    int k, int kp, int nz, double dz,
    bool periodic_z, double kx, double ky, double kz,
    Complex N_out[3][3])
{
    for (int i = 0; i < 3; ++i)
        for (int j = 0; j < 3; ++j)
            N_out[i][j] = Complex(0.0, 0.0);

    const double q = std::hypot(kx, ky);
    const int n = k - kp;
    if (q < 1.0e-12 / std::max(dz, 1.0e-12)) {
        if (!periodic_z) {
            if (k == kp) N_out[2][2] = Complex(1.0, 0.0);
        } else {
            const double kz_lz = kz * static_cast<double>(nz) * dz;
            const double kz_mod = std::remainder(kz_lz, kTwoPi);
            if (std::fabs(kz_mod) < 1.0e-12) {
                /* Uniform k=0 mode in periodic z: N_zz(k,k') = delta_{k,k'} - 1/Nz */
                N_out[2][2] = Complex(((k == kp) ? 1.0 : 0.0) - 1.0 / static_cast<double>(nz), 0.0);
            } else {
                if (k == kp) N_out[2][2] = Complex(1.0, 0.0);
            }
        }
        return;
    }

    const double x = q * dz;
    const double i0 = demag_I0_scalar(n, x);
    Complex I_even(i0, 0.0);
    Complex I_odd((n > 0 ? +1.0 : (n < 0 ? -1.0 : 0.0)) * i0, 0.0);

    if (periodic_z) {
        const double qLz = x * nz;
        const double angle = std::remainder(kz * (static_cast<double>(nz) * dz), kTwoPi);
        const double decay = std::exp(-qLz);
        const Complex phase(std::cos(angle), -std::sin(angle));
        const double sin_half = std::sin(0.5 * angle);
        const Complex denominator(-std::expm1(-qLz) + 2.0 * decay * sin_half * sin_half,
                                  -decay * phase.imag());
        const Complex images = phase / denominator;
        const double one_m_e = -std::expm1(-x);
        const double pref = 0.5 * one_m_e * one_m_e / x;
        // Both combined exponents are nonpositive for |n| <= nz-1, including the seam.
        const Complex S_minus = pref * std::exp((static_cast<double>(n) + 1.0 - nz) * x) * images;
        const Complex S_plus = pref * std::exp((1.0 - static_cast<double>(n) - nz) * x) * std::conj(images);
        I_even += S_plus + S_minus;
        I_odd += S_plus - S_minus;
    }

    const double qx = kx / q;
    const double qy = ky / q;
    N_out[0][0] = (qx * qx) * I_even;
    N_out[1][1] = (qy * qy) * I_even;
    N_out[0][1] = (qx * qy) * I_even;
    N_out[1][0] = (qx * qy) * I_even;
    N_out[2][2] = Complex((k == kp) ? 1.0 : 0.0, 0.0) - I_even;

    const Complex i_unit(0.0, 1.0);
    N_out[0][2] = -i_unit * qx * I_odd;
    N_out[2][0] = -i_unit * qx * I_odd;
    N_out[1][2] = -i_unit * qy * I_odd;
    N_out[2][1] = -i_unit * qy * I_odd;
}

/* ============================================================================
 * 4. CPU MKL LAPACK zgeev Wrapper
 * ============================================================================ */

bool cpu_mkl_zgeev_colmajor(
    int n,
    const std::vector<Complex> &a_colmajor,
    std::vector<Complex> &out_evals,
    std::vector<Complex> &out_vr_colmajor,
    std::string &err_out)
{
    err_out.clear();
    out_evals.clear();
    out_vr_colmajor.clear();
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
    static_assert(sizeof(MKL_Complex16) == sizeof(Complex),
                  "MKL_Complex16 and std::complex<double> must have identical layout");
    if (n <= 0 || a_colmajor.size() != static_cast<size_t>(n) * static_cast<size_t>(n)) {
        err_out = "cpu_mkl_zgeev_colmajor: invalid dimensions";
        return false;
    }
    std::vector<Complex> a_copy = a_colmajor;
    out_evals.resize(static_cast<size_t>(n));
    out_vr_colmajor.resize(static_cast<size_t>(n) * static_cast<size_t>(n));
    std::vector<double> rwork(static_cast<size_t>(2 * n));

    const char jobvl = 'N';
    const char jobvr = 'V';
    const MKL_INT mn = static_cast<MKL_INT>(n);
    const MKL_INT ldvl = 1;
    MKL_INT lwork = -1;
    MKL_INT info = 0;
    MKL_Complex16 wkopt{0.0, 0.0};
    MKL_Complex16 vl_dummy{0.0, 0.0};

    zgeev(&jobvl, &jobvr, &mn,
          reinterpret_cast<MKL_Complex16 *>(a_copy.data()), &mn,
          reinterpret_cast<MKL_Complex16 *>(out_evals.data()),
          &vl_dummy, &ldvl,
          reinterpret_cast<MKL_Complex16 *>(out_vr_colmajor.data()), &mn,
          &wkopt, &lwork, rwork.data(), &info);
    if (info != 0) {
        err_out = "cpu_mkl_zgeev_colmajor: workspace query failed info=" + std::to_string(info);
        return false;
    }
    lwork = std::max<MKL_INT>(static_cast<MKL_INT>(std::ceil(wkopt.real)), 2 * mn);
    std::vector<Complex> work(static_cast<size_t>(lwork));

    zgeev(&jobvl, &jobvr, &mn,
          reinterpret_cast<MKL_Complex16 *>(a_copy.data()), &mn,
          reinterpret_cast<MKL_Complex16 *>(out_evals.data()),
          &vl_dummy, &ldvl,
          reinterpret_cast<MKL_Complex16 *>(out_vr_colmajor.data()), &mn,
          reinterpret_cast<MKL_Complex16 *>(work.data()), &lwork, rwork.data(), &info);
    if (info != 0) {
        err_out = "cpu_mkl_zgeev_colmajor: zgeev failed info=" + std::to_string(info);
        return false;
    }
    return true;
#else
    (void)n;
    (void)a_colmajor;
    err_out = "cpu_mkl_zgeev_colmajor: libfullmag_fdm was built without oneMKL LAPACK";
    return false;
#endif
}

/* ============================================================================
 * 5. 1D-in-z Virieux Staggered Floquet-Bloch Pencil Assembly & Certification
 * ============================================================================ */

struct ParsedSpectralV21Entry {
    bool barnett = false;
    bool shape = false;
    double n0[3]{0.0, 0.0, 1.0};
};

bool parse_spectral_v21_desc(
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    uint32_t expected_entries,
    std::vector<ParsedSpectralV21Entry> &out,
    bool &out_any_barnett,
    bool &out_any_shape,
    std::string &err_out)
{
    out.assign(static_cast<size_t>(expected_entries), ParsedSpectralV21Entry{});
    out_any_barnett = false;
    out_any_shape = false;
    if (v21 == nullptr) return true;
    if (v21->abi_version != FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1) {
        err_out = "spectral v21: unsupported abi_version";
        return false;
    }
    if (v21->struct_size != sizeof(fullmag_fdm_spectral_v21_physics_desc_v1)) {
        err_out = "spectral v21: struct_size mismatch";
        return false;
    }
    if (v21->entry_count != expected_entries) {
        err_out = "spectral v21: entry_count mismatch (got " + std::to_string(v21->entry_count) +
                  ", expected " + std::to_string(expected_entries) + ")";
        return false;
    }
    for (uint32_t i = 0; i < expected_entries; ++i) {
        ParsedSpectralV21Entry e{};
        e.barnett = (v21->include_barnett_gyromagnetic != nullptr &&
                     v21->include_barnett_gyromagnetic[i] != 0u);
        e.shape = (v21->include_shape_rotation != nullptr &&
                   v21->include_shape_rotation[i] != 0u);
        if (v21->shape_normal_xyz != nullptr) {
            const double nx = v21->shape_normal_xyz[3u * i + 0u];
            const double ny = v21->shape_normal_xyz[3u * i + 1u];
            const double nz = v21->shape_normal_xyz[3u * i + 2u];
            const bool finite = std::isfinite(nx) && std::isfinite(ny) && std::isfinite(nz);
            const double norm = finite ? std::sqrt(nx * nx + ny * ny + nz * nz) : 0.0;
            if (e.shape) {
                if (!finite || !(norm > 1.0e-12)) {
                    err_out = "spectral v21: shape rotation requires finite non-zero shape_normal";
                    return false;
                }
                e.n0[0] = nx / norm; e.n0[1] = ny / norm; e.n0[2] = nz / norm;
            } else if (finite && norm > 1.0e-12) {
                e.n0[0] = nx / norm; e.n0[1] = ny / norm; e.n0[2] = nz / norm;
            }
        }
        if (e.barnett) out_any_barnett = true;
        if (e.shape) out_any_shape = true;
        out[static_cast<size_t>(i)] = e;
    }
    return true;
}

struct ParsedSpectralV22Seam {
    int face_j = -1;
    double k_lab[3][3]{};
    double d_lab[3][3]{};
};

void unpack_upper6_3x3_spectral(const double u6[6], double out[3][3]) {
    out[0][0] = u6[0]; out[0][1] = u6[1]; out[0][2] = u6[2];
    out[1][0] = u6[1]; out[1][1] = u6[3]; out[1][2] = u6[4];
    out[2][0] = u6[2]; out[2][1] = u6[4]; out[2][2] = u6[5];
}

bool check_sym3_spd_psd_spectral(const double m[3][3], bool strict_spd) {
    for (int i = 0; i < 3; ++i)
        for (int j = 0; j < 3; ++j)
            if (!std::isfinite(m[i][j])) return false;
    const double d1 = m[0][0];
    const double d2 = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    const double d3 = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                    - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                    + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if (strict_spd) {
        return (d1 > 0.0) && (d2 > 0.0) && (d3 > 0.0);
    }
    const double scale = std::max({std::fabs(m[0][0]), std::fabs(m[1][1]), std::fabs(m[2][2]), 1.0});
    const double tol1 = 1.0e-12 * scale;
    const double tol2 = 1.0e-12 * scale * scale;
    const double tol3 = 1.0e-12 * scale * scale * scale;
    const double m11 = m[1][1], m22 = m[2][2];
    const double c02 = m[0][0] * m[2][2] - m[0][2] * m[2][0];
    const double c12 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    return (d1 >= -tol1) && (m11 >= -tol1) && (m22 >= -tol1) &&
           (d2 >= -tol2) && (c02 >= -tol2) && (c12 >= -tol2) && (d3 >= -tol3);
}

bool parse_spectral_v22_floquet_desc(
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    uint32_t nz,
    bool periodic_z,
    std::vector<ParsedSpectralV22Seam> &out,
    std::string &err_out)
{
    out.clear();
    if (v22 == nullptr) return true;
    if (v22->abi_version != FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1) {
        err_out = "spectral v22: unsupported abi_version";
        return false;
    }
    if (v22->struct_size != sizeof(fullmag_fdm_spectral_v22_interfaces_desc_v1)) {
        err_out = "spectral v22: struct_size mismatch";
        return false;
    }
    if (v22->interface_count == 0u) return true;
    if (v22->interfaces == nullptr || v22->floquet_layer_z_index == nullptr) {
        err_out = "spectral v22 floquet: null interfaces or floquet_layer_z_index pointer";
        return false;
    }
    const int n_z_faces = periodic_z ? static_cast<int>(nz) : static_cast<int>(nz + 1u);
    std::vector<bool> used_face(static_cast<size_t>(n_z_faces), false);
    out.reserve(v22->interface_count);
    for (uint32_t i = 0; i < v22->interface_count; ++i) {
        const auto &iface = v22->interfaces[i];
        const uint32_t seam_z = v22->floquet_layer_z_index[i];
        if (periodic_z) {
            if (seam_z >= nz) {
                err_out = "spectral v22 floquet: floquet_layer_z_index out of range for periodic stack";
                return false;
            }
        } else {
            if (seam_z + 1u >= nz) {
                err_out = "spectral v22 floquet: floquet_layer_z_index out of interior range [0, nz-2]";
                return false;
            }
        }
        const int face_j = periodic_z ? static_cast<int>((seam_z + 1u) % nz)
                                      : static_cast<int>(seam_z + 1u);
        if (used_face[static_cast<size_t>(face_j)]) {
            err_out = "spectral v22 floquet: duplicate Schoenberg interface on the same z seam";
            return false;
        }
        used_face[static_cast<size_t>(face_j)] = true;
        ParsedSpectralV22Seam seam{};
        seam.face_j = face_j;
        unpack_upper6_3x3_spectral(iface.k_lab_upper6_pa_per_m, seam.k_lab);
        unpack_upper6_3x3_spectral(iface.d_lab_upper6_pa_s_per_m, seam.d_lab);
        if (!check_sym3_spd_psd_spectral(seam.k_lab, true)) {
            err_out = "spectral v22 floquet: Schoenberg K_lab must be finite and strictly SPD";
            return false;
        }
        if (!check_sym3_spd_psd_spectral(seam.d_lab, false)) {
            err_out = "spectral v22 floquet: Schoenberg D_lab must be finite and PSD";
            return false;
        }
        out.push_back(seam);
    }
    return true;
}

/* PR 2 (v2.1) Pillar 2: Exact second derivatives of e_shape(m, s) at static (m0, s0)
 * around S^2 tangent basis (e1, e2, m0):
 *   out_kqq[a][b] = e_a^T H_shape e_b - (m0 . g_shape) delta_{ab}
 *   out_gqs[a][j] = d^2 e_shape / (d q_a d s_j)
 *   out_kss[i][j] = d^2 e_shape / (d s_i d s_j) = e_d * (m0_perp_i m0_perp_j - m0_n^2 delta_{ij}) */
void eval_shape_rotation_spectral_tensors(
    double ms,
    const double n0[3],
    const double m0[3],
    const double e1[3],
    const double e2[3],
    const double eps0[6],
    const double rot0[3],
    double out_kqq[2][2],
    double out_gqs[2][3],
    double out_kss[3][3])
{
    for (int a = 0; a < 2; ++a) {
        for (int b = 0; b < 2; ++b) out_kqq[a][b] = 0.0;
        for (int j = 0; j < 3; ++j) out_gqs[a][j] = 0.0;
    }
    for (int i = 0; i < 3; ++i)
        for (int j = 0; j < 3; ++j) out_kss[i][j] = 0.0;
    if (!(ms > 0.0)) return;

    const double g00 = eps0[0], g11 = eps0[1], g22 = eps0[2];
    const double g01 = 0.5 * eps0[5] + rot0[2], g10 = 0.5 * eps0[5] - rot0[2];
    const double g02 = 0.5 * eps0[4] + rot0[1], g20 = 0.5 * eps0[4] - rot0[1];
    const double g12 = 0.5 * eps0[3] + rot0[0], g21 = 0.5 * eps0[3] - rot0[0];
    const double gtn0 = g00 * n0[0] + g10 * n0[1] + g20 * n0[2];
    const double gtn1 = g01 * n0[0] + g11 * n0[1] + g21 * n0[2];
    const double gtn2 = g02 * n0[0] + g12 * n0[1] + g22 * n0[2];
    const double gtn_n = gtn0 * n0[0] + gtn1 * n0[1] + gtn2 * n0[2];
    const double s0[3] = {
        -(gtn0 - gtn_n * n0[0]),
        -(gtn1 - gtn_n * n0[1]),
        -(gtn2 - gtn_n * n0[2]),
    };

    const double m0n = m0[0] * n0[0] + m0[1] * n0[1] + m0[2] * n0[2];
    const double m0p[3] = {
        m0[0] - m0n * n0[0],
        m0[1] - m0n * n0[1],
        m0[2] - m0n * n0[2],
    };
    const double m0s = m0[0] * s0[0] + m0[1] * s0[1] + m0[2] * s0[2];
    const double s02 = s0[0] * s0[0] + s0[1] * s0[1] + s0[2] * s0[2];
    const double e_d = fullmag::fdm::mel::vacuum_permeability * ms * ms;

    const double g_shape[3] = {
        e_d * ((m0s - m0n * s02) * n0[0] + (m0n + m0s) * s0[0]),
        e_d * ((m0s - m0n * s02) * n0[1] + (m0n + m0s) * s0[1]),
        e_d * ((m0s - m0n * s02) * n0[2] + (m0n + m0s) * s0[2]),
    };
    const double m0_dot_g = m0[0] * g_shape[0] + m0[1] * g_shape[1] + m0[2] * g_shape[2];

    double H_sh[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            H_sh[i][j] = e_d * (n0[i] * s0[j] + s0[i] * n0[j] + s0[i] * s0[j] - s02 * n0[i] * n0[j]);
        }
    }
    const double *ea[2] = {e1, e2};
    for (int a = 0; a < 2; ++a) {
        for (int b = 0; b < 2; ++b) {
            double h_ab = 0.0;
            for (int i = 0; i < 3; ++i)
                for (int j = 0; j < 3; ++j)
                    h_ab += ea[a][i] * H_sh[i][j] * ea[b][j];
            out_kqq[a][b] = h_ab - ((a == b) ? m0_dot_g : 0.0);
        }
        const double ea_n = ea[a][0] * n0[0] + ea[a][1] * n0[1] + ea[a][2] * n0[2];
        const double ea_s = ea[a][0] * s0[0] + ea[a][1] * s0[1] + ea[a][2] * s0[2];
        for (int j = 0; j < 3; ++j) {
            out_gqs[a][j] = e_d * ((ea_n + ea_s) * m0[j] - 2.0 * m0n * ea_n * s0[j] + (m0n + m0s) * ea[a][j]);
        }
    }
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            out_kss[i][j] = e_d * (m0p[i] * m0p[j] - ((i == j) ? (m0n * m0n) : 0.0));
        }
    }
}

/* Exact unitary Hermitian Jacobi eigensolver for tiny n x n (n <= 4) ghost damping matrices:
 *   A_in = Q * diag(eigs) * Q^H, with Q^H * Q = I */
void hermitian_jacobi_eigen_small(
    DenseCMat A,
    std::vector<double> &eigs,
    DenseCMat &Q)
{
    const int n = A.rows;
    eigs.assign(static_cast<size_t>(n), 0.0);
    Q = DenseCMat(n, n);
    for (int i = 0; i < n; ++i) Q(i, i) = Complex(1.0, 0.0);
    if (n <= 0) return;

    double scale = 0.0;
    for (int i = 0; i < n; ++i)
        for (int j = 0; j < n; ++j)
            scale = std::max(scale, std::abs(A(i, j)));
    if (!(scale > 0.0)) return;
    const double inv_scale = 1.0 / scale;
    for (int i = 0; i < n; ++i) {
        A(i, i) = Complex(A(i, i).real() * inv_scale, 0.0);
        for (int j = i + 1; j < n; ++j) {
            const Complex v = 0.5 * (A(i, j) + std::conj(A(j, i))) * inv_scale;
            A(i, j) = v;
            A(j, i) = std::conj(v);
        }
    }

    for (int sweep = 0; sweep < 64; ++sweep) {
        double max_off = 0.0;
        for (int p = 0; p < n; ++p) {
            for (int q = p + 1; q < n; ++q) {
                const Complex apq = A(p, q);
                const double r = std::abs(apq);
                max_off = std::max(max_off, r);
                if (r <= 1.0e-18) continue;
                const Complex phase = apq / r;          /* e^{+i phi} */
                const Complex phase_c = std::conj(phase); /* e^{-i phi} */
                const double app = A(p, p).real();
                const double aqq = A(q, q).real();
                const double tau = (aqq - app) / (2.0 * r);
                const double t = (tau >= 0.0)
                    ? (1.0 / (tau + std::sqrt(1.0 + tau * tau)))
                    : (-1.0 / (-tau + std::sqrt(1.0 + tau * tau)));
                const double c = 1.0 / std::sqrt(1.0 + t * t);
                const double s = t * c;
                A(p, p) = Complex(app - t * r, 0.0);
                A(q, q) = Complex(aqq + t * r, 0.0);
                A(p, q) = Complex(0.0, 0.0);
                A(q, p) = Complex(0.0, 0.0);
                for (int k = 0; k < n; ++k) {
                    if (k == p || k == q) continue;
                    const Complex akp = A(k, p);
                    const Complex akq = A(k, q);
                    const Complex nkp = c * akp - s * phase_c * akq;
                    const Complex nkq = s * phase * akp + c * akq;
                    A(k, p) = nkp;
                    A(p, k) = std::conj(nkp);
                    A(k, q) = nkq;
                    A(q, k) = std::conj(nkq);
                }
                for (int k = 0; k < n; ++k) {
                    const Complex qkp = Q(k, p);
                    const Complex qkq = Q(k, q);
                    Q(k, p) = c * qkp - s * phase_c * qkq;
                    Q(k, q) = s * phase * qkp + c * qkq;
                }
            }
        }
        if (max_off <= 1.0e-16) break;
    }
    for (int i = 0; i < n; ++i) eigs[static_cast<size_t>(i)] = scale * A(i, i).real();
}

struct Floquet1DPencil {
    int n_q = 0;
    int n_u = 0;
    int base_n_u = 0; /* Pre-split u DOF count exported to C ABI (matches FdmModeGrid) */
    int n_g_visc = 0; /* Dynamically retained free-surface ghost / Schoenberg viscous slip DOFs */
    bool has_barnett_d = false; /* PR 2 (v2.1): nonzero D_qu / D_qg Barnett Rayleigh coupling */
    std::vector<std::pair<int, int>> split_pairs; /* (dof_uz_minus, dof_uz_plus) for Schoenberg seams */
    double vc = 0.0;
    double gamma0 = kDefaultGamma0;
    double ms_ref = 140.0e3;
    double rho_ref = 5170.0;
    double omega_ref = kTwoPi * 5.0e9;
    double c_ref = 0.0;
    double e_scale = 0.0;
    double u_ref = 0.0;
    double v_ref = 0.0;
    double g_ref = 0.0;
    double raw_si_scale_ratio = 0.0;
    double scaled_scale_ratio = 0.0;

    std::vector<int> fm_layer_of_qpair;
    std::vector<double> c_k_per_fm;
    std::vector<double> alpha_per_fm;
    std::vector<double> m_uu_diag; /* strictly positive mechanical lumped face masses */

    DenseCMat K_qq;
    DenseCMat K_qu;
    DenseCMat K_uu;
    DenseCMat D_uu;
    DenseCMat B_qq;

    /* Non-empty only when n_g_visc > 0 (exact frequency-dependent KV / Rayleigh-beta / Barnett boundary balance) */
    DenseCMat K_qg;
    DenseCMat K_ug;
    DenseCMat K_gg;
    DenseCMat D_ug;
    DenseCMat D_gg;

    /* PR 2 (v2.1) Pillar 1: Barnett Hermitian PSD off-diagonal blocks (D_uq = D_qu^H, D_gq = D_qg^H) */
    DenseCMat D_qu;
    DenseCMat D_qg;
};

struct CertifiedMode1D {
    Complex omega_rad_s;
    double chi_ph = 0.0;
    double eps_q = 0.0;
    double eps_u = 0.0;
    double eps_v = 0.0;
    double eps_g = 0.0;
    double max_block_residual = 0.0;
    std::vector<Complex> q;
    std::vector<Complex> u;
    std::vector<Complex> v;
    std::vector<Complex> g;
    std::vector<Complex> q_scaled;
    std::vector<Complex> u_scaled;
};

bool assemble_floquet_1d_pencil(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    double kx, double ky, double kz,
    Floquet1DPencil &p,
    std::string &err_out,
    const std::vector<ParsedSpectralV21Entry> *v21_layers = nullptr,
    const fullmag_fdm_floquet_1d_piezo_desc_v1 *piezo_desc = nullptr,
    const std::vector<ParsedSpectralV22Seam> *v22_seams = nullptr)
{
    err_out.clear();
    const int nz = static_cast<int>(desc.nz);
    if (nz <= 0 || desc.layers == nullptr) {
        err_out = "assemble_floquet_1d_pencil: invalid nz or null layers";
        return false;
    }
    const double dx = desc.dx_m;
    const double dy = desc.dy_m;
    const double dz = desc.dz_m;
    if (!(dx > 0.0 && dy > 0.0 && dz > 0.0)) {
        err_out = "assemble_floquet_1d_pencil: cell sizes must be positive";
        return false;
    }
    const double vc = dx * dy * dz;
    const double inv_dz = 1.0 / dz;
    const double gamma0 = (desc.gamma0_m_a_s > 0.0) ? desc.gamma0_m_a_s : kDefaultGamma0;
    const bool periodic_z = (desc.periodic_z != 0u);
    const bool include_mech = (desc.include_mechanics != 0u);
    const bool include_krot = (desc.include_k_rot_uu != 0u);
    if (!std::isfinite(kx) || !std::isfinite(ky) || !std::isfinite(kz)) {
        err_out = "assemble_floquet_1d_pencil: wavevector must be finite";
        return false;
    }
    if (!periodic_z && kz != 0.0) {
        err_out = "fdm_eigen_kz_requires_periodic_z: nonzero kz requires a periodic z stack";
        return false;
    }

    p = Floquet1DPencil{};
    p.vc = vc;
    p.gamma0 = gamma0;

    bool any_v21_layer = false;
    if (v21_layers != nullptr) {
        for (const auto &v : *v21_layers) {
            if (v.barnett || v.shape) {
                any_v21_layer = true;
                break;
            }
        }
    }
    const double mu0_eff = any_v21_layer ? fullmag::fdm::mel::vacuum_permeability : kMu0;

    /* Map FM layers to magnetic DOF pairs */
    std::vector<int> q_pair_of_layer(static_cast<size_t>(nz), -1);
    std::vector<std::array<double, 3>> m0_list(static_cast<size_t>(nz));
    std::vector<std::array<double, 3>> e1_list(static_cast<size_t>(nz));
    std::vector<std::array<double, 3>> e2_list(static_cast<size_t>(nz));

    double ms_max = 0.0;
    double rho_max = 0.0;
    for (int k = 0; k < nz; ++k) {
        const auto &L = desc.layers[k];
        rho_max = std::max(rho_max, L.rho_kg_m3);
        if (L.is_ferromagnet != 0u && L.ms_a_m > 0.0) {
            q_pair_of_layer[static_cast<size_t>(k)] = static_cast<int>(p.fm_layer_of_qpair.size());
            p.fm_layer_of_qpair.push_back(k);
            p.c_k_per_fm.push_back((mu0_eff * L.ms_a_m * vc) / gamma0);
            p.alpha_per_fm.push_back(L.alpha_llg);
            ms_max = std::max(ms_max, L.ms_a_m);
            build_tangent_basis(L.m0, e1_list[static_cast<size_t>(k)].data(),
                                e2_list[static_cast<size_t>(k)].data(),
                                m0_list[static_cast<size_t>(k)].data());
        }
    }
    const int n_fm = static_cast<int>(p.fm_layer_of_qpair.size());
    p.n_q = 2 * n_fm;
    p.ms_ref = (ms_max > 0.0) ? ms_max : 140.0e3;
    p.rho_ref = (rho_max > 0.0) ? rho_max : 5170.0;

    /* Index 1D-z mechanical face DOFs:
     *   ux[0..nz-1], uy[0..nz-1], active uz faces (subset of 0..nz or 0..nz-1 for periodic_z) */
    std::vector<int> dof_ux(static_cast<size_t>(nz), -1);
    std::vector<int> dof_uy(static_cast<size_t>(nz), -1);
    const int n_z_faces = periodic_z ? nz : (nz + 1);
    std::vector<int> dof_uz(static_cast<size_t>(n_z_faces), -1);
    std::vector<int> dof_uz_plus(static_cast<size_t>(n_z_faces), -1);
    std::vector<int> seam_at_face(static_cast<size_t>(n_z_faces), -1);
    const bool has_v22_seams = (include_mech && v22_seams != nullptr && !v22_seams->empty());
    if (has_v22_seams) {
        for (size_t s = 0; s < v22_seams->size(); ++s) {
            const int fj = (*v22_seams)[s].face_j;
            if (fj >= 0 && fj < n_z_faces) seam_at_face[static_cast<size_t>(fj)] = static_cast<int>(s);
        }
    }

    if (include_mech) {
        int next_u = 0;
        for (int k = 0; k < nz; ++k) {
            dof_ux[static_cast<size_t>(k)] = next_u++;
            p.m_uu_diag.push_back(desc.layers[k].rho_kg_m3 * vc);
        }
        for (int k = 0; k < nz; ++k) {
            dof_uy[static_cast<size_t>(k)] = next_u++;
            p.m_uu_diag.push_back(desc.layers[k].rho_kg_m3 * vc);
        }
        for (int j = 0; j < n_z_faces; ++j) {
            bool fixed = false;
            double mass = 0.0;
            if (periodic_z) {
                const int km = (j + nz - 1) % nz;
                mass = 0.5 * (desc.layers[km].rho_kg_m3 + desc.layers[j].rho_kg_m3) * vc;
            } else if (j == 0) {
                fixed = (desc.bc_z_minus == kBcClamped || desc.bc_z_minus == kBcRoller);
                mass = 0.5 * desc.layers[0].rho_kg_m3 * vc;
            } else if (j == nz) {
                fixed = (desc.bc_z_plus == kBcClamped || desc.bc_z_plus == kBcRoller);
                mass = 0.5 * desc.layers[nz - 1].rho_kg_m3 * vc;
            } else {
                mass = 0.5 * (desc.layers[j - 1].rho_kg_m3 + desc.layers[j].rho_kg_m3) * vc;
            }
            if (!fixed) {
                dof_uz[static_cast<size_t>(j)] = next_u++;
                p.m_uu_diag.push_back(mass);
            }
        }
        p.base_n_u = next_u;
        if (has_v22_seams) {
            for (size_t s = 0; s < v22_seams->size(); ++s) {
                const int j = (*v22_seams)[s].face_j;
                const int km = (j + nz - 1) % nz;
                const int kp = j % nz;
                if (dof_uz[static_cast<size_t>(j)] < 0) {
                    err_out = "assemble_floquet_1d_pencil: Schoenberg seam z-face is constrained";
                    return false;
                }
                p.m_uu_diag[static_cast<size_t>(dof_uz[static_cast<size_t>(j)])] =
                    0.5 * desc.layers[km].rho_kg_m3 * vc;
                dof_uz_plus[static_cast<size_t>(j)] = next_u++;
                p.m_uu_diag.push_back(0.5 * desc.layers[kp].rho_kg_m3 * vc);
                p.split_pairs.push_back({dof_uz[static_cast<size_t>(j)], dof_uz_plus[static_cast<size_t>(j)]});
            }
        }
        p.n_u = next_u;
    }

    /* Boundary ghost shear variables g: (gamma_xz_0, gamma_yz_0, gamma_xz_nz, gamma_yz_nz)
     * plus dimensionless tangential Schoenberg slip strains (w_x/dz, w_y/dz) per v2.2 seam. */
    int g_xz_bot = -1, g_yz_bot = -1, g_xz_top = -1, g_yz_top = -1;
    int n_g = 0;
    if (include_mech && !periodic_z) {
        if (desc.bc_z_minus != kBcClamped) {
            g_xz_bot = n_g++;
            g_yz_bot = n_g++;
        }
        if (desc.bc_z_plus != kBcClamped) {
            g_xz_top = n_g++;
            g_yz_top = n_g++;
        }
    }
    std::vector<int> g_wx_seam;
    std::vector<int> g_wy_seam;
    if (has_v22_seams) {
        g_wx_seam.resize(v22_seams->size(), -1);
        g_wy_seam.resize(v22_seams->size(), -1);
        for (size_t s = 0; s < v22_seams->size(); ++s) {
            g_wx_seam[s] = n_g++;
            g_wy_seam[s] = n_g++;
        }
    }

    const int n_q = p.n_q;
    const int n_u = p.n_u;
    const int n_ug = n_u + n_g;

    DenseCMat K_qq(n_q, n_q);
    DenseCMat K_qug(n_q, n_ug);
    DenseCMat K_ugug(n_ug, n_ug);
    DenseCMat D_qug(n_q, n_ug);
    DenseCMat D_ugug(n_ug, n_ug);
    DenseCMat B_qq(n_q, n_q);
    bool has_barnett_d = false;

    /* Canonical Virieux staggered Fourier symbols in exp(-i*k.dr) convention */
    const Complex d_x(0.0, -(2.0 / dx) * std::sin(0.5 * kx * dx));
    const Complex d_y(0.0, -(2.0 / dy) * std::sin(0.5 * ky * dy));
    const double mu_x = std::cos(0.5 * kx * dx);
    const double mu_y = std::cos(0.5 * ky * dy);
    const Complex kz_phase_plus = std::exp(Complex(0.0, -kz * static_cast<double>(nz) * dz));
    const Complex kz_phase_minus = std::conj(kz_phase_plus);

    /* ------------------------------------------------------------------------
     * 5A. Magnetic Blocks: B_qq, Zeeman, Bond Exchange, Anisotropy, Mel0, Demag
     * ------------------------------------------------------------------------ */
    for (int f = 0; f < n_fm; ++f) {
        const int k = p.fm_layer_of_qpair[static_cast<size_t>(f)];
        const auto &L = desc.layers[k];
        const double ck = p.c_k_per_fm[static_cast<size_t>(f)];
        const double al = L.alpha_llg;
        const int r0 = 2 * f;

        /* B_qq block: c_k * [[-alpha, +1], [-1, -alpha]] */
        B_qq(r0 + 0, r0 + 0) = Complex(-ck * al, 0.0);
        B_qq(r0 + 0, r0 + 1) = Complex(+ck, 0.0);
        B_qq(r0 + 1, r0 + 0) = Complex(-ck, 0.0);
        B_qq(r0 + 1, r0 + 1) = Complex(-ck * al, 0.0);

        /* Zeeman static parallel stiffness: +mu0 * Ms * Vc * (m0 . H_ext) * I_2 */
        const double h_ext_par = dot3(m0_list[static_cast<size_t>(k)].data(), L.h_ext);
        const double k_zee = mu0_eff * L.ms_a_m * vc * h_ext_par;
        K_qq(r0 + 0, r0 + 0) += Complex(k_zee, 0.0);
        K_qq(r0 + 1, r0 + 1) += Complex(k_zee, 0.0);

        /* In-plane Virieux Bloch exchange: +2 * A_ex * Vc * (|d_x|^2 + |d_y|^2) * I_2 */
        if (desc.include_exchange != 0u && L.aex_j_m > 0.0) {
            const double k_ex_xy = 2.0 * L.aex_j_m * vc * (std::norm(d_x) + std::norm(d_y));
            K_qq(r0 + 0, r0 + 0) += Complex(k_ex_xy, 0.0);
            K_qq(r0 + 1, r0 + 1) += Complex(k_ex_xy, 0.0);
        }
    }

    /* Out-of-plane z-bond exchange (exact unit-sphere bond Hessian carrying -2 A_ex |grad m0|^2!) */
    if (desc.include_exchange != 0u) {
        const int n_bonds = periodic_z ? nz : (nz - 1);
        for (int b = 0; b < n_bonds; ++b) {
            const int ka = b;
            const int kb = (b + 1) % nz;
            const int fa = q_pair_of_layer[static_cast<size_t>(ka)];
            const int fb = q_pair_of_layer[static_cast<size_t>(kb)];
            if (fa < 0 || fb < 0) continue;

            const auto &La = desc.layers[ka];
            const auto &Lb = desc.layers[kb];
            double a_bond = 0.0;
            if (La.aex_z_plus > 0.0) {
                a_bond = La.aex_z_plus;
            } else if (La.aex_j_m > 0.0 && Lb.aex_j_m > 0.0) {
                a_bond = (2.0 * La.aex_j_m * Lb.aex_j_m) / (La.aex_j_m + Lb.aex_j_m);
            }
            if (a_bond <= 0.0) continue;

            const double J_ab = (2.0 * a_bond * vc) * (inv_dz * inv_dz);
            const bool wraps = (periodic_z && b == nz - 1);
            const Complex ph_ab = wraps ? kz_phase_plus : Complex(1.0, 0.0);
            const Complex ph_ba = std::conj(ph_ab);

            const double m_dot = dot3(m0_list[static_cast<size_t>(ka)].data(),
                                      m0_list[static_cast<size_t>(kb)].data());
            const int ra = 2 * fa;
            const int rb = 2 * fb;
            K_qq(ra + 0, ra + 0) += Complex(J_ab * m_dot, 0.0);
            K_qq(ra + 1, ra + 1) += Complex(J_ab * m_dot, 0.0);
            K_qq(rb + 0, rb + 0) += Complex(J_ab * m_dot, 0.0);
            K_qq(rb + 1, rb + 1) += Complex(J_ab * m_dot, 0.0);

            const double *ea[2] = {e1_list[static_cast<size_t>(ka)].data(), e2_list[static_cast<size_t>(ka)].data()};
            const double *eb[2] = {e1_list[static_cast<size_t>(kb)].data(), e2_list[static_cast<size_t>(kb)].data()};
            for (int r = 0; r < 2; ++r) {
                for (int s = 0; s < 2; ++s) {
                    const double edot = dot3(ea[r], eb[s]);
                    K_qq(ra + r, rb + s) += Complex(-J_ab * edot, 0.0) * ph_ab;
                    K_qq(rb + s, ra + r) += Complex(-J_ab * edot, 0.0) * ph_ba;
                }
            }
        }
    }

    /* Dynamic + static 1D-z thin-film/multilayer demagnetizing operator */
    if (desc.include_demag != 0u && n_fm > 0) {
        /* Static demag field H_demag0_z(k) */
        double mean_ms_mz = 0.0;
        if (periodic_z) {
            for (int k = 0; k < nz; ++k) {
                if (q_pair_of_layer[static_cast<size_t>(k)] >= 0) {
                    mean_ms_mz += desc.layers[k].ms_a_m * m0_list[static_cast<size_t>(k)][2];
                }
            }
            mean_ms_mz /= static_cast<double>(nz);
        }
        for (int f = 0; f < n_fm; ++f) {
            const int k = p.fm_layer_of_qpair[static_cast<size_t>(f)];
            const double ms_k = desc.layers[k].ms_a_m;
            const double mz_k = m0_list[static_cast<size_t>(k)][2];
            const double hd0_z = periodic_z ? -(ms_k * mz_k - mean_ms_mz) : -(ms_k * mz_k);
            const double k_d0 = mu0_eff * ms_k * vc * (mz_k * hd0_z);
            K_qq(2 * f + 0, 2 * f + 0) += Complex(k_d0, 0.0);
            K_qq(2 * f + 1, 2 * f + 1) += Complex(k_d0, 0.0);
        }
        /* Dynamic demag block: +mu0 * Vc * Ms_k * Ms_kp * e_{a,k}^T N_hat(k, kp) e_{b,kp} */
        for (int fa = 0; fa < n_fm; ++fa) {
            const int ka = p.fm_layer_of_qpair[static_cast<size_t>(fa)];
            const double msa = desc.layers[ka].ms_a_m;
            const double *ea[2] = {e1_list[static_cast<size_t>(ka)].data(), e2_list[static_cast<size_t>(ka)].data()};
            for (int fb = 0; fb < n_fm; ++fb) {
                const int kb = p.fm_layer_of_qpair[static_cast<size_t>(fb)];
                const double msb = desc.layers[kb].ms_a_m;
                const double *eb[2] = {e1_list[static_cast<size_t>(kb)].data(), e2_list[static_cast<size_t>(kb)].data()};
                Complex Nblk[3][3]{};
                eval_demag_1d_kernel_block(ka, kb, nz, dz, periodic_z, kx, ky, kz, Nblk);
                const double pref = mu0_eff * vc * msa * msb;
                for (int r = 0; r < 2; ++r) {
                    for (int s = 0; s < 2; ++s) {
                        Complex val(0.0, 0.0);
                        for (int i = 0; i < 3; ++i)
                            for (int j = 0; j < 3; ++j)
                                val += ea[r][i] * Nblk[i][j] * eb[s][j];
                        K_qq(2 * fa + r, 2 * fb + s) += pref * val;
                    }
                }
            }
        }
    }

    /* ------------------------------------------------------------------------
     * 5B. Build Linear Strain & Rotation Stencils for 1D-z Virieux Mechanics
     * ------------------------------------------------------------------------ */
    struct LinTerm {
        int dof;       /* index in [0, n_u + n_g) */
        Complex coeff;
    };
    using LinExpr = std::vector<LinTerm>;

    auto add_outer_herm = [&](DenseCMat &M, Complex weight, const LinExpr &a, const LinExpr &b) {
        if (weight == Complex(0.0, 0.0)) return;
        for (const auto &ta : a) {
            for (const auto &tb : b) {
                M.add(ta.dof, tb.dof, weight * std::conj(ta.coeff) * tb.coeff);
            }
        }
    };

    /* Edge shear gamma_xz[j], omega_xz[j], gamma_yz[j], omega_yz[j] for j in 0..n_z_faces-1 */
    std::vector<LinExpr> edge_gxz(static_cast<size_t>(n_z_faces));
    std::vector<LinExpr> edge_oxz(static_cast<size_t>(n_z_faces));
    std::vector<LinExpr> edge_gyz(static_cast<size_t>(n_z_faces));
    std::vector<LinExpr> edge_oyz(static_cast<size_t>(n_z_faces));

    if (include_mech) {
        for (int j = 0; j < n_z_faces; ++j) {
            const int seam_idx = seam_at_face[static_cast<size_t>(j)];
            auto append_uz_term = [&](LinExpr &expr, Complex coeff) {
                if (seam_idx >= 0) {
                    expr.push_back({dof_uz[static_cast<size_t>(j)], 0.5 * coeff});
                    expr.push_back({dof_uz_plus[static_cast<size_t>(j)], 0.5 * coeff});
                } else {
                    expr.push_back({dof_uz[static_cast<size_t>(j)], coeff});
                }
            };
            if (periodic_z) {
                const int km = (j + nz - 1) % nz;
                const Complex ph_m = (j == 0) ? kz_phase_minus : Complex(1.0, 0.0);
                /* gamma_xz = (ux[j] - ph_m * ux[km]) / dz + d_x * uz_avg[j] (- w_x/dz if Schoenberg seam) */
                edge_gxz[static_cast<size_t>(j)] = {
                    {dof_ux[static_cast<size_t>(j)], Complex(+inv_dz, 0.0)},
                    {dof_ux[static_cast<size_t>(km)], Complex(-inv_dz, 0.0) * ph_m},
                };
                append_uz_term(edge_gxz[static_cast<size_t>(j)], d_x);
                edge_oxz[static_cast<size_t>(j)] = {
                    {dof_ux[static_cast<size_t>(j)], Complex(+0.5 * inv_dz, 0.0)},
                    {dof_ux[static_cast<size_t>(km)], Complex(-0.5 * inv_dz, 0.0) * ph_m},
                };
                append_uz_term(edge_oxz[static_cast<size_t>(j)], -0.5 * d_x);
                edge_gyz[static_cast<size_t>(j)] = {
                    {dof_uy[static_cast<size_t>(j)], Complex(+inv_dz, 0.0)},
                    {dof_uy[static_cast<size_t>(km)], Complex(-inv_dz, 0.0) * ph_m},
                };
                append_uz_term(edge_gyz[static_cast<size_t>(j)], d_y);
                edge_oyz[static_cast<size_t>(j)] = {
                    {dof_uy[static_cast<size_t>(j)], Complex(+0.5 * inv_dz, 0.0)},
                    {dof_uy[static_cast<size_t>(km)], Complex(-0.5 * inv_dz, 0.0) * ph_m},
                };
                append_uz_term(edge_oyz[static_cast<size_t>(j)], -0.5 * d_y);
                if (seam_idx >= 0) {
                    edge_gxz[static_cast<size_t>(j)].push_back({n_u + g_wx_seam[static_cast<size_t>(seam_idx)], Complex(-1.0, 0.0)});
                    edge_oxz[static_cast<size_t>(j)].push_back({n_u + g_wx_seam[static_cast<size_t>(seam_idx)], Complex(-0.5, 0.0)});
                    edge_gyz[static_cast<size_t>(j)].push_back({n_u + g_wy_seam[static_cast<size_t>(seam_idx)], Complex(-1.0, 0.0)});
                    edge_oyz[static_cast<size_t>(j)].push_back({n_u + g_wy_seam[static_cast<size_t>(seam_idx)], Complex(-0.5, 0.0)});
                }
            } else if (j == 0) {
                if (desc.bc_z_minus == kBcClamped) {
                    edge_gxz[0] = {{dof_ux[0], Complex(+2.0 * inv_dz, 0.0)}};
                    edge_oxz[0] = {{dof_ux[0], Complex(+1.0 * inv_dz, 0.0)}};
                    edge_gyz[0] = {{dof_uy[0], Complex(+2.0 * inv_dz, 0.0)}};
                    edge_oyz[0] = {{dof_uy[0], Complex(+1.0 * inv_dz, 0.0)}};
                } else {
                    /* Ghost boundary shear: gamma = g, omega = 0.5*g - d_alpha*uz[0] */
                    edge_gxz[0] = {{n_u + g_xz_bot, Complex(1.0, 0.0)}};
                    edge_oxz[0] = {{n_u + g_xz_bot, Complex(0.5, 0.0)}};
                    if (dof_uz[0] >= 0) edge_oxz[0].push_back({dof_uz[0], -d_x});
                    edge_gyz[0] = {{n_u + g_yz_bot, Complex(1.0, 0.0)}};
                    edge_oyz[0] = {{n_u + g_yz_bot, Complex(0.5, 0.0)}};
                    if (dof_uz[0] >= 0) edge_oyz[0].push_back({dof_uz[0], -d_y});
                }
            } else if (j == nz) {
                if (desc.bc_z_plus == kBcClamped) {
                    edge_gxz[static_cast<size_t>(nz)] = {{dof_ux[static_cast<size_t>(nz - 1)], Complex(-2.0 * inv_dz, 0.0)}};
                    edge_oxz[static_cast<size_t>(nz)] = {{dof_ux[static_cast<size_t>(nz - 1)], Complex(-1.0 * inv_dz, 0.0)}};
                    edge_gyz[static_cast<size_t>(nz)] = {{dof_uy[static_cast<size_t>(nz - 1)], Complex(-2.0 * inv_dz, 0.0)}};
                    edge_oyz[static_cast<size_t>(nz)] = {{dof_uy[static_cast<size_t>(nz - 1)], Complex(-1.0 * inv_dz, 0.0)}};
                } else {
                    edge_gxz[static_cast<size_t>(nz)] = {{n_u + g_xz_top, Complex(1.0, 0.0)}};
                    edge_oxz[static_cast<size_t>(nz)] = {{n_u + g_xz_top, Complex(0.5, 0.0)}};
                    if (dof_uz[static_cast<size_t>(nz)] >= 0) edge_oxz[static_cast<size_t>(nz)].push_back({dof_uz[static_cast<size_t>(nz)], -d_x});
                    edge_gyz[static_cast<size_t>(nz)] = {{n_u + g_yz_top, Complex(1.0, 0.0)}};
                    edge_oyz[static_cast<size_t>(nz)] = {{n_u + g_yz_top, Complex(0.5, 0.0)}};
                    if (dof_uz[static_cast<size_t>(nz)] >= 0) edge_oyz[static_cast<size_t>(nz)].push_back({dof_uz[static_cast<size_t>(nz)], -d_y});
                }
            } else {
                edge_gxz[static_cast<size_t>(j)] = {
                    {dof_ux[static_cast<size_t>(j)], Complex(+inv_dz, 0.0)},
                    {dof_ux[static_cast<size_t>(j - 1)], Complex(-inv_dz, 0.0)},
                };
                append_uz_term(edge_gxz[static_cast<size_t>(j)], d_x);
                edge_oxz[static_cast<size_t>(j)] = {
                    {dof_ux[static_cast<size_t>(j)], Complex(+0.5 * inv_dz, 0.0)},
                    {dof_ux[static_cast<size_t>(j - 1)], Complex(-0.5 * inv_dz, 0.0)},
                };
                append_uz_term(edge_oxz[static_cast<size_t>(j)], -0.5 * d_x);
                edge_gyz[static_cast<size_t>(j)] = {
                    {dof_uy[static_cast<size_t>(j)], Complex(+inv_dz, 0.0)},
                    {dof_uy[static_cast<size_t>(j - 1)], Complex(-inv_dz, 0.0)},
                };
                append_uz_term(edge_gyz[static_cast<size_t>(j)], d_y);
                edge_oyz[static_cast<size_t>(j)] = {
                    {dof_uy[static_cast<size_t>(j)], Complex(+0.5 * inv_dz, 0.0)},
                    {dof_uy[static_cast<size_t>(j - 1)], Complex(-0.5 * inv_dz, 0.0)},
                };
                append_uz_term(edge_oyz[static_cast<size_t>(j)], -0.5 * d_y);
                if (seam_idx >= 0) {
                    edge_gxz[static_cast<size_t>(j)].push_back({n_u + g_wx_seam[static_cast<size_t>(seam_idx)], Complex(-1.0, 0.0)});
                    edge_oxz[static_cast<size_t>(j)].push_back({n_u + g_wx_seam[static_cast<size_t>(seam_idx)], Complex(-0.5, 0.0)});
                    edge_gyz[static_cast<size_t>(j)].push_back({n_u + g_wy_seam[static_cast<size_t>(seam_idx)], Complex(-1.0, 0.0)});
                    edge_oyz[static_cast<size_t>(j)].push_back({n_u + g_wy_seam[static_cast<size_t>(seam_idx)], Complex(-0.5, 0.0)});
                }
            }
        }

        /* Add edge shear stiffness & KV/Rayleigh-stiffness damping on all z-edges (xz, yz) */
        for (int j = 0; j < n_z_faces; ++j) {
            double c44_eff = 0.0, c55_eff = 0.0;
            double e44_eff = 0.0, e55_eff = 0.0;
            double ve = vc;
            if (periodic_z || (j > 0 && j < nz)) {
                const int km = (j + nz - 1) % nz;
                const auto &Lm = desc.layers[km];
                const auto &Lp = desc.layers[j];
                const double c4m = Lm.c_voigt_lab[3 * 6 + 3], c4p = Lp.c_voigt_lab[3 * 6 + 3];
                const double c5m = Lm.c_voigt_lab[4 * 6 + 4], c5p = Lp.c_voigt_lab[4 * 6 + 4];
                c44_eff = (c4m > 0.0 && c4p > 0.0) ? (2.0 * c4m * c4p / (c4m + c4p)) : 0.0;
                c55_eff = (c5m > 0.0 && c5p > 0.0) ? (2.0 * c5m * c5p / (c5m + c5p)) : 0.0;
                const double e4m = Lm.eta_kv_voigt_lab[3 * 6 + 3] + Lm.beta_k_s * c4m;
                const double e4p = Lp.eta_kv_voigt_lab[3 * 6 + 3] + Lp.beta_k_s * c4p;
                const double e5m = Lm.eta_kv_voigt_lab[4 * 6 + 4] + Lm.beta_k_s * c5m;
                const double e5p = Lp.eta_kv_voigt_lab[4 * 6 + 4] + Lp.beta_k_s * c5p;
                e44_eff = (e4m > 0.0 && e4p > 0.0) ? (2.0 * e4m * e4p / (e4m + e4p)) : (0.5 * (e4m + e4p));
                e55_eff = (e5m > 0.0 && e5p > 0.0) ? (2.0 * e5m * e5p / (e5m + e5p)) : (0.5 * (e5m + e5p));
            } else {
                const auto &Lb = (j == 0) ? desc.layers[0] : desc.layers[nz - 1];
                ve = 0.5 * vc;
                c44_eff = Lb.c_voigt_lab[3 * 6 + 3];
                c55_eff = Lb.c_voigt_lab[4 * 6 + 4];
                e44_eff = Lb.eta_kv_voigt_lab[3 * 6 + 3] + Lb.beta_k_s * c44_eff;
                e55_eff = Lb.eta_kv_voigt_lab[4 * 6 + 4] + Lb.beta_k_s * c55_eff;
            }
            add_outer_herm(K_ugug, Complex(ve * c55_eff, 0.0), edge_gxz[static_cast<size_t>(j)], edge_gxz[static_cast<size_t>(j)]);
            add_outer_herm(K_ugug, Complex(ve * c44_eff, 0.0), edge_gyz[static_cast<size_t>(j)], edge_gyz[static_cast<size_t>(j)]);
            if (e55_eff > 0.0) {
                add_outer_herm(D_ugug, Complex(ve * e55_eff, 0.0), edge_gxz[static_cast<size_t>(j)], edge_gxz[static_cast<size_t>(j)]);
            }
            if (e44_eff > 0.0) {
                add_outer_herm(D_ugug, Complex(ve * e44_eff, 0.0), edge_gyz[static_cast<size_t>(j)], edge_gyz[static_cast<size_t>(j)]);
            }
        }

        /* Rayleigh mass-proportional damping + Lysmer-Kuhlemeyer boundary dashpots */
        for (int k = 0; k < nz; ++k) {
            const double dm = desc.layers[k].eta_mass_1_s * desc.layers[k].rho_kg_m3 * vc;
            if (dm > 0.0) {
                D_ugug(dof_ux[static_cast<size_t>(k)], dof_ux[static_cast<size_t>(k)]) += Complex(dm, 0.0);
                D_ugug(dof_uy[static_cast<size_t>(k)], dof_uy[static_cast<size_t>(k)]) += Complex(dm, 0.0);
            }
        }
        for (int j = 0; j < n_z_faces; ++j) {
            if (dof_uz[static_cast<size_t>(j)] < 0) continue;
            if (seam_at_face[static_cast<size_t>(j)] >= 0) {
                const int km = (j + nz - 1) % nz;
                const int kp = j % nz;
                const double dm_m = 0.5 * desc.layers[km].eta_mass_1_s * desc.layers[km].rho_kg_m3 * vc;
                const double dm_p = 0.5 * desc.layers[kp].eta_mass_1_s * desc.layers[kp].rho_kg_m3 * vc;
                if (dm_m > 0.0) D_ugug(dof_uz[static_cast<size_t>(j)], dof_uz[static_cast<size_t>(j)]) += Complex(dm_m, 0.0);
                if (dm_p > 0.0) D_ugug(dof_uz_plus[static_cast<size_t>(j)], dof_uz_plus[static_cast<size_t>(j)]) += Complex(dm_p, 0.0);
                continue;
            }
            double dm = 0.0;
            if (periodic_z) {
                const int km = (j + nz - 1) % nz;
                dm = 0.5 * (desc.layers[km].eta_mass_1_s * desc.layers[km].rho_kg_m3 +
                            desc.layers[j].eta_mass_1_s * desc.layers[j].rho_kg_m3) * vc;
            } else if (j == 0) {
                dm = 0.5 * desc.layers[0].eta_mass_1_s * desc.layers[0].rho_kg_m3 * vc;
            } else if (j == nz) {
                dm = 0.5 * desc.layers[nz - 1].eta_mass_1_s * desc.layers[nz - 1].rho_kg_m3 * vc;
            } else {
                dm = 0.5 * (desc.layers[j - 1].eta_mass_1_s * desc.layers[j - 1].rho_kg_m3 +
                            desc.layers[j].eta_mass_1_s * desc.layers[j].rho_kg_m3) * vc;
            }
            if (dm > 0.0) {
                D_ugug(dof_uz[static_cast<size_t>(j)], dof_uz[static_cast<size_t>(j)]) += Complex(dm, 0.0);
            }
        }
        /* Track B2 (v2.2): Schoenberg linear-slip interface stiffness K_lab and viscous damping D_lab */
        if (has_v22_seams) {
            const double area_xy = dx * dy;
            for (size_t s = 0; s < v22_seams->size(); ++s) {
                const auto &seam = (*v22_seams)[s];
                const int j = seam.face_j;
                const std::array<LinExpr, 3> w_expr = {
                    LinExpr{{n_u + g_wx_seam[s], Complex(dz, 0.0)}},
                    LinExpr{{n_u + g_wy_seam[s], Complex(dz, 0.0)}},
                    LinExpr{
                        {dof_uz_plus[static_cast<size_t>(j)], Complex(+1.0, 0.0)},
                        {dof_uz[static_cast<size_t>(j)], Complex(-1.0, 0.0)},
                    },
                };
                for (int a = 0; a < 3; ++a) {
                    for (int b = 0; b < 3; ++b) {
                        if (seam.k_lab[a][b] != 0.0) {
                            add_outer_herm(K_ugug, Complex(area_xy * seam.k_lab[a][b], 0.0), w_expr[a], w_expr[b]);
                        }
                        if (seam.d_lab[a][b] != 0.0) {
                            add_outer_herm(D_ugug, Complex(area_xy * seam.d_lab[a][b], 0.0), w_expr[a], w_expr[b]);
                        }
                    }
                }
            }
        }
        if (!periodic_z) {
            const double area_xy = dx * dy;
            if (desc.bc_z_minus == kBcLk) {
                if (desc.lk_impedance_z_minus[0] > 0.0)
                    D_ugug(dof_ux[0], dof_ux[0]) += Complex(desc.lk_impedance_z_minus[0] * area_xy, 0.0);
                if (desc.lk_impedance_z_minus[1] > 0.0)
                    D_ugug(dof_uy[0], dof_uy[0]) += Complex(desc.lk_impedance_z_minus[1] * area_xy, 0.0);
                if (desc.lk_impedance_z_minus[2] > 0.0 && dof_uz[0] >= 0)
                    D_ugug(dof_uz[0], dof_uz[0]) += Complex(desc.lk_impedance_z_minus[2] * area_xy, 0.0);
            }
            if (desc.bc_z_plus == kBcLk) {
                if (desc.lk_impedance_z_plus[0] > 0.0)
                    D_ugug(dof_ux[static_cast<size_t>(nz - 1)], dof_ux[static_cast<size_t>(nz - 1)]) += Complex(desc.lk_impedance_z_plus[0] * area_xy, 0.0);
                if (desc.lk_impedance_z_plus[1] > 0.0)
                    D_ugug(dof_uy[static_cast<size_t>(nz - 1)], dof_uy[static_cast<size_t>(nz - 1)]) += Complex(desc.lk_impedance_z_plus[1] * area_xy, 0.0);
                if (desc.lk_impedance_z_plus[2] > 0.0 && dof_uz[static_cast<size_t>(nz)] >= 0)
                    D_ugug(dof_uz[static_cast<size_t>(nz)], dof_uz[static_cast<size_t>(nz)]) += Complex(desc.lk_impedance_z_plus[2] * area_xy, 0.0);
            }
        }
    }

    /* ------------------------------------------------------------------------
     * 5C. Per-Cell Elastic Normal, xy-Edge Shear, Off-Diag Anisotropy,
     *     Magnetocrystalline Anisotropy, Mel0, K_qu, & Melcher Rotation K_uu^rot
     * ------------------------------------------------------------------------ */
    std::vector<std::array<LinExpr, 6>> layer_cell_eps(
        (include_mech && piezo_desc != nullptr) ? static_cast<size_t>(nz) : 0u);
    for (int k = 0; k < nz; ++k) {
        const auto &L = desc.layers[k];
        const int f = q_pair_of_layer[static_cast<size_t>(k)];

        /* Cell strain & rotation linear expressions in [0, n_u + n_g) */
        std::array<LinExpr, 6> cell_eps;
        std::array<LinExpr, 3> cell_rot;
        if (include_mech) {
            cell_eps[0] = {{dof_ux[static_cast<size_t>(k)], d_x}};
            cell_eps[1] = {{dof_uy[static_cast<size_t>(k)], d_y}};
            const int j_top = periodic_z ? ((k + 1) % nz) : (k + 1);
            const Complex ph_top = (periodic_z && k == nz - 1) ? kz_phase_plus : Complex(1.0, 0.0);
            const int uz_bot = (dof_uz_plus[static_cast<size_t>(k)] >= 0)
                                   ? dof_uz_plus[static_cast<size_t>(k)]
                                   : dof_uz[static_cast<size_t>(k)];
            if (uz_bot >= 0) {
                cell_eps[2].push_back({uz_bot, Complex(-inv_dz, 0.0)});
            }
            if (dof_uz[static_cast<size_t>(j_top)] >= 0) {
                cell_eps[2].push_back({dof_uz[static_cast<size_t>(j_top)], Complex(+inv_dz, 0.0) * ph_top});
            }

            /* xy-edge shear & cell-centered xy shear/rotation */
            LinExpr edge_gxy = {
                {dof_ux[static_cast<size_t>(k)], d_y},
                {dof_uy[static_cast<size_t>(k)], d_x},
            };
            const double c66 = L.c_voigt_lab[5 * 6 + 5];
            const double e66 = L.eta_kv_voigt_lab[5 * 6 + 5] + L.beta_k_s * c66;
            add_outer_herm(K_ugug, Complex(vc * c66, 0.0), edge_gxy, edge_gxy);
            if (e66 > 0.0) {
                add_outer_herm(D_ugug, Complex(vc * e66, 0.0), edge_gxy, edge_gxy);
            }

            const double mu_xy = mu_x * mu_y;
            cell_eps[5] = {
                {dof_ux[static_cast<size_t>(k)], mu_xy * d_y},
                {dof_uy[static_cast<size_t>(k)], mu_xy * d_x},
            };
            cell_rot[2] = {
                {dof_ux[static_cast<size_t>(k)], +0.5 * mu_xy * d_y},
                {dof_uy[static_cast<size_t>(k)], -0.5 * mu_xy * d_x},
            };

            auto add_scaled = [](LinExpr &dst, const LinExpr &src, Complex scale) {
                for (const auto &t : src) dst.push_back({t.dof, t.coeff * scale});
            };
            /* Cell-centered yz & xz shear and rotation: 0.5 * mu_{y,x} * (edge[k] + ph_top * edge[j_top]) */
            add_scaled(cell_eps[3], edge_gyz[static_cast<size_t>(k)], Complex(0.5 * mu_y, 0.0));
            add_scaled(cell_eps[3], edge_gyz[static_cast<size_t>(j_top)], Complex(0.5 * mu_y, 0.0) * ph_top);
            add_scaled(cell_rot[0], edge_oyz[static_cast<size_t>(k)], Complex(0.5 * mu_y, 0.0));
            add_scaled(cell_rot[0], edge_oyz[static_cast<size_t>(j_top)], Complex(0.5 * mu_y, 0.0) * ph_top);

            add_scaled(cell_eps[4], edge_gxz[static_cast<size_t>(k)], Complex(0.5 * mu_x, 0.0));
            add_scaled(cell_eps[4], edge_gxz[static_cast<size_t>(j_top)], Complex(0.5 * mu_x, 0.0) * ph_top);
            add_scaled(cell_rot[1], edge_oxz[static_cast<size_t>(k)], Complex(0.5 * mu_x, 0.0));
            add_scaled(cell_rot[1], edge_oxz[static_cast<size_t>(j_top)], Complex(0.5 * mu_x, 0.0) * ph_top);

            if (!layer_cell_eps.empty()) {
                layer_cell_eps[static_cast<size_t>(k)] = cell_eps;
            }

            /* Normal 3x3 elastic stiffness & KV/Rayleigh damping + off-diagonal Delta C_anis */
            for (int I = 0; I < 6; ++I) {
                for (int J = 0; J < 6; ++J) {
                    if (I >= 3 && I == J) continue; /* diagonal shears live on edges */
                    const double cij = L.c_voigt_lab[I * 6 + J];
                    const double eij = L.eta_kv_voigt_lab[I * 6 + J] + L.beta_k_s * cij;
                    if (cij != 0.0) {
                        add_outer_herm(K_ugug, Complex(vc * cij, 0.0), cell_eps[static_cast<size_t>(I)], cell_eps[static_cast<size_t>(J)]);
                    }
                    if (eij != 0.0) {
                        add_outer_herm(D_ugug, Complex(vc * eij, 0.0), cell_eps[static_cast<size_t>(I)], cell_eps[static_cast<size_t>(J)]);
                    }
                }
            }
        }

        if (f < 0) continue;

        /* Magnetic anisotropy (with exact static lattice rotation rot0 pullback when enabled) + Melcher rotation */
        AnisotropyGradHess ani{};
        eval_anisotropy_grad_hess_with_rot0(
            L.has_uniaxial != 0u, L.ku1_j_m3, L.ku2_j_m3, L.anis_u,
            L.has_cubic != 0u, L.kc1_j_m3, L.kc2_j_m3, L.kc3_j_m3,
            L.cubic_c1, L.cubic_c2, L.cubic_c3,
            L.aniso_ref_stress_free != 0u, L.delta_kc1_ms_j_m3, L.crystal_rot_row_major,
            L.include_rotation != 0u, L.rot0_xyz,
            m0_list[static_cast<size_t>(k)].data(), ani);

        double A_ani[2][2]{};
        double G_qw[2][3]{};
        double K_ww[3][3]{};
        eval_melcher_rotation_tensors(
            ani, m0_list[static_cast<size_t>(k)].data(),
            e1_list[static_cast<size_t>(k)].data(), e2_list[static_cast<size_t>(k)].data(),
            A_ani, G_qw, K_ww);

        const int r0 = 2 * f;
        for (int a = 0; a < 2; ++a) {
            for (int b = 0; b < 2; ++b) {
                K_qq(r0 + a, r0 + b) += Complex(vc * A_ani[a][b], 0.0);
            }
        }

        /* Disjoint static magnetoelastic pre-stress K_qq^{mel,0}(m0, eps0) + dynamic G_qu */
        double kqq_mel0[2][2]{};
        double G_qu[2][6]{};
        eval_mel_local_derivatives(
            L.mel_law_kind, L.b1_pa, L.b2_pa, L.b3_pa, L.b4_pa, L.iso_b_pa,
            L.crystal_rot_row_major,
            m0_list[static_cast<size_t>(k)].data(),
            e1_list[static_cast<size_t>(k)].data(),
            e2_list[static_cast<size_t>(k)].data(),
            L.eps0_voigt, kqq_mel0, G_qu);

        for (int a = 0; a < 2; ++a) {
            for (int b = 0; b < 2; ++b) {
                K_qq(r0 + a, r0 + b) += Complex(vc * kqq_mel0[a][b], 0.0);
            }
        }

        if (include_mech) {
            /* Symmetric magnetoelastic coupling K_qu += Vc * sum_I G_qu[a][I] * cell_eps[I] */
            for (int a = 0; a < 2; ++a) {
                for (int I = 0; I < 6; ++I) {
                    const double gval = vc * G_qu[a][I];
                    if (gval == 0.0) continue;
                    for (const auto &t : cell_eps[static_cast<size_t>(I)]) {
                        K_qug(r0 + a, t.dof) += Complex(gval, 0.0) * t.coeff;
                    }
                }
            }
            /* Melcher-Bonsall rotational coupling K_qu^rot and rotational stiffness K_uu^rot */
            if (L.include_rotation != 0u) {
                for (int a = 0; a < 2; ++a) {
                    for (int p_idx = 0; p_idx < 3; ++p_idx) {
                        const double gw = vc * G_qw[a][p_idx];
                        if (gw == 0.0) continue;
                        for (const auto &t : cell_rot[static_cast<size_t>(p_idx)]) {
                            K_qug(r0 + a, t.dof) += Complex(gw, 0.0) * t.coeff;
                        }
                    }
                }
                if (include_krot) {
                    for (int p_idx = 0; p_idx < 3; ++p_idx) {
                        for (int q_idx = 0; q_idx < 3; ++q_idx) {
                            const double kw = vc * K_ww[p_idx][q_idx];
                            if (kw == 0.0) continue;
                            add_outer_herm(K_ugug, Complex(kw, 0.0),
                                           cell_rot[static_cast<size_t>(p_idx)],
                                           cell_rot[static_cast<size_t>(q_idx)]);
                        }
                    }
                }
            }
        }

        /* PR 2 (v2.1) Pillar 2: Nanson surface-tilt shape-anisotropy coupling */
        if (v21_layers != nullptr && (*v21_layers)[static_cast<size_t>(k)].shape) {
            const double *n0 = (*v21_layers)[static_cast<size_t>(k)].n0;
            double kqq_sh[2][2]{}, gqs_sh[2][3]{}, kss_sh[3][3]{};
            eval_shape_rotation_spectral_tensors(
                L.ms_a_m, n0,
                m0_list[static_cast<size_t>(k)].data(),
                e1_list[static_cast<size_t>(k)].data(),
                e2_list[static_cast<size_t>(k)].data(),
                L.eps0_voigt, L.rot0_xyz,
                kqq_sh, gqs_sh, kss_sh);
            for (int a = 0; a < 2; ++a) {
                for (int b = 0; b < 2; ++b) {
                    K_qq(r0 + a, r0 + b) += Complex(vc * kqq_sh[a][b], 0.0);
                }
            }
            if (include_mech) {
                auto add_scaled_real = [](LinExpr &dst, const LinExpr &src, double sc) {
                    if (sc == 0.0) return;
                    for (const auto &t : src) dst.push_back({t.dof, t.coeff * sc});
                };
                /* delta_G[i][j] = delta_eps_{ij} + delta_omega_{ij} -> gtn[j] = sum_i delta_G[i][j] * n0[i] */
                std::array<LinExpr, 3> gtn;
                /* j = 0: G00*n0 + G10*n1 + G20*n2 */
                add_scaled_real(gtn[0], cell_eps[0], n0[0]);
                add_scaled_real(gtn[0], cell_eps[5], 0.5 * n0[1]);
                add_scaled_real(gtn[0], cell_rot[2], -n0[1]);
                add_scaled_real(gtn[0], cell_eps[4], 0.5 * n0[2]);
                add_scaled_real(gtn[0], cell_rot[1], -n0[2]);
                /* j = 1: G01*n0 + G11*n1 + G21*n2 */
                add_scaled_real(gtn[1], cell_eps[5], 0.5 * n0[0]);
                add_scaled_real(gtn[1], cell_rot[2], +n0[0]);
                add_scaled_real(gtn[1], cell_eps[1], n0[1]);
                add_scaled_real(gtn[1], cell_eps[3], 0.5 * n0[2]);
                add_scaled_real(gtn[1], cell_rot[0], -n0[2]);
                /* j = 2: G02*n0 + G12*n1 + G22*n2 */
                add_scaled_real(gtn[2], cell_eps[4], 0.5 * n0[0]);
                add_scaled_real(gtn[2], cell_rot[1], +n0[0]);
                add_scaled_real(gtn[2], cell_eps[3], 0.5 * n0[1]);
                add_scaled_real(gtn[2], cell_rot[0], +n0[1]);
                add_scaled_real(gtn[2], cell_eps[2], n0[2]);

                LinExpr gtn_dot_n0;
                for (int j = 0; j < 3; ++j) add_scaled_real(gtn_dot_n0, gtn[static_cast<size_t>(j)], n0[j]);
                std::array<LinExpr, 3> B_s;
                for (int j = 0; j < 3; ++j) {
                    add_scaled_real(B_s[static_cast<size_t>(j)], gtn[static_cast<size_t>(j)], -1.0);
                    add_scaled_real(B_s[static_cast<size_t>(j)], gtn_dot_n0, +n0[j]);
                }

                for (int a = 0; a < 2; ++a) {
                    for (int j = 0; j < 3; ++j) {
                        const double gv = vc * gqs_sh[a][j];
                        if (gv == 0.0) continue;
                        for (const auto &t : B_s[static_cast<size_t>(j)]) {
                            K_qug(r0 + a, t.dof) += Complex(gv, 0.0) * t.coeff;
                        }
                    }
                }
                /* Always assemble K_uu^shape (variational second variation of e_shape) */
                for (int i = 0; i < 3; ++i) {
                    for (int j = 0; j < 3; ++j) {
                        const double kv = vc * kss_sh[i][j];
                        if (kv == 0.0) continue;
                        add_outer_herm(K_ugug, Complex(kv, 0.0),
                                       B_s[static_cast<size_t>(i)],
                                       B_s[static_cast<size_t>(j)]);
                    }
                }
            }
        }

        /* PR 2 (v2.1) Pillar 1: Barnett gyromagnetic / EdH Hermitian PSD Rayleigh block */
        if (include_mech && v21_layers != nullptr &&
            (*v21_layers)[static_cast<size_t>(k)].barnett && L.alpha_llg > 0.0) {
            const double w_bar = p.c_k_per_fm[static_cast<size_t>(f)] * L.alpha_llg;
            const double v_bar[2][3] = {
                {-e2_list[static_cast<size_t>(k)][0], -e2_list[static_cast<size_t>(k)][1], -e2_list[static_cast<size_t>(k)][2]},
                {+e1_list[static_cast<size_t>(k)][0], +e1_list[static_cast<size_t>(k)][1], +e1_list[static_cast<size_t>(k)][2]},
            };
            for (int a = 0; a < 2; ++a) {
                LinExpr L_bar;
                const double s0 = -v_bar[a][0];
                const double s1 = +v_bar[a][1];
                const double s2 = -v_bar[a][2];
                if (s0 != 0.0) for (const auto &t : cell_rot[0]) L_bar.push_back({t.dof, t.coeff * s0});
                if (s1 != 0.0) for (const auto &t : cell_rot[1]) L_bar.push_back({t.dof, t.coeff * s1});
                if (s2 != 0.0) for (const auto &t : cell_rot[2]) L_bar.push_back({t.dof, t.coeff * s2});
                for (const auto &t : L_bar) {
                    D_qug(r0 + a, t.dof) += Complex(w_bar, 0.0) * t.coeff;
                }
                add_outer_herm(D_ugug, Complex(w_bar, 0.0), L_bar, L_bar);
            }
            has_barnett_d = true;
        }
    }

    /* ------------------------------------------------------------------------
     * 5C-bis. Track B1: 1D-z Coupled Piezoelectric Electrostatic Schur Complement
     *   Eliminates phi BEFORE Step 5D ghost shear elimination so free-surface
     *   total shear traction T_xz = C^E eps - e^T E = 0 is enforced exactly!
     *   Supports Grounded (phi=0), OpenCircuit (D_z=0), and VacuumHalfSpace
     *   (D_n = +eps_0 |k_par| phi on exterior z- / z+ faces).
     * ------------------------------------------------------------------------ */
    if (include_mech && piezo_desc != nullptr) {
        if (piezo_desc->abi_version != FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 ||
            piezo_desc->struct_size < sizeof(fullmag_fdm_floquet_1d_piezo_desc_v1)) {
            err_out = "assemble_floquet_1d_pencil: piezo_desc ABI version or struct_size mismatch";
            return false;
        }
        if (piezo_desc->layer_count != static_cast<uint32_t>(nz) || piezo_desc->layers == nullptr) {
            err_out = "assemble_floquet_1d_pencil: piezo layer_count mismatch or null layers";
            return false;
        }
        if (piezo_desc->electric_bc_z_minus > FULLMAG_FDM_ELECTRIC_BC_VACUUM_HALFSPACE ||
            piezo_desc->electric_bc_z_plus > FULLMAG_FDM_ELECTRIC_BC_VACUUM_HALFSPACE) {
            err_out = "assemble_floquet_1d_pencil: unsupported 1D Floquet electric BC code";
            return false;
        }

        auto is_grounded_bc = [](uint32_t bc_kind) -> bool {
            return bc_kind == FULLMAG_FDM_ELECTRIC_BC_GROUNDED ||
                   bc_kind == FULLMAG_FDM_ELECTRIC_BC_DIRICHLET_POTENTIAL ||
                   bc_kind == FULLMAG_FDM_ELECTRIC_BC_IDT_VOLTAGE;
        };

        std::vector<int> layer_to_pdof(static_cast<size_t>(nz), -1);
        std::vector<double> layer_eps_s(static_cast<size_t>(nz) * 9u, 0.0);
        int n_pcell = 0;
        for (int k = 0; k < nz; ++k) {
            const auto &pl = piezo_desc->layers[k];
            if (pl.piezo_active == 0u) continue;
            for (int i = 0; i < 18; ++i) {
                if (!std::isfinite(pl.e_voigt_lab_c_m2[i])) {
                    err_out = "assemble_floquet_1d_pencil: non-finite piezoelectric e_voigt_lab_c_m2";
                    return false;
                }
            }
            double eps_m[3][3]{};
            piezo_common::unpack_eps_s_upper(pl.epsilon_s_lab_upper, eps_m);
            if (!piezo_common::is_spd_3x3(eps_m)) {
                err_out = "invalid_piezoelectric_permittivity_not_spd: 1D Floquet permittivity must be strictly SPD";
                return false;
            }
            for (int r = 0; r < 3; ++r)
                for (int c = 0; c < 3; ++c)
                    layer_eps_s[static_cast<size_t>(k) * 9u + static_cast<size_t>(3 * r + c)] = eps_m[r][c];
            layer_to_pdof[static_cast<size_t>(k)] = n_pcell++;
        }

        if (n_pcell > 0) {
            std::vector<int> bot_face_dof(static_cast<size_t>(nz), -1);
            std::vector<int> top_face_dof(static_cast<size_t>(nz), -1);
            std::vector<uint8_t> layer_has_ground(static_cast<size_t>(nz), 0u);
            std::vector<int> vac_face_dofs;
            int next_pdof = n_pcell;

            for (int k = 0; k < nz; ++k) {
                if (layer_to_pdof[static_cast<size_t>(k)] < 0) continue;
                /* Bottom face (z-) of piezo cell k */
                const int km = (k > 0) ? (k - 1) : (periodic_z ? (nz - 1) : -1);
                if (km < 0 || layer_to_pdof[static_cast<size_t>(km)] < 0) {
                    const bool is_ext_bot = (!periodic_z && k == 0);
                    if (is_ext_bot && is_grounded_bc(piezo_desc->electric_bc_z_minus)) {
                        layer_has_ground[static_cast<size_t>(k)] = 1u;
                    } else {
                        const int fd = next_pdof++;
                        bot_face_dof[static_cast<size_t>(k)] = fd;
                        if (is_ext_bot && piezo_desc->electric_bc_z_minus == FULLMAG_FDM_ELECTRIC_BC_VACUUM_HALFSPACE) {
                            vac_face_dofs.push_back(fd);
                        }
                    }
                }
                /* Top face (z+) of piezo cell k */
                const int kp = (k + 1 < nz) ? (k + 1) : (periodic_z ? 0 : -1);
                if (kp < 0 || layer_to_pdof[static_cast<size_t>(kp)] < 0) {
                    const bool is_ext_top = (!periodic_z && k == nz - 1);
                    if (is_ext_top && is_grounded_bc(piezo_desc->electric_bc_z_plus)) {
                        layer_has_ground[static_cast<size_t>(k)] = 1u;
                    } else {
                        const int fd = next_pdof++;
                        top_face_dof[static_cast<size_t>(k)] = fd;
                        if (is_ext_top && piezo_desc->electric_bc_z_plus == FULLMAG_FDM_ELECTRIC_BC_VACUUM_HALFSPACE) {
                            vac_face_dofs.push_back(fd);
                        }
                    }
                }
            }

            const int n_phi = next_pdof;
            DenseCMat K_pp(n_phi, n_phi);
            DenseCMat K_p_ug(n_phi, n_ug);

            for (int k = 0; k < nz; ++k) {
                const int pd = layer_to_pdof[static_cast<size_t>(k)];
                if (pd < 0) continue;
                const auto &pl = piezo_desc->layers[k];
                const double *em = &layer_eps_s[static_cast<size_t>(k) * 9u];
                const double e_self_zz = em[8];

                for (int side = 0; side < 2; ++side) {
                    LinExpr gz;
                    if (side == 0) {
                        const int km = (k > 0) ? (k - 1) : (periodic_z ? (nz - 1) : -1);
                        if (km >= 0 && layer_to_pdof[static_cast<size_t>(km)] >= 0) {
                            const Complex ph_m = (periodic_z && k == 0) ? kz_phase_minus : Complex(1.0, 0.0);
                            const double e_nb_zz = layer_eps_s[static_cast<size_t>(km) * 9u + 8u];
                            const double w_side = (2.0 * e_nb_zz) / (e_self_zz + e_nb_zz);
                            gz.push_back({pd, Complex(+w_side * inv_dz, 0.0)});
                            gz.push_back({layer_to_pdof[static_cast<size_t>(km)], Complex(-w_side * inv_dz, 0.0) * ph_m});
                        } else if (bot_face_dof[static_cast<size_t>(k)] >= 0) {
                            gz.push_back({pd, Complex(+2.0 * inv_dz, 0.0)});
                            gz.push_back({bot_face_dof[static_cast<size_t>(k)], Complex(-2.0 * inv_dz, 0.0)});
                        } else {
                            gz.push_back({pd, Complex(+2.0 * inv_dz, 0.0)});
                        }
                    } else {
                        const int kp = (k + 1 < nz) ? (k + 1) : (periodic_z ? 0 : -1);
                        if (kp >= 0 && layer_to_pdof[static_cast<size_t>(kp)] >= 0) {
                            const Complex ph_p = (periodic_z && k == nz - 1) ? kz_phase_plus : Complex(1.0, 0.0);
                            const double e_nb_zz = layer_eps_s[static_cast<size_t>(kp) * 9u + 8u];
                            const double w_side = (2.0 * e_nb_zz) / (e_self_zz + e_nb_zz);
                            gz.push_back({layer_to_pdof[static_cast<size_t>(kp)], Complex(+w_side * inv_dz, 0.0) * ph_p});
                            gz.push_back({pd, Complex(-w_side * inv_dz, 0.0)});
                        } else if (top_face_dof[static_cast<size_t>(k)] >= 0) {
                            gz.push_back({top_face_dof[static_cast<size_t>(k)], Complex(+2.0 * inv_dz, 0.0)});
                            gz.push_back({pd, Complex(-2.0 * inv_dz, 0.0)});
                        } else {
                            gz.push_back({pd, Complex(-2.0 * inv_dz, 0.0)});
                        }
                    }

                    const std::array<LinExpr, 3> g_vec = {
                        LinExpr{{pd, d_x}},
                        LinExpr{{pd, d_y}},
                        gz,
                    };
                    const double half_vc = 0.5 * vc;
                    for (int a = 0; a < 3; ++a) {
                        for (int b = 0; b < 3; ++b) {
                            const double eab = em[3 * a + b];
                            if (eab != 0.0) {
                                add_outer_herm(K_pp, Complex(half_vc * eab, 0.0),
                                               g_vec[static_cast<size_t>(a)], g_vec[static_cast<size_t>(b)]);
                            }
                        }
                        for (int I = 0; I < 6; ++I) {
                            const double eaI = pl.e_voigt_lab_c_m2[a * 6 + I];
                            if (eaI == 0.0) continue;
                            const double w = half_vc * eaI;
                            for (const auto &tp : g_vec[static_cast<size_t>(a)]) {
                                for (const auto &tu : layer_cell_eps[static_cast<size_t>(k)][static_cast<size_t>(I)]) {
                                    K_p_ug.add(tp.dof, tu.dof, w * std::conj(tp.coeff) * tu.coeff);
                                }
                            }
                        }
                    }
                }
            }

            /* Exact vacuum half-space Dirichlet-to-Neumann impedance: D_n = +eps_0 * |k_par| * phi_face */
            const double k_par = std::hypot(kx, ky);
            if (!vac_face_dofs.empty() && k_par > 0.0) {
                const double y_vac = piezo_common::kEps0 * k_par * dx * dy;
                for (int fd : vac_face_dofs) {
                    K_pp(fd, fd) += Complex(y_vac, 0.0);
                }
            }

            /* Gauge-pin constant potential nullspace on any floating component at k_par == 0 */
            if (k_par <= 1.0e-30 && (!periodic_z || std::fabs(std::remainder(kz * static_cast<double>(nz) * dz, kTwoPi)) <= 1.0e-14)) {
                std::vector<uint8_t> vis(static_cast<size_t>(nz), 0u);
                for (int k0 = 0; k0 < nz; ++k0) {
                    if (layer_to_pdof[static_cast<size_t>(k0)] < 0 || vis[static_cast<size_t>(k0)] != 0u) continue;
                    std::vector<int> comp;
                    bool has_gnd = false;
                    std::vector<int> q_bfs = {k0};
                    vis[static_cast<size_t>(k0)] = 1u;
                    for (size_t qi = 0; qi < q_bfs.size(); ++qi) {
                        const int cur = q_bfs[qi];
                        comp.push_back(cur);
                        if (layer_has_ground[static_cast<size_t>(cur)] != 0u) has_gnd = true;
                        const int nbs[2] = {
                            (cur > 0) ? (cur - 1) : (periodic_z ? (nz - 1) : -1),
                            (cur + 1 < nz) ? (cur + 1) : (periodic_z ? 0 : -1),
                        };
                        for (int nb : nbs) {
                            if (nb >= 0 && layer_to_pdof[static_cast<size_t>(nb)] >= 0 && vis[static_cast<size_t>(nb)] == 0u) {
                                vis[static_cast<size_t>(nb)] = 1u;
                                q_bfs.push_back(nb);
                            }
                        }
                    }
                    if (!has_gnd && !comp.empty()) {
                        const int pin = layer_to_pdof[static_cast<size_t>(comp[0])];
                        for (int c = 0; c < n_phi; ++c) {
                            K_pp(pin, c) = Complex(0.0, 0.0);
                            K_pp(c, pin) = Complex(0.0, 0.0);
                        }
                        K_pp(pin, pin) = Complex(1.0, 0.0);
                        for (int c = 0; c < n_ug; ++c) K_p_ug(pin, c) = Complex(0.0, 0.0);
                    }
                }
            }

            /* Enforce exact Hermiticity and symmetrically equilibrate K_pp before Schur solve */
            std::vector<double> inv_sqrt_d(static_cast<size_t>(n_phi), 1.0);
            for (int i = 0; i < n_phi; ++i) {
                const double d_ii = K_pp(i, i).real();
                if (!(d_ii > 0.0) || !std::isfinite(d_ii)) {
                    err_out = "assemble_floquet_1d_pencil: singular piezoelectric K_{phi,phi} diagonal";
                    return false;
                }
                inv_sqrt_d[static_cast<size_t>(i)] = 1.0 / std::sqrt(d_ii);
            }
            DenseCMat K_pp_eq(n_phi, n_phi);
            for (int i = 0; i < n_phi; ++i) {
                K_pp_eq(i, i) = Complex(1.0, 0.0);
                for (int j = i + 1; j < n_phi; ++j) {
                    const Complex avg = 0.5 * (K_pp(i, j) + std::conj(K_pp(j, i))) *
                                        (inv_sqrt_d[static_cast<size_t>(i)] * inv_sqrt_d[static_cast<size_t>(j)]);
                    K_pp_eq(i, j) = avg;
                    K_pp_eq(j, i) = std::conj(avg);
                }
            }
            DenseCMat K_p_ug_eq(n_phi, n_ug);
            for (int r = 0; r < n_phi; ++r) {
                const double sr = inv_sqrt_d[static_cast<size_t>(r)];
                for (int c = 0; c < n_ug; ++c) {
                    K_p_ug_eq(r, c) = K_p_ug(r, c) * sr;
                }
            }
            DenseCMat X_p_ug = K_p_ug_eq;
            if (!solve_small_complex_system(K_pp_eq, X_p_ug)) {
                err_out = "assemble_floquet_1d_pencil: singular piezoelectric electrostatic stiffness K_{phi,phi}";
                return false;
            }
            for (int r = 0; r < n_ug; ++r) {
                for (int c = 0; c < n_ug; ++c) {
                    Complex s(0.0, 0.0);
                    for (int p_idx = 0; p_idx < n_phi; ++p_idx) {
                        s += std::conj(K_p_ug_eq(p_idx, r)) * X_p_ug(p_idx, c);
                    }
                    K_ugug(r, c) += s;
                }
            }
        }
    }

    /* ------------------------------------------------------------------------
     * 5D. Exact Partitioning of Free-Surface Boundary Ghost Variables g:
     *   - Standard path (!has_barnett_d): lossless ghost DOFs -> static Schur,
     *     viscous ghost DOFs (D_gg != 0 from KV/Rayleigh-beta) -> retained.
     *   - Barnett path (has_barnett_d && n_g > 0): unitary Hermitian Jacobi split
     *     D_gg = Q * diag(lam) * Q^H so any rank-deficient Barnett subspace (e.g.
     *     tilted in-plane m0 with eta_KV = 0) goes to exact static Schur while the
     *     active dissipative subspace has strictly SPD D_vv > 0!
     * ------------------------------------------------------------------------ */
    p.has_barnett_d = has_barnett_d;
    p.D_qu = DenseCMat(n_q, n_u);
    if (has_barnett_d) {
        for (int r = 0; r < n_q; ++r)
            for (int c = 0; c < n_u; ++c)
                p.D_qu(r, c) = D_qug(r, c);
    }

    if ((has_barnett_d || has_v22_seams) && n_g > 0) {
        DenseCMat D_gg_raw(n_g, n_g);
        for (int i = 0; i < n_g; ++i) {
            for (int j = 0; j < n_g; ++j) {
                D_gg_raw(i, j) = D_ugug(n_u + i, n_u + j);
            }
        }
        std::vector<double> eig_g;
        DenseCMat Q_g;
        hermitian_jacobi_eigen_small(D_gg_raw, eig_g, Q_g);
        double lam_max = 0.0;
        for (double ev : eig_g) lam_max = std::max(lam_max, ev);
        const double active_tol = (lam_max > 0.0) ? (1.0e-14 * lam_max) : 0.0;

        std::vector<int> s_cols, v_cols;
        for (int i = 0; i < n_g; ++i) {
            if (lam_max > 0.0 && eig_g[static_cast<size_t>(i)] > active_tol) {
                v_cols.push_back(i);
            } else {
                s_cols.push_back(i);
            }
        }
        const int n_gs = static_cast<int>(s_cols.size());
        const int n_gv = static_cast<int>(v_cols.size());
        p.n_g_visc = n_gv;

        DenseCMat Q_s(n_g, n_gs), Q_v(n_g, n_gv);
        for (int r = 0; r < n_g; ++r) {
            for (int c = 0; c < n_gs; ++c) Q_s(r, c) = Q_g(r, s_cols[static_cast<size_t>(c)]);
            for (int c = 0; c < n_gv; ++c) Q_v(r, c) = Q_g(r, v_cols[static_cast<size_t>(c)]);
        }

        p.K_qq = K_qq;
        p.K_qu = DenseCMat(n_q, n_u);
        p.K_uu = DenseCMat(n_u, n_u);
        p.D_uu = DenseCMat(n_u, n_u);
        p.B_qq = B_qq;
        p.K_qg = DenseCMat(n_q, n_gv);
        p.K_ug = DenseCMat(n_u, n_gv);
        p.K_gg = DenseCMat(n_gv, n_gv);
        p.D_qg = DenseCMat(n_q, n_gv);
        p.D_ug = DenseCMat(n_u, n_gv);
        p.D_gg = DenseCMat(n_gv, n_gv);

        for (int r = 0; r < n_q; ++r)
            for (int c = 0; c < n_u; ++c)
                p.K_qu(r, c) = K_qug(r, c);
        for (int r = 0; r < n_u; ++r) {
            for (int c = 0; c < n_u; ++c) {
                p.K_uu(r, c) = K_ugug(r, c);
                p.D_uu(r, c) = D_ugug(r, c);
            }
        }
        /* Rotate dynamic ghost columns by Q_v */
        for (int r = 0; r < n_q; ++r) {
            for (int cv = 0; cv < n_gv; ++cv) {
                Complex sk(0.0, 0.0), sd(0.0, 0.0);
                for (int g = 0; g < n_g; ++g) {
                    sk += K_qug(r, n_u + g) * Q_v(g, cv);
                    sd += D_qug(r, n_u + g) * Q_v(g, cv);
                }
                p.K_qg(r, cv) = sk;
                p.D_qg(r, cv) = sd;
            }
        }
        for (int r = 0; r < n_u; ++r) {
            for (int cv = 0; cv < n_gv; ++cv) {
                Complex sk(0.0, 0.0), sd(0.0, 0.0);
                for (int g = 0; g < n_g; ++g) {
                    sk += K_ugug(r, n_u + g) * Q_v(g, cv);
                    sd += D_ugug(r, n_u + g) * Q_v(g, cv);
                }
                p.K_ug(r, cv) = sk;
                p.D_ug(r, cv) = sd;
            }
        }
        for (int rv = 0; rv < n_gv; ++rv) {
            for (int cv = 0; cv < n_gv; ++cv) {
                Complex sk(0.0, 0.0), sd(0.0, 0.0);
                for (int gi = 0; gi < n_g; ++gi) {
                    const Complex q_r = std::conj(Q_v(gi, rv));
                    for (int gj = 0; gj < n_g; ++gj) {
                        const Complex q_c = Q_v(gj, cv);
                        sk += q_r * K_ugug(n_u + gi, n_u + gj) * q_c;
                        sd += q_r * D_ugug(n_u + gi, n_u + gj) * q_c;
                    }
                }
                p.K_gg(rv, cv) = sk;
                p.D_gg(rv, cv) = sd;
            }
        }

        /* Exact static Schur elimination on rotated lossless subspace Q_s */
        if (n_gs > 0) {
            const int n_rem = n_q + n_u + n_gv;
            DenseCMat K_ss(n_gs, n_gs);
            DenseCMat K_s_rem(n_gs, n_rem);
            for (int rs = 0; rs < n_gs; ++rs) {
                for (int cs = 0; cs < n_gs; ++cs) {
                    Complex sk(0.0, 0.0);
                    for (int gi = 0; gi < n_g; ++gi) {
                        const Complex q_r = std::conj(Q_s(gi, rs));
                        for (int gj = 0; gj < n_g; ++gj) {
                            sk += q_r * K_ugug(n_u + gi, n_u + gj) * Q_s(gj, cs);
                        }
                    }
                    K_ss(rs, cs) = sk;
                }
                for (int c = 0; c < n_q; ++c) {
                    Complex s(0.0, 0.0);
                    for (int gi = 0; gi < n_g; ++gi) s += std::conj(Q_s(gi, rs)) * std::conj(K_qug(c, n_u + gi));
                    K_s_rem(rs, c) = s;
                }
                for (int c = 0; c < n_u; ++c) {
                    Complex s(0.0, 0.0);
                    for (int gi = 0; gi < n_g; ++gi) s += std::conj(Q_s(gi, rs)) * K_ugug(n_u + gi, c);
                    K_s_rem(rs, n_q + c) = s;
                }
                for (int cv = 0; cv < n_gv; ++cv) {
                    Complex s(0.0, 0.0);
                    for (int gi = 0; gi < n_g; ++gi) {
                        const Complex q_r = std::conj(Q_s(gi, rs));
                        for (int gj = 0; gj < n_g; ++gj) {
                            s += q_r * K_ugug(n_u + gi, n_u + gj) * Q_v(gj, cv);
                        }
                    }
                    K_s_rem(rs, n_q + n_u + cv) = s;
                }
            }
            DenseCMat X_s_rem = K_s_rem;
            if (!solve_small_complex_system(K_ss, X_s_rem)) {
                err_out = "assemble_floquet_1d_pencil: singular static boundary ghost block K_ss (v21 rotated)";
                return false;
            }
            for (int r = 0; r < n_q; ++r) {
                for (int c = 0; c < n_q; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, r)) * X_s_rem(g, c);
                    p.K_qq(r, c) -= s;
                }
                for (int c = 0; c < n_u; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, r)) * X_s_rem(g, n_q + c);
                    p.K_qu(r, c) -= s;
                }
                for (int c = 0; c < n_gv; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, r)) * X_s_rem(g, n_q + n_u + c);
                    p.K_qg(r, c) -= s;
                }
            }
            for (int r = 0; r < n_u; ++r) {
                for (int c = 0; c < n_u; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, n_q + r)) * X_s_rem(g, n_q + c);
                    p.K_uu(r, c) -= s;
                }
                for (int c = 0; c < n_gv; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, n_q + r)) * X_s_rem(g, n_q + n_u + c);
                    p.K_ug(r, c) -= s;
                }
            }
            for (int r = 0; r < n_gv; ++r) {
                for (int c = 0; c < n_gv; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, n_q + n_u + r)) * X_s_rem(g, n_q + n_u + c);
                    p.K_gg(r, c) -= s;
                }
            }
        }
    } else {
        std::vector<int> g_static;
        std::vector<int> g_visc;
        for (int i = 0; i < n_g; ++i) {
            double row_d_norm = 0.0;
            for (int j = 0; j < n_ug; ++j) {
                row_d_norm += std::norm(D_ugug(n_u + i, j)) + std::norm(D_ugug(j, n_u + i));
            }
            if (row_d_norm > 0.0) {
                if (D_ugug(n_u + i, n_u + i).real() <= 0.0) {
                    err_out = "assemble_floquet_1d_pencil: boundary ghost viscosity block D_gg has non-positive diagonal "
                              "with nonzero off-diagonal coupling (non-PSD viscosity tensor)";
                    return false;
                }
                g_visc.push_back(i);
            } else {
                g_static.push_back(i);
            }
        }
        const int n_gs = static_cast<int>(g_static.size());
        const int n_gv = static_cast<int>(g_visc.size());
        p.n_g_visc = n_gv;

        p.K_qq = K_qq;
        p.K_qu = DenseCMat(n_q, n_u);
        p.K_uu = DenseCMat(n_u, n_u);
        p.D_uu = DenseCMat(n_u, n_u);
        p.B_qq = B_qq;
        p.K_qg = DenseCMat(n_q, n_gv);
        p.K_ug = DenseCMat(n_u, n_gv);
        p.K_gg = DenseCMat(n_gv, n_gv);
        p.D_qg = DenseCMat(n_q, n_gv);
        p.D_ug = DenseCMat(n_u, n_gv);
        p.D_gg = DenseCMat(n_gv, n_gv);

        for (int r = 0; r < n_q; ++r) {
            for (int c = 0; c < n_u; ++c) p.K_qu(r, c) = K_qug(r, c);
            for (int c = 0; c < n_gv; ++c) p.K_qg(r, c) = K_qug(r, n_u + g_visc[static_cast<size_t>(c)]);
        }
        for (int r = 0; r < n_u; ++r) {
            for (int c = 0; c < n_u; ++c) {
                p.K_uu(r, c) = K_ugug(r, c);
                p.D_uu(r, c) = D_ugug(r, c);
            }
            for (int c = 0; c < n_gv; ++c) {
                const int gc = n_u + g_visc[static_cast<size_t>(c)];
                p.K_ug(r, c) = K_ugug(r, gc);
                p.D_ug(r, c) = D_ugug(r, gc);
            }
        }
        for (int r = 0; r < n_gv; ++r) {
            const int gr = n_u + g_visc[static_cast<size_t>(r)];
            for (int c = 0; c < n_gv; ++c) {
                const int gc = n_u + g_visc[static_cast<size_t>(c)];
                p.K_gg(r, c) = K_ugug(gr, gc);
                p.D_gg(r, c) = D_ugug(gr, gc);
            }
        }

        if (n_gs > 0) {
            const int n_rem = n_q + n_u + n_gv;
            DenseCMat K_ss(n_gs, n_gs);
            DenseCMat K_s_rem(n_gs, n_rem);
            for (int i = 0; i < n_gs; ++i) {
                const int gi = n_u + g_static[static_cast<size_t>(i)];
                for (int j = 0; j < n_gs; ++j) {
                    K_ss(i, j) = K_ugug(gi, n_u + g_static[static_cast<size_t>(j)]);
                }
                for (int c = 0; c < n_q; ++c) K_s_rem(i, c) = std::conj(K_qug(c, gi));
                for (int c = 0; c < n_u; ++c) K_s_rem(i, n_q + c) = K_ugug(gi, c);
                for (int c = 0; c < n_gv; ++c) {
                    K_s_rem(i, n_q + n_u + c) = K_ugug(gi, n_u + g_visc[static_cast<size_t>(c)]);
                }
            }
            DenseCMat X_s_rem = K_s_rem; /* K_ss^{-1} * K_s_rem */
            if (!solve_small_complex_system(K_ss, X_s_rem)) {
                err_out = "assemble_floquet_1d_pencil: singular static boundary ghost block K_ss";
                return false;
            }
            /* Exact Schur complement on K blocks (D rows/cols of g_static are identically zero!) */
            for (int r = 0; r < n_q; ++r) {
                for (int c = 0; c < n_q; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, r)) * X_s_rem(g, c);
                    p.K_qq(r, c) -= s;
                }
                for (int c = 0; c < n_u; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, r)) * X_s_rem(g, n_q + c);
                    p.K_qu(r, c) -= s;
                }
                for (int c = 0; c < n_gv; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, r)) * X_s_rem(g, n_q + n_u + c);
                    p.K_qg(r, c) -= s;
                }
            }
            for (int r = 0; r < n_u; ++r) {
                for (int c = 0; c < n_u; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, n_q + r)) * X_s_rem(g, n_q + c);
                    p.K_uu(r, c) -= s;
                }
                for (int c = 0; c < n_gv; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, n_q + r)) * X_s_rem(g, n_q + n_u + c);
                    p.K_ug(r, c) -= s;
                }
            }
            for (int r = 0; r < n_gv; ++r) {
                for (int c = 0; c < n_gv; ++c) {
                    Complex s(0.0, 0.0);
                    for (int g = 0; g < n_gs; ++g) s += std::conj(K_s_rem(g, n_q + n_u + r)) * X_s_rem(g, n_q + n_u + c);
                    p.K_gg(r, c) -= s;
                }
            }
        }
    }
    const int n_gv = p.n_g_visc;

    /* Enforce exact numerical Hermiticity on K_qq, K_uu, D_uu, K_gg, D_gg */
    for (int i = 0; i < n_q; ++i) {
        p.K_qq(i, i) = Complex(p.K_qq(i, i).real(), 0.0);
        for (int j = i + 1; j < n_q; ++j) {
            const Complex avg = 0.5 * (p.K_qq(i, j) + std::conj(p.K_qq(j, i)));
            p.K_qq(i, j) = avg;
            p.K_qq(j, i) = std::conj(avg);
        }
    }
    for (int i = 0; i < n_u; ++i) {
        p.K_uu(i, i) = Complex(p.K_uu(i, i).real(), 0.0);
        p.D_uu(i, i) = Complex(p.D_uu(i, i).real(), 0.0);
        for (int j = i + 1; j < n_u; ++j) {
            const Complex ka = 0.5 * (p.K_uu(i, j) + std::conj(p.K_uu(j, i)));
            p.K_uu(i, j) = ka;
            p.K_uu(j, i) = std::conj(ka);
            const Complex da = 0.5 * (p.D_uu(i, j) + std::conj(p.D_uu(j, i)));
            p.D_uu(i, j) = da;
            p.D_uu(j, i) = std::conj(da);
        }
    }
    for (int i = 0; i < n_gv; ++i) {
        p.K_gg(i, i) = Complex(p.K_gg(i, i).real(), 0.0);
        p.D_gg(i, i) = Complex(p.D_gg(i, i).real(), 0.0);
        for (int j = i + 1; j < n_gv; ++j) {
            const Complex ka = 0.5 * (p.K_gg(i, j) + std::conj(p.K_gg(j, i)));
            p.K_gg(i, j) = ka;
            p.K_gg(j, i) = std::conj(ka);
            const Complex da = 0.5 * (p.D_gg(i, j) + std::conj(p.D_gg(j, i)));
            p.D_gg(i, j) = da;
            p.D_gg(j, i) = std::conj(da);
        }
    }

    /* ------------------------------------------------------------------------
     * 5E. Congruent Reference Scales (02 §6.3, 03 §3.4.2)
     * ------------------------------------------------------------------------ */
    double w_ref = (desc.target_omega_rad_s > 0.0 && std::isfinite(desc.target_omega_rad_s))
                       ? desc.target_omega_rad_s
                       : 0.0;
    if (w_ref <= 0.0) {
        double w_est = 0.0;
        if (n_q > 0 && p.c_k_per_fm[0] > 0.0) {
            const double kq_scale = p.K_qq.frob_norm() / std::sqrt(static_cast<double>(n_q));
            w_est = std::max(w_est, kq_scale / p.c_k_per_fm[0]);
        }
        if (n_u > 0) {
            const double ku_scale = p.K_uu.frob_norm();
            double mu_scale = 0.0;
            for (double m : p.m_uu_diag) mu_scale += m * m;
            mu_scale = std::sqrt(mu_scale);
            if (ku_scale > 0.0 && mu_scale > 0.0) {
                w_est = std::max(w_est, std::sqrt(ku_scale / mu_scale));
            }
        }
        w_ref = (w_est > 0.0) ? std::clamp(w_est, kTwoPi * 1.0e7, kTwoPi * 1.0e12) : (kTwoPi * 5.0e9);
    }
    p.omega_ref = w_ref;
    if (n_q == 0) {
        p.c_ref = p.rho_ref * vc * w_ref;
        p.e_scale = p.rho_ref * vc * w_ref * w_ref;
        p.u_ref = 1.0;
        p.v_ref = w_ref;
        p.g_ref = 1.0 / dz;
    } else {
        p.c_ref = (mu0_eff * p.ms_ref * vc) / gamma0;
        p.e_scale = p.c_ref * w_ref;
        p.u_ref = std::sqrt((mu0_eff * p.ms_ref) / (gamma0 * p.rho_ref * w_ref));
        p.v_ref = w_ref * p.u_ref;
        p.g_ref = p.u_ref / dz;
    }

    /* Record raw SI vs congruently-scaled block norm ratios for diagnostics */
    double raw_norms[4]{};
    double sc_norms[4]{};
    int cnt = 0;
    if (n_q > 0) {
        const double nkq = p.K_qq.frob_norm();
        if (nkq > 0.0) {
            raw_norms[cnt] = nkq;
            sc_norms[cnt] = nkq / p.e_scale;
            ++cnt;
        }
    }
    if (n_u > 0) {
        const double nku = p.K_uu.frob_norm();
        double nmu = 0.0;
        for (double m : p.m_uu_diag) nmu += m * m;
        nmu = std::sqrt(nmu);
        if (nku > 0.0) {
            raw_norms[cnt] = nku;
            sc_norms[cnt] = (p.u_ref * p.u_ref / p.e_scale) * nku;
            ++cnt;
        }
        if (nmu > 0.0) {
            raw_norms[cnt] = nmu;
            sc_norms[cnt] = (p.v_ref * p.v_ref / p.e_scale) * nmu;
            ++cnt;
        }
    }
    if (cnt >= 2) {
        double rmin = raw_norms[0], rmax = raw_norms[0];
        double smin = sc_norms[0], smax = sc_norms[0];
        for (int i = 1; i < cnt; ++i) {
            rmin = std::min(rmin, raw_norms[i]);
            rmax = std::max(rmax, raw_norms[i]);
            smin = std::min(smin, sc_norms[i]);
            smax = std::max(smax, sc_norms[i]);
        }
        p.raw_si_scale_ratio = (rmin > 0.0) ? (rmax / rmin) : 1.0;
        p.scaled_scale_ratio = (smin > 0.0) ? (smax / smin) : 1.0;
    } else {
        p.raw_si_scale_ratio = 1.0;
        p.scaled_scale_ratio = 1.0;
    }

    return true;
}

/* Build congruently scaled standard eigenproblem matrix A_tilde (size n_tot = n_q + 2*n_u + n_g_visc):
 *   A_tilde * psi_tilde = omega_tilde * psi_tilde,  omega = omega_ref * omega_tilde */
bool build_congruently_scaled_standard_matrix(
    const Floquet1DPencil &p,
    DenseCMat &A_out,
    std::string &err_out)
{
    err_out.clear();
    const int n_q = p.n_q;
    const int n_u = p.n_u;
    const int n_gv = p.n_g_visc;
    const int n_tot = n_q + 2 * n_u + n_gv;
    DenseCMat A(n_tot, n_tot);

    const double inv_e = 1.0 / p.e_scale;
    const double u_ref = p.u_ref;
    const double v_ref = p.v_ref;
    const double g_ref = p.g_ref;
    const double w_ref = p.omega_ref;
    const Complex minus_i(0.0, -1.0);
    const Complex plus_i(0.0, +1.0);

    if (p.has_barnett_d) {
        const int n_qg = n_q + n_gv;
        DenseCMat M_qg(n_qg, n_qg);
        DenseCMat R_qg(n_qg, n_tot);
        const double bqq_sc = w_ref * inv_e;
        const double dqu_sc = w_ref * u_ref * inv_e;
        const double dqg_sc = w_ref * g_ref * inv_e;
        const double dug_sc = w_ref * u_ref * g_ref * inv_e;
        const double dgg_sc = w_ref * g_ref * g_ref * inv_e;
        const double kqu_sc = u_ref * inv_e;
        const double kqg_sc = g_ref * inv_e;
        const double kug_sc = u_ref * g_ref * inv_e;
        const double kgg_sc = g_ref * g_ref * inv_e;

        for (int r = 0; r < n_q; ++r) {
            for (int c = 0; c < n_q; ++c) {
                M_qg(r, c) = p.B_qq(r, c) * bqq_sc;
                R_qg(r, c) = p.K_qq(r, c) * inv_e;
            }
            for (int c = 0; c < n_u; ++c) {
                R_qg(r, n_q + c) = p.K_qu(r, c) * kqu_sc;
                R_qg(r, n_q + n_u + c) = p.D_qu(r, c) * dqu_sc;
            }
            for (int c = 0; c < n_gv; ++c) {
                M_qg(r, n_q + c) = -p.D_qg(r, c) * dqg_sc;
                R_qg(r, n_q + 2 * n_u + c) = p.K_qg(r, c) * kqg_sc;
            }
        }
        for (int r = 0; r < n_gv; ++r) {
            for (int c = 0; c < n_q; ++c) {
                M_qg(n_q + r, c) = -std::conj(p.D_qg(c, r)) * dqg_sc;
                R_qg(n_q + r, c) = std::conj(p.K_qg(c, r)) * kqg_sc;
            }
            for (int c = 0; c < n_u; ++c) {
                R_qg(n_q + r, n_q + c) = std::conj(p.K_ug(c, r)) * kug_sc;
                R_qg(n_q + r, n_q + n_u + c) = std::conj(p.D_ug(c, r)) * dug_sc;
            }
            for (int c = 0; c < n_gv; ++c) {
                M_qg(n_q + r, n_q + c) = -p.D_gg(r, c) * dgg_sc;
                R_qg(n_q + r, n_q + 2 * n_u + c) = p.K_gg(r, c) * kgg_sc;
            }
        }

        DenseCMat QG_op = R_qg;
        if (n_qg > 0 && !solve_small_complex_system(M_qg, QG_op)) {
            err_out = "build_congruently_scaled_standard_matrix: singular Barnett (q, g_visc) operator M_qg";
            return false;
        }
        for (int r = 0; r < n_q; ++r) {
            for (int c = 0; c < n_tot; ++c) A(r, c) = minus_i * QG_op(r, c);
        }
        for (int i = 0; i < n_u; ++i) {
            A(n_q + i, n_q + n_u + i) = minus_i;
        }
        for (int r = 0; r < n_gv; ++r) {
            const int rg = n_q + 2 * n_u + r;
            for (int c = 0; c < n_tot; ++c) A(rg, c) = minus_i * QG_op(n_q + r, c);
        }
        for (int i = 0; i < n_u; ++i) {
            const double m_tilde = (v_ref * v_ref * inv_e) * p.m_uu_diag[static_cast<size_t>(i)];
            const double inv_mt = 1.0 / m_tilde;
            const int rv = n_q + n_u + i;
            for (int c = 0; c < n_tot; ++c) {
                Complex val(0.0, 0.0);
                if (c < n_q) {
                    val = std::conj(p.K_qu(c, i)) * kqu_sc;
                } else if (c < n_q + n_u) {
                    val = p.K_uu(i, c - n_q) * (u_ref * u_ref * inv_e);
                } else if (c < n_q + 2 * n_u) {
                    val = p.D_uu(i, c - n_q - n_u) * (w_ref * u_ref * u_ref * inv_e);
                } else {
                    val = p.K_ug(i, c - n_q - 2 * n_u) * kug_sc;
                }
                for (int q = 0; q < n_q; ++q) {
                    val += (std::conj(p.D_qu(q, i)) * dqu_sc) * QG_op(q, c);
                }
                for (int g = 0; g < n_gv; ++g) {
                    val += (p.D_ug(i, g) * dug_sc) * QG_op(n_q + g, c);
                }
                A(rv, c) = plus_i * (inv_mt * val);
            }
        }
        A_out = std::move(A);
        return true;
    }

    /* 1. Magnetic rows: -i * B_qq_tilde^{-1} * [K_qq_tilde, K_qu_tilde, 0, K_qg_tilde] */
    const int n_fm = n_q / 2;
    for (int f = 0; f < n_fm; ++f) {
        const double b_ratio = p.c_k_per_fm[static_cast<size_t>(f)] / p.c_ref;
        const double al = p.alpha_per_fm[static_cast<size_t>(f)];
        const double inv_det = 1.0 / (b_ratio * (1.0 + al * al));
        /* B_qq_tilde^{-1} = inv_det * [[-alpha, -1], [+1, -alpha]] */
        const double bi00 = -al * inv_det, bi01 = -1.0 * inv_det;
        const double bi10 = +1.0 * inv_det, bi11 = -al * inv_det;
        const int r0 = 2 * f;

        for (int c = 0; c < n_q; ++c) {
            const Complex k0 = p.K_qq(r0 + 0, c) * inv_e;
            const Complex k1 = p.K_qq(r0 + 1, c) * inv_e;
            A(r0 + 0, c) = minus_i * (bi00 * k0 + bi01 * k1);
            A(r0 + 1, c) = minus_i * (bi10 * k0 + bi11 * k1);
        }
        for (int c = 0; c < n_u; ++c) {
            const Complex k0 = p.K_qu(r0 + 0, c) * (u_ref * inv_e);
            const Complex k1 = p.K_qu(r0 + 1, c) * (u_ref * inv_e);
            A(r0 + 0, n_q + c) = minus_i * (bi00 * k0 + bi01 * k1);
            A(r0 + 1, n_q + c) = minus_i * (bi10 * k0 + bi11 * k1);
        }
        for (int c = 0; c < n_gv; ++c) {
            const Complex k0 = p.K_qg(r0 + 0, c) * (g_ref * inv_e);
            const Complex k1 = p.K_qg(r0 + 1, c) * (g_ref * inv_e);
            A(r0 + 0, n_q + 2 * n_u + c) = minus_i * (bi00 * k0 + bi01 * k1);
            A(r0 + 1, n_q + 2 * n_u + c) = minus_i * (bi10 * k0 + bi11 * k1);
        }
    }

    /* 2. Kinematic rows: -i * (I_u * v_tilde) */
    for (int i = 0; i < n_u; ++i) {
        A(n_q + i, n_q + n_u + i) = minus_i;
    }

    /* 3. Optional viscous boundary ghost rows:
     *    lambda_tilde * g_tilde = -D_gg_tilde^{-1} * (K_gq_tilde q + K_gu_tilde u + D_gu_tilde v + K_gg_tilde g)
     *    -> omega_tilde * g_tilde = +i * G_op * [q, u, v, g] */
    DenseCMat G_op(n_gv, n_tot);
    if (n_gv > 0) {
        DenseCMat Dgg_t(n_gv, n_gv);
        DenseCMat R_g(n_gv, n_tot);
        const double dgg_sc = w_ref * g_ref * g_ref * inv_e;
        const double kqg_sc = g_ref * inv_e;
        const double kug_sc = u_ref * g_ref * inv_e;
        const double dug_sc = w_ref * u_ref * g_ref * inv_e;
        const double kgg_sc = g_ref * g_ref * inv_e;
        for (int r = 0; r < n_gv; ++r) {
            for (int c = 0; c < n_gv; ++c) {
                Dgg_t(r, c) = p.D_gg(r, c) * dgg_sc;
                R_g(r, n_q + 2 * n_u + c) = p.K_gg(r, c) * kgg_sc;
            }
            for (int c = 0; c < n_q; ++c) {
                R_g(r, c) = std::conj(p.K_qg(c, r)) * kqg_sc;
            }
            for (int c = 0; c < n_u; ++c) {
                R_g(r, n_q + c) = std::conj(p.K_ug(c, r)) * kug_sc;
                R_g(r, n_q + n_u + c) = std::conj(p.D_ug(c, r)) * dug_sc;
            }
        }
        G_op = R_g;
        if (!solve_small_complex_system(Dgg_t, G_op)) {
            err_out = "build_congruently_scaled_standard_matrix: singular viscous boundary ghost block D_gg";
            return false;
        }
        for (int r = 0; r < n_gv; ++r) {
            const int rg = n_q + 2 * n_u + r;
            for (int c = 0; c < n_tot; ++c) {
                A(rg, c) = plus_i * G_op(r, c);
            }
        }
    }

    /* 4. Momentum rows:
     *    lambda_tilde * M_uu_tilde * v_tilde = -(K_uq q + K_uu u + D_uu v + K_ug g + D_ug (lambda_tilde g))
     *    Substitute lambda_tilde * g = -G_op * [q, u, v, g]:
     *    omega_tilde * v_tilde = +i * M_uu_tilde^{-1} * ([K_uq, K_uu, D_uu, K_ug] - D_ug_tilde * G_op) */
    const double dug_sc = w_ref * u_ref * g_ref * inv_e;
    for (int i = 0; i < n_u; ++i) {
        const double m_tilde = (v_ref * v_ref * inv_e) * p.m_uu_diag[static_cast<size_t>(i)];
        const double inv_mt = 1.0 / m_tilde;
        const int rv = n_q + n_u + i;
        for (int c = 0; c < n_q; ++c) {
            Complex val = std::conj(p.K_qu(c, i)) * (u_ref * inv_e);
            for (int g = 0; g < n_gv; ++g) {
                val -= (p.D_ug(i, g) * dug_sc) * G_op(g, c);
            }
            A(rv, c) = plus_i * (inv_mt * val);
        }
        for (int c = 0; c < n_u; ++c) {
            Complex kuu_t = p.K_uu(i, c) * (u_ref * u_ref * inv_e);
            Complex duu_t = p.D_uu(i, c) * (w_ref * u_ref * u_ref * inv_e);
            for (int g = 0; g < n_gv; ++g) {
                const Complex dug_ig = p.D_ug(i, g) * dug_sc;
                kuu_t -= dug_ig * G_op(g, n_q + c);
                duu_t -= dug_ig * G_op(g, n_q + n_u + c);
            }
            A(rv, n_q + c) = plus_i * (inv_mt * kuu_t);
            A(rv, n_q + n_u + c) = plus_i * (inv_mt * duu_t);
        }
        for (int c = 0; c < n_gv; ++c) {
            Complex kug_t = p.K_ug(i, c) * (u_ref * g_ref * inv_e);
            for (int g = 0; g < n_gv; ++g) {
                kug_t -= (p.D_ug(i, g) * dug_sc) * G_op(g, n_q + 2 * n_u + c);
            }
            A(rv, n_q + 2 * n_u + c) = plus_i * (inv_mt * kug_t);
        }
    }
    A_out = std::move(A);
    return true;
}

struct PencilFrobNorms1D {
    double kqq = 0.0;
    double kqu = 0.0;
    double kqg = 0.0;
    double kuu = 0.0;
    double kug = 0.0;
    double kgg = 0.0;
    double dqu = 0.0;
    double dqg = 0.0;
    double duu = 0.0;
    double dug = 0.0;
    double dgg = 0.0;
    double muu = 0.0;
};

/* Strict 04 §3.4.5 unscaled block residual evaluator (NO hiding weak-sector errors!) */
CertifiedMode1D certify_unscaled_mode_1d(
    const Floquet1DPencil &p,
    Complex omega_rad_s,
    const std::vector<Complex> &q_unscaled,
    const std::vector<Complex> &u_unscaled,
    const std::vector<Complex> &v_unscaled,
    const std::vector<Complex> &g_unscaled,
    const PencilFrobNorms1D &fn)
{
    CertifiedMode1D out{};
    out.omega_rad_s = omega_rad_s;
    out.q = q_unscaled;
    out.u = u_unscaled;
    out.v = v_unscaled;
    out.g = g_unscaled;
    out.q_scaled = q_unscaled;
    out.u_scaled.resize(u_unscaled.size());
    const double inv_u_ref = (p.u_ref > 0.0) ? (1.0 / p.u_ref) : 1.0;
    for (size_t i = 0; i < u_unscaled.size(); ++i) out.u_scaled[i] = u_unscaled[i] * inv_u_ref;

    const int n_q = p.n_q;
    const int n_u = p.n_u;
    const int n_gv = p.n_g_visc;
    const Complex lam = Complex(0.0, 1.0) * omega_rad_s; /* lambda = +i * omega */
    const double abs_w = std::abs(omega_rad_s);

    /* 1. Physical phonon fraction chi_ph in [0, 1] computed strictly AFTER unscaling */
    double e_mag = 0.0;
    if (n_q > 0) {
        e_mag = std::max(0.0, 0.25 * quad_form(p.K_qq, q_unscaled).real());
    }
    double e_pot = 0.0, e_kin = 0.0;
    if (n_u > 0) {
        double ep_raw = quad_form(p.K_uu, u_unscaled).real();
        if (n_gv > 0) {
            const auto kug_g = matvec(p.K_ug, g_unscaled);
            Complex cross(0.0, 0.0);
            for (int i = 0; i < n_u; ++i) cross += std::conj(u_unscaled[static_cast<size_t>(i)]) * kug_g[static_cast<size_t>(i)];
            ep_raw += 2.0 * cross.real() + quad_form(p.K_gg, g_unscaled).real();
        }
        e_pot = std::max(0.0, 0.25 * ep_raw);
        for (int i = 0; i < n_u; ++i) {
            e_kin += 0.25 * p.m_uu_diag[static_cast<size_t>(i)] * std::norm(lam * u_unscaled[static_cast<size_t>(i)]);
        }
    }
    const double e_ph = e_pot + e_kin;
    const double e_tot = e_mag + e_ph;
    out.chi_ph = (e_tot > 0.0) ? std::clamp(e_ph / e_tot, 0.0, 1.0) : 0.0;

    auto block_rel = [](double res_n, double act_n, double coupled_scale) -> double {
        if (coupled_scale > kEpsMinResidual &&
            res_n <= 1.0e-12 * coupled_scale &&
            act_n <= 1.0e-6 * coupled_scale) {
            return res_n / (coupled_scale + kEpsMinResidual);
        }
        return res_n / (act_n + kEpsMinResidual);
    };

    const double q_norm = vec_l2(q_unscaled);
    const double u_norm = vec_l2(u_unscaled);
    const double v_norm = vec_l2(v_unscaled);
    const double g_norm = vec_l2(g_unscaled);

    /* 2. Magnetic block residual: K_qq q + K_qu u + K_qg g - i*omega*B_qq q + i*omega*(D_qu u + D_qg g) = 0 */
    if (n_q > 0) {
        const auto kqq_q = matvec(p.K_qq, q_unscaled);
        const auto bqq_q = matvec(p.B_qq, q_unscaled);
        std::vector<Complex> kqu_u(static_cast<size_t>(n_q), Complex(0.0, 0.0));
        std::vector<Complex> dqu_u(static_cast<size_t>(n_q), Complex(0.0, 0.0));
        if (n_u > 0) {
            kqu_u = matvec(p.K_qu, u_unscaled);
            if (p.has_barnett_d) dqu_u = matvec(p.D_qu, u_unscaled);
        }
        std::vector<Complex> kqg_g(static_cast<size_t>(n_q), Complex(0.0, 0.0));
        std::vector<Complex> dqg_g(static_cast<size_t>(n_q), Complex(0.0, 0.0));
        if (n_gv > 0) {
            kqg_g = matvec(p.K_qg, g_unscaled);
            if (p.has_barnett_d) dqg_g = matvec(p.D_qg, g_unscaled);
        }
        std::vector<Complex> rq(static_cast<size_t>(n_q));
        for (int i = 0; i < n_q; ++i) {
            rq[static_cast<size_t>(i)] = kqq_q[static_cast<size_t>(i)] + kqu_u[static_cast<size_t>(i)] +
                                         kqg_g[static_cast<size_t>(i)] - lam * bqq_q[static_cast<size_t>(i)] +
                                         lam * (dqu_u[static_cast<size_t>(i)] + dqg_g[static_cast<size_t>(i)]);
        }
        const double act_q = vec_l2(kqq_q) + vec_l2(kqu_u) + vec_l2(kqg_g) +
                             abs_w * (vec_l2(bqq_q) + vec_l2(dqu_u) + vec_l2(dqg_g));
        const double csc_q = fn.kqq * q_norm + (fn.kqu + abs_w * fn.dqu) * u_norm +
                             (fn.kqg + abs_w * fn.dqg) * g_norm;
        out.eps_q = block_rel(vec_l2(rq), act_q, csc_q);
    }

    /* 3. Mechanical momentum & kinematic block residuals */
    if (n_u > 0) {
        std::vector<Complex> kuq_q(static_cast<size_t>(n_u), Complex(0.0, 0.0));
        std::vector<Complex> duq_q(static_cast<size_t>(n_u), Complex(0.0, 0.0));
        if (n_q > 0) {
            for (int r = 0; r < n_u; ++r) {
                Complex sk(0.0, 0.0), sd(0.0, 0.0);
                for (int c = 0; c < n_q; ++c) {
                    sk += std::conj(p.K_qu(c, r)) * q_unscaled[static_cast<size_t>(c)];
                    if (p.has_barnett_d) sd += std::conj(p.D_qu(c, r)) * q_unscaled[static_cast<size_t>(c)];
                }
                kuq_q[static_cast<size_t>(r)] = sk;
                duq_q[static_cast<size_t>(r)] = sd;
            }
        }
        const auto kuu_u = matvec(p.K_uu, u_unscaled);
        const auto duu_u = matvec(p.D_uu, u_unscaled);
        std::vector<Complex> kug_g(static_cast<size_t>(n_u), Complex(0.0, 0.0));
        std::vector<Complex> dug_g(static_cast<size_t>(n_u), Complex(0.0, 0.0));
        if (n_gv > 0) {
            kug_g = matvec(p.K_ug, g_unscaled);
            dug_g = matvec(p.D_ug, g_unscaled);
        }
        std::vector<Complex> muu_v(static_cast<size_t>(n_u));
        std::vector<Complex> muu_u(static_cast<size_t>(n_u));
        std::vector<Complex> ru(static_cast<size_t>(n_u));
        std::vector<Complex> rv(static_cast<size_t>(n_u));
        for (int i = 0; i < n_u; ++i) {
            const double m = p.m_uu_diag[static_cast<size_t>(i)];
            muu_v[static_cast<size_t>(i)] = m * v_unscaled[static_cast<size_t>(i)];
            muu_u[static_cast<size_t>(i)] = m * u_unscaled[static_cast<size_t>(i)];
            ru[static_cast<size_t>(i)] = kuq_q[static_cast<size_t>(i)] + kuu_u[static_cast<size_t>(i)] +
                                         kug_g[static_cast<size_t>(i)] + lam * duq_q[static_cast<size_t>(i)] +
                                         lam * duu_u[static_cast<size_t>(i)] +
                                         lam * dug_g[static_cast<size_t>(i)] + lam * muu_v[static_cast<size_t>(i)];
            rv[static_cast<size_t>(i)] = muu_v[static_cast<size_t>(i)] - lam * muu_u[static_cast<size_t>(i)];
        }
        const double act_u = vec_l2(kuq_q) + vec_l2(kuu_u) + vec_l2(kug_g) +
                             abs_w * (vec_l2(duq_q) + vec_l2(duu_u) + vec_l2(dug_g) + vec_l2(muu_v));
        const double csc_u = (fn.kqu + abs_w * fn.dqu) * q_norm + fn.kuu * u_norm + fn.kug * g_norm +
                             abs_w * fn.duu * u_norm + abs_w * fn.dug * g_norm + abs_w * fn.muu * v_norm;
        out.eps_u = block_rel(vec_l2(ru), act_u, csc_u);

        const double act_v = vec_l2(muu_v) + abs_w * vec_l2(muu_u);
        const double csc_v = fn.muu * (v_norm + abs_w * u_norm);
        out.eps_v = block_rel(vec_l2(rv), act_v, csc_v);
    }

    /* 4. Dynamic boundary ghost traction balance residual (when n_g_visc > 0):
     *    K_gq q + K_gu u + K_gg g + i*omega*(D_gq q + D_gu u + D_gg g) = 0 */
    if (n_gv > 0) {
        std::vector<Complex> kgq_q(static_cast<size_t>(n_gv), Complex(0.0, 0.0));
        std::vector<Complex> dgq_q(static_cast<size_t>(n_gv), Complex(0.0, 0.0));
        if (n_q > 0) {
            for (int r = 0; r < n_gv; ++r) {
                Complex sk(0.0, 0.0), sd(0.0, 0.0);
                for (int c = 0; c < n_q; ++c) {
                    sk += std::conj(p.K_qg(c, r)) * q_unscaled[static_cast<size_t>(c)];
                    if (p.has_barnett_d) sd += std::conj(p.D_qg(c, r)) * q_unscaled[static_cast<size_t>(c)];
                }
                kgq_q[static_cast<size_t>(r)] = sk;
                dgq_q[static_cast<size_t>(r)] = sd;
            }
        }
        std::vector<Complex> kgu_u(static_cast<size_t>(n_gv), Complex(0.0, 0.0));
        std::vector<Complex> dgu_u(static_cast<size_t>(n_gv), Complex(0.0, 0.0));
        if (n_u > 0) {
            for (int r = 0; r < n_gv; ++r) {
                Complex sk(0.0, 0.0), sd(0.0, 0.0);
                for (int c = 0; c < n_u; ++c) {
                    sk += std::conj(p.K_ug(c, r)) * u_unscaled[static_cast<size_t>(c)];
                    sd += std::conj(p.D_ug(c, r)) * u_unscaled[static_cast<size_t>(c)];
                }
                kgu_u[static_cast<size_t>(r)] = sk;
                dgu_u[static_cast<size_t>(r)] = sd;
            }
        }
        const auto kgg_g = matvec(p.K_gg, g_unscaled);
        const auto dgg_g = matvec(p.D_gg, g_unscaled);
        std::vector<Complex> rg(static_cast<size_t>(n_gv));
        for (int i = 0; i < n_gv; ++i) {
            rg[static_cast<size_t>(i)] = kgq_q[static_cast<size_t>(i)] + kgu_u[static_cast<size_t>(i)] +
                                         kgg_g[static_cast<size_t>(i)] + lam * dgq_q[static_cast<size_t>(i)] +
                                         lam * dgu_u[static_cast<size_t>(i)] +
                                         lam * dgg_g[static_cast<size_t>(i)];
        }
        const double act_g = vec_l2(kgq_q) + vec_l2(kgu_u) + vec_l2(kgg_g) +
                             abs_w * (vec_l2(dgq_q) + vec_l2(dgu_u) + vec_l2(dgg_g));
        const double csc_g = (fn.kqg + abs_w * fn.dqg) * q_norm + (fn.kug + abs_w * fn.dug) * u_norm +
                             (fn.kgg + abs_w * fn.dgg) * g_norm;
        out.eps_g = block_rel(vec_l2(rg), act_g, csc_g);
    }

    out.max_block_residual = std::max({out.eps_q, out.eps_u, out.eps_v, out.eps_g});
    return out;
}

/* Quadratic-pencil bordered Newton-Raphson eigenpair polisher (1-4 iterations on the exact
 * (n_q + n_u + n_g_visc + 1) complex system T(omega) x = 0 without 1st-order companion conditioning loss).
 * Strictly preserves primary zgeev / cusolverDnXgeev eigenpair identity while recovering full
 * FP64 machine precision for ultra-low-frequency acoustic/Goldstone modes (omega << omega_ref). */
CertifiedMode1D polish_mode_quadratic_newton(
    const Floquet1DPencil &p,
    const CertifiedMode1D &orig,
    const PencilFrobNorms1D &fn)
{
    const int n_q = p.n_q;
    const int n_u = p.n_u;
    const int n_gv = p.n_g_visc;
    const int n_qug = n_q + n_u + n_gv;
    if (n_qug <= 0) return orig;
    const double abs_w0 = std::abs(orig.omega_rad_s);
    if (!std::isfinite(abs_w0) || abs_w0 < 1.0e4) return orig;

    const double u_sc = (p.u_ref > 0.0) ? p.u_ref : 1.0;
    const double g_sc = (p.g_ref > 0.0) ? p.g_ref : 1.0;
    const double inv_e = (p.e_scale > 0.0) ? (1.0 / p.e_scale) : 1.0;
    const double w_loc = abs_w0;

    std::vector<Complex> x(static_cast<size_t>(n_qug), Complex(0.0, 0.0));
    for (int i = 0; i < n_q; ++i) x[static_cast<size_t>(i)] = orig.q[static_cast<size_t>(i)];
    for (int i = 0; i < n_u; ++i) x[static_cast<size_t>(n_q + i)] = orig.u[static_cast<size_t>(i)] / u_sc;
    for (int i = 0; i < n_gv; ++i) x[static_cast<size_t>(n_q + n_u + i)] = orig.g[static_cast<size_t>(i)] / g_sc;
    const double xn0 = vec_l2(x);
    if (xn0 <= 0.0 || !std::isfinite(xn0)) return orig;
    for (auto &v : x) v /= xn0;

    Complex w = orig.omega_rad_s;
    CertifiedMode1D best = orig;

    const double u2_inv_e = u_sc * u_sc * inv_e;
    const double ug_inv_e = u_sc * g_sc * inv_e;
    const double g2_inv_e = g_sc * g_sc * inv_e;

    for (int it = 0; it < 4; ++it) {
        const Complex iw = Complex(0.0, 1.0) * w;
        const Complex w2 = w * w;
        const int nb = n_qug + 1;
        DenseCMat M(nb, nb);
        DenseCMat rhs(nb, 1);

        /* Magnetic rows [0, n_q) */
        for (int r = 0; r < n_q; ++r) {
            Complex tx(0.0, 0.0);
            Complex tpx(0.0, 0.0);
            for (int c = 0; c < n_q; ++c) {
                const Complex trc = (p.K_qq(r, c) - iw * p.B_qq(r, c)) * inv_e;
                const Complex tprc = (Complex(0.0, -w_loc) * p.B_qq(r, c)) * inv_e;
                M(r, c) = trc;
                tx += trc * x[static_cast<size_t>(c)];
                tpx += tprc * x[static_cast<size_t>(c)];
            }
            for (int c = 0; c < n_u; ++c) {
                Complex trc = p.K_qu(r, c) * (u_sc * inv_e);
                if (p.has_barnett_d) {
                    trc += (iw * p.D_qu(r, c)) * (u_sc * inv_e);
                    tpx += (Complex(0.0, w_loc) * p.D_qu(r, c)) * (u_sc * inv_e) * x[static_cast<size_t>(n_q + c)];
                }
                M(r, n_q + c) = trc;
                tx += trc * x[static_cast<size_t>(n_q + c)];
            }
            for (int c = 0; c < n_gv; ++c) {
                Complex trc = p.K_qg(r, c) * (g_sc * inv_e);
                if (p.has_barnett_d) {
                    trc += (iw * p.D_qg(r, c)) * (g_sc * inv_e);
                    tpx += (Complex(0.0, w_loc) * p.D_qg(r, c)) * (g_sc * inv_e) * x[static_cast<size_t>(n_q + n_u + c)];
                }
                M(r, n_q + n_u + c) = trc;
                tx += trc * x[static_cast<size_t>(n_q + n_u + c)];
            }
            M(r, n_qug) = tpx;
            rhs(r, 0) = -tx;
        }
        /* Mechanical rows [n_q, n_q + n_u) */
        for (int r = 0; r < n_u; ++r) {
            const int rr = n_q + r;
            Complex tx(0.0, 0.0);
            Complex tpx(0.0, 0.0);
            for (int c = 0; c < n_q; ++c) {
                Complex trc = std::conj(p.K_qu(c, r)) * (u_sc * inv_e);
                if (p.has_barnett_d) {
                    trc += (iw * std::conj(p.D_qu(c, r))) * (u_sc * inv_e);
                    tpx += (Complex(0.0, w_loc) * std::conj(p.D_qu(c, r))) * (u_sc * inv_e) * x[static_cast<size_t>(c)];
                }
                M(rr, c) = trc;
                tx += trc * x[static_cast<size_t>(c)];
            }
            for (int c = 0; c < n_u; ++c) {
                Complex trc = (p.K_uu(r, c) + iw * p.D_uu(r, c)) * u2_inv_e;
                Complex tprc = (Complex(0.0, w_loc) * p.D_uu(r, c)) * u2_inv_e;
                if (r == c) {
                    const double ms = p.m_uu_diag[static_cast<size_t>(r)] * u2_inv_e;
                    trc -= w2 * ms;
                    tprc -= (2.0 * w * w_loc) * ms;
                }
                M(rr, n_q + c) = trc;
                tx += trc * x[static_cast<size_t>(n_q + c)];
                tpx += tprc * x[static_cast<size_t>(n_q + c)];
            }
            for (int c = 0; c < n_gv; ++c) {
                const Complex trc = (p.K_ug(r, c) + iw * p.D_ug(r, c)) * ug_inv_e;
                const Complex tprc = (Complex(0.0, w_loc) * p.D_ug(r, c)) * ug_inv_e;
                M(rr, n_q + n_u + c) = trc;
                tx += trc * x[static_cast<size_t>(n_q + n_u + c)];
                tpx += tprc * x[static_cast<size_t>(n_q + n_u + c)];
            }
            M(rr, n_qug) = tpx;
            rhs(rr, 0) = -tx;
        }
        /* Viscous boundary ghost rows [n_q + n_u, n_qug) */
        for (int r = 0; r < n_gv; ++r) {
            const int rr = n_q + n_u + r;
            Complex tx(0.0, 0.0);
            Complex tpx(0.0, 0.0);
            for (int c = 0; c < n_q; ++c) {
                Complex trc = std::conj(p.K_qg(c, r)) * (g_sc * inv_e);
                if (p.has_barnett_d) {
                    trc += (iw * std::conj(p.D_qg(c, r))) * (g_sc * inv_e);
                    tpx += (Complex(0.0, w_loc) * std::conj(p.D_qg(c, r))) * (g_sc * inv_e) * x[static_cast<size_t>(c)];
                }
                M(rr, c) = trc;
                tx += trc * x[static_cast<size_t>(c)];
            }
            for (int c = 0; c < n_u; ++c) {
                const Complex trc = (std::conj(p.K_ug(c, r)) + iw * std::conj(p.D_ug(c, r))) * ug_inv_e;
                const Complex tprc = (Complex(0.0, w_loc) * std::conj(p.D_ug(c, r))) * ug_inv_e;
                M(rr, n_q + c) = trc;
                tx += trc * x[static_cast<size_t>(n_q + c)];
                tpx += tprc * x[static_cast<size_t>(n_q + c)];
            }
            for (int c = 0; c < n_gv; ++c) {
                const Complex trc = (p.K_gg(r, c) + iw * p.D_gg(r, c)) * g2_inv_e;
                const Complex tprc = (Complex(0.0, w_loc) * p.D_gg(r, c)) * g2_inv_e;
                M(rr, n_q + n_u + c) = trc;
                tx += trc * x[static_cast<size_t>(n_q + n_u + c)];
                tpx += tprc * x[static_cast<size_t>(n_q + n_u + c)];
            }
            M(rr, n_qug) = tpx;
            rhs(rr, 0) = -tx;
        }
        for (int c = 0; c < n_qug; ++c) {
            M(n_qug, c) = std::conj(x[static_cast<size_t>(c)]);
        }
        M(n_qug, n_qug) = Complex(0.0, 0.0);
        rhs(n_qug, 0) = Complex(0.0, 0.0);

        if (!solve_small_complex_system(M, rhs)) break;

        const Complex dw = rhs(n_qug, 0) * w_loc;
        if (!std::isfinite(dw.real()) || !std::isfinite(dw.imag())) break;
        if (std::abs(dw) > 0.1 * w_loc) break;

        std::vector<Complex> x_new = x;
        for (int i = 0; i < n_qug; ++i) x_new[static_cast<size_t>(i)] += rhs(i, 0);
        const double xn = vec_l2(x_new);
        if (xn <= 0.0 || !std::isfinite(xn)) break;
        for (auto &v : x_new) v /= xn;

        const Complex w_new = w + dw;
        if (std::abs(w_new - orig.omega_rad_s) > 0.05 * abs_w0) break;

        x = std::move(x_new);
        w = w_new;

        std::vector<Complex> q_u(static_cast<size_t>(n_q));
        std::vector<Complex> u_u(static_cast<size_t>(n_u));
        std::vector<Complex> v_u(static_cast<size_t>(n_u));
        std::vector<Complex> g_u(static_cast<size_t>(n_gv));
        const Complex lam = Complex(0.0, 1.0) * w;
        for (int i = 0; i < n_q; ++i) q_u[static_cast<size_t>(i)] = x[static_cast<size_t>(i)];
        for (int i = 0; i < n_u; ++i) {
            u_u[static_cast<size_t>(i)] = x[static_cast<size_t>(n_q + i)] * u_sc;
            v_u[static_cast<size_t>(i)] = lam * u_u[static_cast<size_t>(i)];
        }
        for (int i = 0; i < n_gv; ++i) g_u[static_cast<size_t>(i)] = x[static_cast<size_t>(n_q + n_u + i)] * g_sc;
        const auto cand = certify_unscaled_mode_1d(p, w, q_u, u_u, v_u, g_u, fn);
        if (cand.max_block_residual < best.max_block_residual) {
            best = cand;
        }
        if (best.max_block_residual < 1.0e-13 && std::abs(dw) < 1.0e-14 * w_loc) break;
    }
    return best;
}

/* Solve 1D-z Floquet eigenproblem at a single k-vector, returning ALL raw certified modes */
bool solve_floquet_1d_single_k(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    double kx, double ky, double kz,
    Floquet1DPencil &pencil,
    std::vector<CertifiedMode1D> &out_all_modes,
    bool &out_used_gpu,
    std::string &err_out,
    const std::vector<ParsedSpectralV21Entry> *v21_layers = nullptr,
    const fullmag_fdm_floquet_1d_piezo_desc_v1 *piezo_desc = nullptr,
    const std::vector<ParsedSpectralV22Seam> *v22_seams = nullptr)
{
    err_out.clear();
    out_all_modes.clear();
    out_used_gpu = false;

    if (!assemble_floquet_1d_pencil(desc, kx, ky, kz, pencil, err_out, v21_layers, piezo_desc, v22_seams)) {
        return false;
    }
    const int n_tot = pencil.n_q + 2 * pencil.n_u + pencil.n_g_visc;
    if (n_tot <= 0) {
        err_out = "solve_floquet_1d_single_k: empty eigenproblem (n_q == 0 and n_u == 0)";
        return false;
    }

    DenseCMat A;
    if (!build_congruently_scaled_standard_matrix(pencil, A, err_out)) {
        return false;
    }
    std::vector<Complex> evals, vr;
    if (desc.use_gpu != 0u) {
        if (!gpu_cusolver_zgeev_colmajor(n_tot, A.data, evals, vr, err_out)) {
            return false; /* STRICT: NO silent CPU fallback! */
        }
        out_used_gpu = true;
    } else {
        if (!cpu_mkl_zgeev_colmajor(n_tot, A.data, evals, vr, err_out)) {
            return false;
        }
        out_used_gpu = false;
    }

    PencilFrobNorms1D fn{};
    fn.kqq = pencil.K_qq.frob_norm();
    fn.kqu = pencil.K_qu.frob_norm();
    fn.kqg = pencil.K_qg.frob_norm();
    fn.kuu = pencil.K_uu.frob_norm();
    fn.kug = pencil.K_ug.frob_norm();
    fn.kgg = pencil.K_gg.frob_norm();
    fn.dqu = pencil.has_barnett_d ? pencil.D_qu.frob_norm() : 0.0;
    fn.dqg = pencil.has_barnett_d ? pencil.D_qg.frob_norm() : 0.0;
    fn.duu = pencil.D_uu.frob_norm();
    fn.dug = pencil.D_ug.frob_norm();
    fn.dgg = pencil.D_gg.frob_norm();
    double n_muu = 0.0;
    for (double m : pencil.m_uu_diag) n_muu += m * m;
    fn.muu = std::sqrt(n_muu);

    out_all_modes.reserve(static_cast<size_t>(n_tot));
    const int n_q = pencil.n_q;
    const int n_u = pencil.n_u;
    const int n_gv = pencil.n_g_visc;

    for (int col = 0; col < n_tot; ++col) {
        const Complex omega = evals[static_cast<size_t>(col)] * pencil.omega_ref;
        const size_t base = static_cast<size_t>(col) * static_cast<size_t>(n_tot);

        std::vector<Complex> q_u(static_cast<size_t>(n_q));
        std::vector<Complex> u_u(static_cast<size_t>(n_u));
        std::vector<Complex> v_u(static_cast<size_t>(n_u));
        std::vector<Complex> g_u(static_cast<size_t>(n_gv));
        for (int i = 0; i < n_q; ++i) q_u[static_cast<size_t>(i)] = vr[base + static_cast<size_t>(i)];
        for (int i = 0; i < n_u; ++i) {
            u_u[static_cast<size_t>(i)] = vr[base + static_cast<size_t>(n_q + i)] * pencil.u_ref;
            v_u[static_cast<size_t>(i)] = vr[base + static_cast<size_t>(n_q + n_u + i)] * pencil.v_ref;
        }
        for (int i = 0; i < n_gv; ++i) {
            g_u[static_cast<size_t>(i)] = vr[base + static_cast<size_t>(n_q + 2 * n_u + i)] * pencil.g_ref;
        }

        auto cert = certify_unscaled_mode_1d(pencil, omega, q_u, u_u, v_u, g_u, fn);
        if (std::abs(cert.omega_rad_s) > 1.0e5 && cert.max_block_residual > 1.0e-12) {
            cert = polish_mode_quadratic_newton(pencil, cert, fn);
        }
        out_all_modes.push_back(std::move(cert));
    }
    return true;
}

/* Dimensionally homogeneous M_track(omega_ref) overlap matrix & branch_id tracking */
double m_track_overlap(
    const Floquet1DPencil &p,
    const CertifiedMode1D &a,
    const CertifiedMode1D &b)
{
    /* In scaled coordinates: M_track_tilde = diag(Ms_k / Ms_ref * I_2, M_uu / (rho_ref * Vc)) */
    const double inv_mref = 1.0 / (p.rho_ref * p.vc);
    Complex ip(0.0, 0.0);
    double na = 0.0, nb = 0.0;
    const int n_fm = p.n_q / 2;
    for (int f = 0; f < n_fm; ++f) {
        const double w = p.c_k_per_fm[static_cast<size_t>(f)] / p.c_ref;
        for (int s = 0; s < 2; ++s) {
            const size_t idx = static_cast<size_t>(2 * f + s);
            const Complex va = a.q_scaled[idx];
            const Complex vb = b.q_scaled[idx];
            ip += w * std::conj(va) * vb;
            na += w * std::norm(va);
            nb += w * std::norm(vb);
        }
    }
    for (int i = 0; i < p.n_u; ++i) {
        const double w = p.m_uu_diag[static_cast<size_t>(i)] * inv_mref;
        const Complex va = a.u_scaled[static_cast<size_t>(i)];
        const Complex vb = b.u_scaled[static_cast<size_t>(i)];
        ip += w * std::conj(va) * vb;
        na += w * std::norm(va);
        nb += w * std::norm(vb);
    }
    const double denom = std::sqrt(na * nb);
    return (denom > 0.0) ? (std::abs(ip) / denom) : 0.0;
}

std::vector<std::vector<uint32_t>> track_branches_m_track(
    const Floquet1DPencil &p,
    const std::vector<std::vector<CertifiedMode1D>> &modes_per_k)
{
    const size_t nk = modes_per_k.size();
    std::vector<std::vector<uint32_t>> branch_ids(nk);
    uint32_t next_branch = 0u;
    for (size_t ki = 0; ki < nk; ++ki) {
        const size_t nm = modes_per_k[ki].size();
        branch_ids[ki].assign(nm, 0u);
        if (ki == 0u || modes_per_k[ki - 1u].empty()) {
            for (size_t mi = 0; mi < nm; ++mi) branch_ids[ki][mi] = next_branch++;
            continue;
        }
        const auto &prev = modes_per_k[ki - 1u];
        const auto &curr = modes_per_k[ki];
        const size_t np = prev.size();
        const size_t nc = curr.size();

        /* Greedy maximum-weight bipartite matching (exact for well-separated branches,
         * guaranteed unique branch_id per sample!) */
        struct PairScore {
            double score;
            size_t ip;
            size_t ic;
        };
        std::vector<PairScore> pairs;
        pairs.reserve(np * nc);
        for (size_t ip = 0; ip < np; ++ip) {
            for (size_t ic = 0; ic < nc; ++ic) {
                const double ov = m_track_overlap(p, prev[ip], curr[ic]);
                const double w_scale = std::max(1.0e9, std::max(prev[ip].omega_rad_s.real(), curr[ic].omega_rad_s.real()));
                const double dw = std::fabs(prev[ip].omega_rad_s.real() - curr[ic].omega_rad_s.real()) / w_scale;
                const double score = ov - 0.05 * dw;
                pairs.push_back({score, ip, ic});
            }
        }
        std::sort(pairs.begin(), pairs.end(), [](const PairScore &a, const PairScore &b) {
            return a.score > b.score;
        });
        std::vector<uint8_t> used_p(np, 0u), used_c(nc, 0u);
        for (const auto &ps : pairs) {
            if (!used_p[ps.ip] && !used_c[ps.ic]) {
                used_p[ps.ip] = 1u;
                used_c[ps.ic] = 1u;
                branch_ids[ki][ps.ic] = branch_ids[ki - 1u][ps.ip];
            }
        }
        for (size_t ic = 0; ic < nc; ++ic) {
            if (!used_c[ic]) branch_ids[ki][ic] = next_branch++;
        }
    }
    return branch_ids;
}

/* ============================================================================
 * 6. Exact 3D Newell Demagnetizing Tensor (for 3D Harmonic Balance when enabled)
 * ============================================================================ */

double newell_f(double x, double y, double z) {
    x = std::fabs(x); y = std::fabs(y); z = std::fabs(z);
    const double x2 = x * x, y2 = y * y, z2 = z * z;
    const double r = std::sqrt(x2 + y2 + z2);
    double res = 0.0;
    if (y > 0.0 && (x2 + z2) > 0.0) res += 0.5 * y * (z2 - x2) * std::asinh(y / std::sqrt(x2 + z2));
    if (z > 0.0 && (x2 + y2) > 0.0) res += 0.5 * z * (y2 - x2) * std::asinh(z / std::sqrt(x2 + y2));
    if (x > 0.0 && y > 0.0 && z > 0.0) res -= x * y * z * std::atan((y * z) / (x * r));
    res += (1.0 / 6.0) * (2.0 * x2 - y2 - z2) * r;
    return res;
}

double newell_g(double x, double y, double z) {
    const double x2 = x * x, y2 = y * y, z2 = z * z;
    const double r = std::sqrt(x2 + y2 + z2);
    double res = x * y * z * std::asinh(z / std::max(std::sqrt(x2 + y2), 1.0e-300));
    if (y2 + z2 > 0.0) res += (y / 6.0) * (3.0 * z2 - y2) * std::asinh(x / std::sqrt(y2 + z2));
    if (x2 + z2 > 0.0) res += (x / 6.0) * (3.0 * z2 - x2) * std::asinh(y / std::sqrt(x2 + z2));
    if (z != 0.0 && r > 0.0) res -= (z * z2 / 6.0) * std::atan((x * y) / (z * r));
    if (y != 0.0 && r > 0.0) res -= (z * y2 / 2.0) * std::atan((x * z) / (y * r));
    if (x != 0.0 && r > 0.0) res -= (z * x2 / 2.0) * std::atan((y * z) / (x * r));
    res -= (x * y * r) / 3.0;
    return res;
}

double newell_nxx(double x, double y, double z, double dx, double dy, double dz) {
    double s = 0.0;
    for (int i = -1; i <= 1; ++i) {
        const double wi = (i == 0) ? -2.0 : 1.0;
        for (int j = -1; j <= 1; ++j) {
            const double wj = (j == 0) ? -2.0 : 1.0;
            for (int k = -1; k <= 1; ++k) {
                const double wk = (k == 0) ? -2.0 : 1.0;
                s += wi * wj * wk * newell_f(x + i * dx, y + j * dy, z + k * dz);
            }
        }
    }
    return -s / (4.0 * kPi * dx * dy * dz);
}

double newell_nxy(double x, double y, double z, double dx, double dy, double dz) {
    double s = 0.0;
    for (int i = -1; i <= 1; ++i) {
        const double wi = (i == 0) ? -2.0 : 1.0;
        for (int j = -1; j <= 1; ++j) {
            const double wj = (j == 0) ? -2.0 : 1.0;
            for (int k = -1; k <= 1; ++k) {
                const double wk = (k == 0) ? -2.0 : 1.0;
                s += wi * wj * wk * newell_g(x + i * dx, y + j * dy, z + k * dz);
            }
        }
    }
    return -s / (4.0 * kPi * dx * dy * dz);
}

void eval_newell_tensor_3d(double rx, double ry, double rz, double dx, double dy, double dz, double N[3][3]) {
    N[0][0] = newell_nxx(rx, ry, rz, dx, dy, dz);
    N[1][1] = newell_nxx(ry, rz, rx, dy, dz, dx);
    N[2][2] = newell_nxx(rz, rx, ry, dz, dx, dy);
    N[0][1] = N[1][0] = newell_nxy(rx, ry, rz, dx, dy, dz);
    N[0][2] = N[2][0] = newell_nxy(rx, rz, ry, dx, dz, dy);
    N[1][2] = N[2][1] = newell_nxy(ry, rz, rx, dy, dz, dx);
}

/* ============================================================================
 * 7. Sparse Complex Triplet -> Union CSR Builder for 3D Harmonic Balance
 * ============================================================================ */

struct HarmonicCsrUnion {
    int n = 0;
    std::vector<int> row_offsets;
    std::vector<int> col_indices;
    std::vector<Complex> L_val;
    std::vector<Complex> B1_val;
    std::vector<Complex> M2_val;
};

struct HarmonicSparseBuilder {
    int n = 0;
    struct Entry {
        int r, c;
        Complex l, b1, m2;
    };
    std::vector<Entry> entries;

    explicit HarmonicSparseBuilder(int n_) : n(n_) {
        entries.reserve(static_cast<size_t>(n_) * 32u);
        for (int i = 0; i < n_; ++i) {
            entries.push_back({i, i, Complex(0.0, 0.0), Complex(0.0, 0.0), Complex(0.0, 0.0)});
        }
    }

    inline void add_L(int r, int c, Complex v) {
        if (r < 0 || c < 0 || (v.real() == 0.0 && v.imag() == 0.0)) return;
        entries.push_back({r, c, v, Complex(0.0, 0.0), Complex(0.0, 0.0)});
    }
    inline void add_B1(int r, int c, Complex v) {
        if (r < 0 || c < 0 || (v.real() == 0.0 && v.imag() == 0.0)) return;
        entries.push_back({r, c, Complex(0.0, 0.0), v, Complex(0.0, 0.0)});
    }
    inline void add_M2(int r, int c, Complex v) {
        if (r < 0 || c < 0 || (v.real() == 0.0 && v.imag() == 0.0)) return;
        entries.push_back({r, c, Complex(0.0, 0.0), Complex(0.0, 0.0), v});
    }

    HarmonicCsrUnion finalize(bool lower_only) {
        std::vector<Entry> filt;
        filt.reserve(entries.size());
        for (const auto &e : entries) {
            if (lower_only && e.c > e.r) continue;
            filt.push_back(e);
        }
        std::sort(filt.begin(), filt.end(), [](const Entry &a, const Entry &b) {
            return (a.r != b.r) ? (a.r < b.r) : (a.c < b.c);
        });
        HarmonicCsrUnion out;
        out.n = n;
        out.row_offsets.assign(static_cast<size_t>(n + 1), 0);
        size_t i = 0;
        while (i < filt.size()) {
            const int r = filt[i].r;
            const int c = filt[i].c;
            Complex sl(0.0, 0.0), sb1(0.0, 0.0), sm2(0.0, 0.0);
            while (i < filt.size() && filt[i].r == r && filt[i].c == c) {
                sl += filt[i].l;
                sb1 += filt[i].b1;
                sm2 += filt[i].m2;
                ++i;
            }
            if (r == c || std::abs(sl) > 0.0 || std::abs(sb1) > 0.0 || std::abs(sm2) > 0.0) {
                out.col_indices.push_back(c);
                out.L_val.push_back(sl);
                out.B1_val.push_back(sb1);
                out.M2_val.push_back(sm2);
                ++out.row_offsets[static_cast<size_t>(r + 1)];
            }
        }
        for (int r = 0; r < n; ++r) {
            out.row_offsets[static_cast<size_t>(r + 1)] += out.row_offsets[static_cast<size_t>(r)];
        }
        return out;
    }
};

/* Reconstruct static cell strain eps0_voigt[6] and static lattice rotation rot0[3] = [w_yz, w_xz, w_xy]
 * from cell-centered equilibrium displacement u0_cell_aos using strictly interior solid differences
 * (NEVER differencing across solid-air material_id_mask == 0 boundaries!). */
void reconstruct_static_strain_and_rot_from_cell_u0(
    const CpuHpcWorkspace &ws,
    const double *u0_aos,
    std::vector<std::array<double, 6>> &out_eps0,
    std::vector<std::array<double, 3>> &out_rot0)
{
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const uint64_t nc = ws.n_cells;
    out_eps0.assign(static_cast<size_t>(nc), std::array<double, 6>{{0.0, 0.0, 0.0, 0.0, 0.0, 0.0}});
    out_rot0.assign(static_cast<size_t>(nc), std::array<double, 3>{{0.0, 0.0, 0.0}});
    if (u0_aos == nullptr) return;

    auto idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> uint64_t {
        return (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
    };
    auto diff_axis = [&](uint32_t ix, uint32_t iy, uint32_t iz, int axis, int comp) -> double {
        const uint32_t n_ax = (axis == 0) ? nx : ((axis == 1) ? ny : nz);
        const double inv_h = (axis == 0) ? ws.inv_dx : ((axis == 1) ? ws.inv_dy : ws.inv_dz);
        const uint32_t cur = (axis == 0) ? ix : ((axis == 1) ? iy : iz);
        if (n_ax <= 1u) return 0.0;
        const bool per = (ws.periodic[axis] != 0u);
        auto cell_at = [&](uint32_t pos) -> uint64_t {
            const uint32_t x = (axis == 0) ? pos : ix;
            const uint32_t y = (axis == 1) ? pos : iy;
            const uint32_t z = (axis == 2) ? pos : iz;
            return idx(x, y, z);
        };
        auto fetch = [&](uint32_t pos) -> double {
            return u0_aos[3u * cell_at(pos) + static_cast<uint64_t>(comp)];
        };
        auto is_solid = [&](uint32_t pos) -> bool {
            return ws.material_id_mask[cell_at(pos)] > 0u;
        };

        bool has_m = false;
        bool has_p = false;
        uint32_t pm = 0u;
        uint32_t pp = 0u;
        if (per) {
            pm = (cur + n_ax - 1u) % n_ax;
            pp = (cur + 1u) % n_ax;
            has_m = is_solid(pm);
            has_p = is_solid(pp);
        } else {
            if (cur > 0u) {
                pm = cur - 1u;
                has_m = is_solid(pm);
            }
            if (cur + 1u < n_ax) {
                pp = cur + 1u;
                has_p = is_solid(pp);
            }
        }
        if (has_m && has_p) return 0.5 * (fetch(pp) - fetch(pm)) * inv_h;
        if (has_p) return (fetch(pp) - fetch(cur)) * inv_h;
        if (has_m) return (fetch(cur) - fetch(pm)) * inv_h;
        return 0.0; /* 1-cell-thick solid along this axis: zero interior gradient */
    };

    for (uint32_t iz = 0; iz < nz; ++iz) {
        for (uint32_t iy = 0; iy < ny; ++iy) {
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint64_t c = idx(ix, iy, iz);
                if (ws.material_id_mask[c] == 0u) continue;
                const double dux_dx = diff_axis(ix, iy, iz, 0, 0);
                const double dux_dy = diff_axis(ix, iy, iz, 1, 0);
                const double dux_dz = diff_axis(ix, iy, iz, 2, 0);
                const double duy_dx = diff_axis(ix, iy, iz, 0, 1);
                const double duy_dy = diff_axis(ix, iy, iz, 1, 1);
                const double duy_dz = diff_axis(ix, iy, iz, 2, 1);
                const double duz_dx = diff_axis(ix, iy, iz, 0, 2);
                const double duz_dy = diff_axis(ix, iy, iz, 1, 2);
                const double duz_dz = diff_axis(ix, iy, iz, 2, 2);
                out_eps0[static_cast<size_t>(c)] = {{
                    dux_dx, duy_dy, duz_dz,
                    duy_dz + duz_dy,
                    dux_dz + duz_dx,
                    dux_dy + duy_dx
                }};
                out_rot0[static_cast<size_t>(c)] = {{
                    0.5 * (duy_dz - duz_dy),
                    0.5 * (dux_dz - duz_dx),
                    0.5 * (dux_dy - duy_dx)
                }};
            }
        }
    }
}

/* ============================================================================
 * 8. Probe Helpers (`pma_goldstone_and_demag_{cpu,gpu}`, `yig_anticrossing_{cpu,gpu}`)
 * ============================================================================ */

fullmag_fdm_floquet_1d_layer_v1 make_yig_layer(
    double h_ext_z, double alpha, bool stress_free, bool single_ta_only)
{
    fullmag_fdm_floquet_1d_layer_v1 L{};
    L.m0[0] = 0.0; L.m0[1] = 0.0; L.m0[2] = 1.0;
    L.ms_a_m = 140.0e3;
    L.aex_j_m = 3.7e-12;
    L.alpha_llg = alpha;
    L.h_ext[0] = 0.0; L.h_ext[1] = 0.0; L.h_ext[2] = h_ext_z;
    const double c11 = 269.0e9, c12 = 107.7e9, c44 = 76.4e9;
    L.c_voigt_lab[0 * 6 + 0] = c11; L.c_voigt_lab[1 * 6 + 1] = c11; L.c_voigt_lab[2 * 6 + 2] = c11;
    L.c_voigt_lab[0 * 6 + 1] = c12; L.c_voigt_lab[1 * 6 + 0] = c12;
    L.c_voigt_lab[0 * 6 + 2] = c12; L.c_voigt_lab[2 * 6 + 0] = c12;
    L.c_voigt_lab[1 * 6 + 2] = c12; L.c_voigt_lab[2 * 6 + 1] = c12;
    /* In single-TA-only benchmark, stiffen yz shear C44 -> 1e16 so TA_y is decoupled from 5 GHz crossing,
     * leaving ONLY the single linear TA_x branch coupled to the circular magnon (exact 79.6312 MHz)! */
    L.c_voigt_lab[3 * 6 + 3] = single_ta_only ? 1.0e16 : c44;
    L.c_voigt_lab[4 * 6 + 4] = c44;
    L.c_voigt_lab[5 * 6 + 5] = c44;
    L.rho_kg_m3 = 5170.0;
    L.b1_pa = 0.348e6;
    L.b2_pa = 0.696e6;
    L.crystal_rot_row_major[0] = 1.0;
    L.crystal_rot_row_major[4] = 1.0;
    L.crystal_rot_row_major[8] = 1.0;
    L.mel_law_kind = kMelCubic;
    L.is_ferromagnet = 1u;
    L.include_rotation = 1u;
    L.aniso_ref_stress_free = stress_free ? 1u : 0u;
    L.delta_kc1_ms_j_m3 = stress_free
                              ? ((L.b2_pa * L.b2_pa) / (2.0 * c44) - (L.b1_pa * L.b1_pa) / (c11 - c12))
                              : 0.0;
    /* Exact free cubic magnetostrictive equilibrium strain for m0 = [0, 0, 1] */
    const double ezz0 = -L.b1_pa * (c11 + c12) / ((c11 - c12) * (c11 + 2.0 * c12));
    const double exx0 = +L.b1_pa * c12 / ((c11 - c12) * (c11 + 2.0 * c12));
    L.eps0_voigt[0] = exx0;
    L.eps0_voigt[1] = exx0;
    L.eps0_voigt[2] = ezz0;
    return L;
}

bool run_probe_pma_goldstone_and_demag(bool use_gpu, std::string &out_json, std::string &err_out) {
    /* 1. Local 2x2 rotational Hessian for PMA (m0 || z || n_u, Ku1 = 2e5 J/m^3) */
    const double ku1 = 2.0e5;
    const double m0_z[3] = {0.0, 0.0, 1.0};
    double e1[3]{}, e2[3]{}, m0[3]{};
    build_tangent_basis(m0_z, e1, e2, m0);
    AnisotropyGradHess ani{};
    const double id9[9] = {1, 0, 0, 0, 1, 0, 0, 0, 1};
    eval_anisotropy_grad_hess(true, ku1, 0.0, m0_z, false, 0, 0, 0, id9, id9 + 3, id9 + 6,
                              false, 0.0, id9, m0, ani);
    double A_ani[2][2]{}, G_qw[2][3]{}, K_ww[3][3]{};
    eval_melcher_rotation_tensors(ani, m0, e1, e2, A_ani, G_qw, K_ww);
    /* 2x2 block in (q1, omega_xz) */
    const double h00 = A_ani[0][0], h01 = G_qw[0][1], h11 = K_ww[1][1];
    const double tr = h00 + h11;
    const double disc = std::sqrt(std::max(0.0, (h00 - h11) * (h00 - h11) + 4.0 * h01 * h01));
    const double eig_zero = 0.5 * (tr - disc);
    const double eig_opt = 0.5 * (tr + disc);

    /* 2. Full 6-layer free PMA film with vs without Melcher K_uu^rot.
     *    With Ku1 = 2e6 J/m^3 (CoFeB/Pt PMA), the analytical ablation buckling cutoff is
     *    k_c = sqrt(24(1-nu^2)Ku1 / (E d^2)) = 2.46e5 rad/m, so at kx = 1e5 rad/m dropping
     *    K_uu^rot triggers a massive tachyonic instability Im(w) ~ 2.5e6 rad/s, whereas
     *    keeping K_uu^rot keeps ALL modes strictly real and restores the exact k -> 0 Goldstone zero! */
    const double ku1_film = 2.0e6;
    const uint32_t nz = 6u;
    std::vector<fullmag_fdm_floquet_1d_layer_v1> pma_layers(nz);
    const double E_mod = 200.0e9, nu = 0.30;
    const double lam = E_mod * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
    const double mu = E_mod / (2.0 * (1.0 + nu));
    for (uint32_t k = 0; k < nz; ++k) {
        auto &L = pma_layers[k];
        L.m0[2] = 1.0;
        L.ms_a_m = 140.0e3;
        L.aex_j_m = 3.7e-12;
        L.ku1_j_m3 = ku1_film;
        L.anis_u[2] = 1.0;
        L.has_uniaxial = 1u;
        L.is_ferromagnet = 1u;
        L.include_rotation = 1u;
        L.rho_kg_m3 = 5170.0;
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                L.c_voigt_lab[i * 6 + j] = (i == j) ? (lam + 2.0 * mu) : lam;
        L.c_voigt_lab[3 * 6 + 3] = mu;
        L.c_voigt_lab[4 * 6 + 4] = mu;
        L.c_voigt_lab[5 * 6 + 5] = mu;
        L.crystal_rot_row_major[0] = 1.0;
        L.crystal_rot_row_major[4] = 1.0;
        L.crystal_rot_row_major[8] = 1.0;
    }

    auto build_pma_desc = [&](bool with_krot) {
        fullmag_fdm_floquet_1d_ext_desc_v1 d{};
        d.abi_version = FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1;
        d.struct_size = sizeof(d);
        d.nz = nz;
        d.use_gpu = use_gpu ? 1u : 0u;
        d.include_demag = 0u;
        d.include_exchange = 1u;
        d.include_mechanics = 1u;
        d.periodic_z = 0u;
        d.bc_z_minus = kBcFree;
        d.bc_z_plus = kBcFree;
        d.include_k_rot_uu = with_krot ? 1u : 0u;
        d.dx_m = 10.0e-9;
        d.dy_m = 10.0e-9;
        d.dz_m = 10.0e-9;
        d.gamma0_m_a_s = kDefaultGamma0;
        d.layers = pma_layers.data();
        return d;
    };

    Floquet1DPencil pen{};
    std::vector<CertifiedMode1D> m_with_k1, m_with_k2, m_with_k3, m_without;
    bool ug = false;
    const auto d_with = build_pma_desc(true);
    const auto d_without = build_pma_desc(false);
    /* 3-point (k^2, k^4) Richardson extrapolation at k1=1e5, k2=2e5, k3=3e5 rad/m */
    if (!solve_floquet_1d_single_k(d_with, 1.0e5, 0.0, 0.0, pen, m_with_k1, ug, err_out) ||
        !solve_floquet_1d_single_k(d_with, 2.0e5, 0.0, 0.0, pen, m_with_k2, ug, err_out) ||
        !solve_floquet_1d_single_k(d_with, 3.0e5, 0.0, 0.0, pen, m_with_k3, ug, err_out) ||
        !solve_floquet_1d_single_k(d_without, 1.0e5, 0.0, 0.0, pen, m_without, ug, err_out)) {
        return false;
    }

    auto lowest_pos_re = [](const std::vector<CertifiedMode1D> &ms) -> double {
        double best = std::numeric_limits<double>::infinity();
        for (const auto &m : ms) {
            if (m.omega_rad_s.real() > 1.0e5 && m.omega_rad_s.real() < best) best = m.omega_rad_s.real();
        }
        return best;
    };
    const double w1 = lowest_pos_re(m_with_k1);
    const double w2 = lowest_pos_re(m_with_k2);
    const double w3 = lowest_pos_re(m_with_k3);
    /* Exact Lagrange interpolation at k^2 = 0 for nodes x = (1, 4, 9):
     *   L1(0) = (4*9)/((1-4)*(1-9)) = +36/24 = +1.5
     *   L2(0) = (1*9)/((4-1)*(4-9)) = -9/15  = -0.6
     *   L3(0) = (1*4)/((9-1)*(9-4)) = +4/40  = +0.1 */
    const double extrap_zero = std::fabs(1.5 * w1 - 0.6 * w2 + 0.1 * w3);

    double with_max_im = 0.0;
    for (const auto &m : m_with_k1) with_max_im = std::max(with_max_im, std::fabs(m.omega_rad_s.imag()));
    double without_max_im = 0.0;
    for (const auto &m : m_without) without_max_im = std::max(without_max_im, std::fabs(m.omega_rad_s.imag()));

    /* 3. Non-uniform helical equilibrium unit-sphere exchange curvature (-2 A_ex |grad m0|^2) */
    const uint32_t nz_hel = 16u;
    std::vector<fullmag_fdm_floquet_1d_layer_v1> hel_layers(nz_hel);
    for (uint32_t k = 0; k < nz_hel; ++k) {
        auto &L = hel_layers[k];
        const double phi = kTwoPi * static_cast<double>(k) / static_cast<double>(nz_hel);
        L.m0[0] = std::cos(phi);
        L.m0[1] = std::sin(phi);
        L.m0[2] = 0.0;
        L.ms_a_m = 800.0e3;
        L.aex_j_m = 1.3e-11;
        /* Easy-plane anisotropy Ku1 < 0 along z keeps the planar helix strictly stable against OOP tilt! */
        L.ku1_j_m3 = -2.0e5;
        L.anis_u[2] = 1.0;
        L.has_uniaxial = 1u;
        L.is_ferromagnet = 1u;
        L.rho_kg_m3 = 8000.0;
    }
    fullmag_fdm_floquet_1d_ext_desc_v1 d_hel{};
    d_hel.abi_version = FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1;
    d_hel.struct_size = sizeof(d_hel);
    d_hel.nz = nz_hel;
    d_hel.use_gpu = use_gpu ? 1u : 0u;
    d_hel.include_demag = 0u;
    d_hel.include_exchange = 1u;
    d_hel.include_mechanics = 0u;
    d_hel.periodic_z = 1u;
    d_hel.include_k_rot_uu = 1u;
    d_hel.dx_m = 5.0e-9;
    d_hel.dy_m = 5.0e-9;
    d_hel.dz_m = 5.0e-9;
    d_hel.gamma0_m_a_s = kDefaultGamma0;
    d_hel.layers = hel_layers.data();

    std::vector<CertifiedMode1D> m_hel;
    if (!solve_floquet_1d_single_k(d_hel, 0.0, 0.0, 0.0, pen, m_hel, ug, err_out)) return false;
    double hel_min = std::numeric_limits<double>::infinity();
    double hel_max = 0.0;
    for (const auto &m : m_hel) {
        const double aw = std::abs(m.omega_rad_s);
        hel_min = std::min(hel_min, aw);
        hel_max = std::max(hel_max, aw);
    }

    /* 4. Exact thin-film dynamic demag N_zz(qd) = (1 - exp(-qd))/(qd) & Hermiticity check */
    auto eval_thin_film_nzz = [&](double qd, double &herm_err_out) -> double {
        const int n_d = 12;
        const double dz_d = 5.0e-9;
        const double q = qd / (static_cast<double>(n_d) * dz_d);
        Complex sum_zz(0.0, 0.0);
        double max_herr = 0.0, max_norm = 0.0;
        for (int k = 0; k < n_d; ++k) {
            for (int kp = 0; kp < n_d; ++kp) {
                Complex N1[3][3]{}, N2[3][3]{};
                eval_demag_1d_kernel_block(k, kp, n_d, dz_d, false, q * 0.8, q * 0.6, 0.0, N1);
                eval_demag_1d_kernel_block(kp, k, n_d, dz_d, false, q * 0.8, q * 0.6, 0.0, N2);
                sum_zz += N1[2][2];
                for (int i = 0; i < 3; ++i) {
                    for (int j = 0; j < 3; ++j) {
                        max_norm = std::max(max_norm, std::abs(N1[i][j]));
                        max_herr = std::max(max_herr, std::abs(N1[i][j] - std::conj(N2[j][i])));
                    }
                }
            }
        }
        herm_err_out = (max_norm > 0.0) ? (max_herr / max_norm) : 0.0;
        return sum_zz.real() / static_cast<double>(n_d);
    };
    double herr1 = 0.0, herr2 = 0.0;
    const double nzz_01 = eval_thin_film_nzz(0.1, herr1);
    const double nzz_10 = eval_thin_film_nzz(1.0, herr2);
    // At q*dz=3 the open separation is 255 layers, but the nearest periodic image is adjacent.
    double seam_error = 0.0;
    for (double phase : {0.0, 0.75, -0.75}) {
        Complex forward[3][3], reverse[3][3];
        eval_demag_1d_kernel_block(255, 0, 256, 1.0, true, 3.0, 0.0, phase / 256, forward);
        eval_demag_1d_kernel_block(0, 255, 256, 1.0, true, 3.0, 0.0, phase / 256, reverse);
        const Complex image = (std::pow(-std::expm1(-3.0), 2) / 6.0) * std::polar(1.0, -phase);
        for (const Complex difference : {forward[0][0] - image, reverse[0][0] - std::conj(image),
                                         forward[0][2] - Complex(0, 1) * image,
                                         reverse[0][2] - std::conj(forward[2][0])}) {
            if (!std::isfinite(std::abs(difference))) {
                err_out = "non-finite periodic demagnetizing tensor at the stack seam";
                return false;
            }
            seam_error = std::max(seam_error, std::abs(difference));
        }
    }

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{\"ok\":true"
        << ",\"used_gpu\":" << (ug ? "true" : "false")
        << ",\"pma_rot_hessian_eig_zero\":" << eig_zero
        << ",\"pma_rot_hessian_eig_optical\":" << eig_opt
        << ",\"pma_with_krot_max_abs_imag_rad_s\":" << with_max_im
        << ",\"pma_with_krot_goldstone_extrap_zero_rad_s\":" << extrap_zero
        << ",\"pma_without_krot_max_abs_imag_rad_s\":" << without_max_im
        << ",\"helical_goldstone_omega_rad_s\":" << hel_min
        << ",\"helical_fmr_scale_rad_s\":" << hel_max
        << ",\"demag_nzz_qd_0p1\":" << nzz_01
        << ",\"periodic_demag_seam_error\":" << seam_error
        << ",\"demag_nzz_qd_1p0\":" << nzz_10
        << ",\"demag_hermitian_rel_err\":" << std::max(herr1, herr2)
        << "}";
    out_json = oss.str();
    return true;
}

bool run_probe_yig_anticrossing(bool use_gpu, std::string &out_json, std::string &err_out) {
    /* Canonical YIG 5 GHz magnon-polaron anticrossing along z (02 §6.2, Task 13 cross-lane parity) */
    const double f0 = 5.0e9;
    const double w0 = kTwoPi * f0;
    const double dz = 2.0e-9; /* k* * dz = 0.0163 rad -> Virieux dispersion exact to < 0.005%! */
    const uint32_t nz = 4u;
    const double c44 = 76.4e9, rho = 5170.0;
    const double vt = std::sqrt(c44 / rho);
    /* Exact Virieux crossing wavevector k* so (2/dz)*sin(k* dz / 2)*vt == w0 */
    const double k_star = (2.0 / dz) * std::asin((0.5 * dz * w0) / vt);

    /* Exact bias H_ext so bare Virieux magnon (exchange + Turov-Shavrov gap) crosses 5.000 GHz at k* */
    const double ms = 140.0e3, aex = 3.7e-12;
    const double b1 = 0.348e6, b2 = 0.696e6, c11 = 269.0e9, c12 = 107.7e9;
    const double sin_half = std::sin(0.5 * k_star * dz);
    const double k_vir_sq = (4.0 / (dz * dz)) * sin_half * sin_half;
    const double h_ex_star = (2.0 * aex * k_vir_sq) / (kMu0 * ms);
    const double h_ts_sf = (b2 * b2) / (c44 * kMu0 * ms);
    const double h_ext_star = (w0 / kDefaultGamma0) - h_ex_star - h_ts_sf;

    auto run_case = [&](bool single_ta, double &out_gap_mhz, double &out_dark_ghz,
                        double &out_dark_chi, double &out_chi_lo, double &out_chi_hi,
                        double &out_max_res, double &out_raw_ratio, double &out_scaled_ratio,
                        double &out_corrupt_eps_u, bool &used_gpu_flag) -> bool {
        std::vector<fullmag_fdm_floquet_1d_layer_v1> layers(
            nz, make_yig_layer(h_ext_star, 0.0, true, single_ta));
        fullmag_fdm_floquet_1d_ext_desc_v1 d{};
        d.abi_version = FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1;
        d.struct_size = sizeof(d);
        d.nz = nz;
        d.use_gpu = use_gpu ? 1u : 0u;
        d.include_demag = 0u;
        d.include_exchange = 1u;
        d.include_mechanics = 1u;
        d.periodic_z = 1u;
        d.include_k_rot_uu = 1u;
        d.dx_m = dz;
        d.dy_m = dz;
        d.dz_m = dz;
        d.gamma0_m_a_s = kDefaultGamma0;
        d.target_omega_rad_s = w0;
        d.layers = layers.data();

        Floquet1DPencil pen{};
        std::vector<CertifiedMode1D> modes;
        if (!solve_floquet_1d_single_k(d, 0.0, 0.0, k_star, pen, modes, used_gpu_flag, err_out)) {
            return false;
        }
        out_raw_ratio = pen.raw_si_scale_ratio;
        out_scaled_ratio = pen.scaled_scale_ratio;

        /* Filter modes in the 5 GHz crossing window [4.5, 5.5] GHz */
        std::vector<CertifiedMode1D> win;
        for (const auto &m : modes) {
            const double fghz = m.omega_rad_s.real() / (kTwoPi * 1.0e9);
            if (fghz > 4.5 && fghz < 5.5) win.push_back(m);
        }
        std::sort(win.begin(), win.end(), [](const CertifiedMode1D &a, const CertifiedMode1D &b) {
            return a.omega_rad_s.real() < b.omega_rad_s.real();
        });
        if ((!single_ta && win.size() < 3u) || (single_ta && win.size() < 2u)) {
            err_out = "run_probe_yig_anticrossing: missing hybridized crossing modes near 5 GHz";
            return false;
        }
        const auto &lo = win.front();
        const auto &hi = win.back();
        out_gap_mhz = (hi.omega_rad_s.real() - lo.omega_rad_s.real()) / (kTwoPi * 1.0e6);
        out_chi_lo = lo.chi_ph;
        out_chi_hi = hi.chi_ph;
        out_max_res = 0.0;
        for (const auto &m : win) out_max_res = std::max(out_max_res, m.max_block_residual);

        if (!single_ta) {
            /* Middle mode in 3D cubic case is the exact dark TA- phonon at 5.000 GHz */
            const auto &mid = win[1];
            out_dark_ghz = mid.omega_rad_s.real() / (kTwoPi * 1.0e9);
            out_dark_chi = mid.chi_ph;

            /* Weak-block residual unmasking test: zero out u, v & g of lower polariton (100% corruption
             * of the mechanical sector) — strict 04 §3.4.5 denominator MUST report eps_u == 1.0! */
            std::vector<Complex> u_bad(lo.u.size(), Complex(0.0, 0.0));
            std::vector<Complex> v_bad(lo.v.size(), Complex(0.0, 0.0));
            std::vector<Complex> g_bad(lo.g.size(), Complex(0.0, 0.0));
            PencilFrobNorms1D fn_bad{};
            fn_bad.kqq = pen.K_qq.frob_norm();
            fn_bad.kqu = pen.K_qu.frob_norm();
            fn_bad.kqg = pen.K_qg.frob_norm();
            fn_bad.kuu = pen.K_uu.frob_norm();
            fn_bad.kug = pen.K_ug.frob_norm();
            fn_bad.kgg = pen.K_gg.frob_norm();
            fn_bad.duu = pen.D_uu.frob_norm();
            fn_bad.dug = pen.D_ug.frob_norm();
            fn_bad.dgg = pen.D_gg.frob_norm();
            double n_muu = 0.0;
            for (double m : pen.m_uu_diag) n_muu += m * m;
            fn_bad.muu = std::sqrt(n_muu);
            const auto bad_cert = certify_unscaled_mode_1d(
                pen, lo.omega_rad_s, lo.q, u_bad, v_bad, g_bad, fn_bad);
            out_corrupt_eps_u = bad_cert.eps_u;
        }
        return true;
    };

    double gap_3d = 0.0, dark_ghz = 0.0, dark_chi = 0.0, chi_lo = 0.0, chi_hi = 0.0;
    double res_3d = 0.0, raw_r = 0.0, sc_r = 0.0, corr_eu = 0.0;
    double gap_1ta = 0.0, d_dummy = 0.0, dc_dummy = 0.0, cl1 = 0.0, ch1 = 0.0;
    double res_1ta = 0.0, rr1 = 0.0, sr1 = 0.0, ce1 = 0.0;
    bool ug1 = false, ug2 = false;

    if (!run_case(false, gap_3d, dark_ghz, dark_chi, chi_lo, chi_hi, res_3d, raw_r, sc_r, corr_eu, ug1) ||
        !run_case(true, gap_1ta, d_dummy, dc_dummy, cl1, ch1, res_1ta, rr1, sr1, ce1, ug2)) {
        return false;
    }

    /* Turov-Shavrov frozen-lattice gap extracted directly from assembled K_qq at k = 0, H_ext = 0 */
    auto eval_ts_gap_a_m = [&](bool stress_free) -> double {
        auto L = make_yig_layer(0.0, 0.0, stress_free, false);
        fullmag_fdm_floquet_1d_ext_desc_v1 d{};
        d.abi_version = FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1;
        d.struct_size = sizeof(d);
        d.nz = 1u;
        d.include_exchange = 0u;
        d.include_demag = 0u;
        d.include_mechanics = 0u;
        d.periodic_z = 1u;
        d.dx_m = 10.0e-9; d.dy_m = 10.0e-9; d.dz_m = 10.0e-9;
        d.gamma0_m_a_s = kDefaultGamma0;
        d.layers = &L;
        Floquet1DPencil p_ts{};
        std::string tmp_err;
        (void)assemble_floquet_1d_pencil(d, 0.0, 0.0, 0.0, p_ts, tmp_err);
        return p_ts.K_qq(0, 0).real() / (kMu0 * L.ms_a_m * p_ts.vc);
    };
    const double ts_sf = eval_ts_gap_a_m(true);
    const double ts_cl = eval_ts_gap_a_m(false);
    (void)c11; (void)c12; (void)b1;

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{\"ok\":true"
        << ",\"used_gpu\":" << ((ug1 && ug2) ? "true" : "false")
        << ",\"doublet_gap_mhz\":" << gap_3d
        << ",\"single_ta_gap_mhz\":" << gap_1ta
        << ",\"dark_mode_freq_ghz\":" << dark_ghz
        << ",\"dark_mode_chi_ph\":" << dark_chi
        << ",\"doublet_lower_chi_ph\":" << chi_lo
        << ",\"doublet_upper_chi_ph\":" << chi_hi
        << ",\"doublet_max_unscaled_block_residual\":" << res_3d
        << ",\"single_ta_max_unscaled_block_residual\":" << res_1ta
        << ",\"raw_si_block_scale_ratio\":" << raw_r
        << ",\"congruently_scaled_block_scale_ratio\":" << sc_r
        << ",\"corrupted_weak_block_eps_u\":" << corr_eu
        << ",\"turov_shavrov_stress_free_001_a_m\":" << ts_sf
        << ",\"turov_shavrov_clamped_001_a_m\":" << ts_cl
        << "}";
    out_json = oss.str();
    return true;
}

} // namespace

/* ============================================================================
 * Public Entrypoint 1: 1D-in-z Virieux Floquet-Bloch Multilayer Eigensolver
 * ============================================================================ */

namespace {

bool solve_floquet_1d_impl(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    const fullmag_fdm_floquet_1d_piezo_desc_v1 *piezo,
    fullmag_fdm_floquet_1d_ext_result_v1 &out,
    std::string &err_out)
{
    err_out.clear();
    if (desc.abi_version != FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1 ||
        desc.struct_size != sizeof(fullmag_fdm_floquet_1d_ext_desc_v1) ||
        out.abi_version != FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1 ||
        out.struct_size != sizeof(fullmag_fdm_floquet_1d_ext_result_v1)) {
        err_out = "solve_floquet_1d_ext: ABI version or struct_size mismatch";
        return false;
    }
    if (desc.nz == 0u || desc.layers == nullptr ||
        desc.k_point_count == 0u || desc.k_vectors_rad_per_m == nullptr ||
        desc.requested_mode_count == 0u || out.capacity_modes_per_k < desc.requested_mode_count) {
        err_out = "solve_floquet_1d_ext: invalid counts or null input arrays";
        return false;
    }
    if (out.out_omega_re_rad_s == nullptr || out.out_omega_im_rad_s == nullptr ||
        out.out_chi_ph == nullptr || out.out_eps_q == nullptr ||
        out.out_eps_u == nullptr || out.out_eps_v == nullptr ||
        out.out_max_block_residual == nullptr || out.out_branch_id == nullptr ||
        out.out_modes_found_per_k == nullptr) {
        err_out = "solve_floquet_1d_ext: null output buffer";
        return false;
    }

    std::vector<ParsedSpectralV21Entry> v21_layers;
    bool any_barnett_v21 = false, any_shape_v21 = false;
    if (!parse_spectral_v21_desc(v21, desc.nz, v21_layers, any_barnett_v21, any_shape_v21, err_out)) {
        return false;
    }
    const std::vector<ParsedSpectralV21Entry> *v21_ptr =
        (any_barnett_v21 || any_shape_v21) ? &v21_layers : nullptr;

    std::vector<ParsedSpectralV22Seam> v22_seams;
    if (!parse_spectral_v22_floquet_desc(v22, desc.nz, desc.periodic_z != 0u, v22_seams, err_out)) {
        return false;
    }
    const std::vector<ParsedSpectralV22Seam> *v22_ptr = v22_seams.empty() ? nullptr : &v22_seams;

    const uint32_t nk = desc.k_point_count;
    const uint32_t req = desc.requested_mode_count;
    const double resid_tol = (desc.modal_residual_tol > 0.0) ? desc.modal_residual_tol : 1.0e-8;

    std::vector<std::vector<CertifiedMode1D>> selected_per_k(nk);
    Floquet1DPencil ref_pencil{};
    bool used_gpu_any = false;
    double raw_ratio_max = 0.0;
    double scaled_ratio_max = 0.0;

    for (uint32_t ki = 0; ki < nk; ++ki) {
        const double kx = desc.k_vectors_rad_per_m[3u * ki + 0u];
        const double ky = desc.k_vectors_rad_per_m[3u * ki + 1u];
        const double kz = desc.k_vectors_rad_per_m[3u * ki + 2u];
        Floquet1DPencil pen{};
        std::vector<CertifiedMode1D> all_modes;
        bool ug = false;
        if (!solve_floquet_1d_single_k(desc, kx, ky, kz, pen, all_modes, ug, err_out, v21_ptr, piezo, v22_ptr)) {
            return false;
        }
        if (ki == 0u) ref_pencil = pen;
        used_gpu_any = used_gpu_any || ug;
        raw_ratio_max = std::max(raw_ratio_max, pen.raw_si_scale_ratio);
        scaled_ratio_max = std::max(scaled_ratio_max, pen.scaled_scale_ratio);

        /* Filter physical positive-frequency modes, excluding:
         *  (a) purely imaginary overdamped viscous boundary-ghost relaxation poles (Re(w) ~ 0, Im(w) >> 0), and
         *  (b) defective Jordan-block FP64 noise around exact zero rigid-body/Goldstone nullspace modes at k = 0
         *      (where |omega| ~ sqrt(eps)*w_ref and the quadratic stiffness energy x^H K x vanishes to machine precision). */
        const double kqq_f = pen.K_qq.frob_norm();
        const double kuu_f = pen.K_uu.frob_norm();
        const double kgg_f = pen.K_gg.frob_norm();
        std::vector<CertifiedMode1D> pos_modes;
        for (const auto &m : all_modes) {
            if (!std::isfinite(m.omega_rad_s.real()) || !std::isfinite(m.omega_rad_s.imag())) continue;
            if (m.omega_rad_s.real() <= 1.0e-3) continue;
            if (m.omega_rad_s.real() <= 1.0e-9 * std::fabs(m.omega_rad_s.imag())) continue;
            if (std::abs(m.omega_rad_s) < 1.0e-5 * pen.omega_ref) {
                double e_stiff = 0.0;
                double e_denom = 0.0;
                if (pen.n_q > 0) {
                    e_stiff += quad_form(pen.K_qq, m.q).real();
                    const double qn = vec_l2(m.q);
                    e_denom += kqq_f * qn * qn;
                }
                if (pen.n_u > 0) {
                    e_stiff += quad_form(pen.K_uu, m.u).real();
                    const double un = vec_l2(m.u);
                    e_denom += kuu_f * un * un;
                }
                if (pen.n_g_visc > 0) {
                    e_stiff += quad_form(pen.K_gg, m.g).real();
                    const double gn = vec_l2(m.g);
                    e_denom += kgg_f * gn * gn;
                }
                if (pen.n_q > 0 && pen.n_u > 0) {
                    const auto kqu_u = matvec(pen.K_qu, m.u);
                    Complex cross(0.0, 0.0);
                    for (int i = 0; i < pen.n_q; ++i) cross += std::conj(m.q[static_cast<size_t>(i)]) * kqu_u[static_cast<size_t>(i)];
                    e_stiff += 2.0 * cross.real();
                }
                if (pen.n_q > 0 && pen.n_g_visc > 0) {
                    const auto kqg_g = matvec(pen.K_qg, m.g);
                    Complex cross(0.0, 0.0);
                    for (int i = 0; i < pen.n_q; ++i) cross += std::conj(m.q[static_cast<size_t>(i)]) * kqg_g[static_cast<size_t>(i)];
                    e_stiff += 2.0 * cross.real();
                }
                if (pen.n_u > 0 && pen.n_g_visc > 0) {
                    const auto kug_g = matvec(pen.K_ug, m.g);
                    Complex cross(0.0, 0.0);
                    for (int i = 0; i < pen.n_u; ++i) cross += std::conj(m.u[static_cast<size_t>(i)]) * kug_g[static_cast<size_t>(i)];
                    e_stiff += 2.0 * cross.real();
                }
                if (std::fabs(e_stiff) <= 1.0e-11 * (e_denom + kEpsMinResidual)) {
                    continue; /* Exact zero-frequency rigid-body / Goldstone nullspace mode */
                }
            }
            if (desc.target_kind == kTargetWindow) {
                if (m.omega_rad_s.real() < desc.omega_min_rad_s ||
                    m.omega_rad_s.real() > desc.omega_max_rad_s) {
                    continue;
                }
            }
            pos_modes.push_back(m);
        }

        if (desc.target_kind == kTargetNearest) {
            const double wt = desc.target_omega_rad_s;
            std::sort(pos_modes.begin(), pos_modes.end(), [wt](const CertifiedMode1D &a, const CertifiedMode1D &b) {
                return std::fabs(a.omega_rad_s.real() - wt) < std::fabs(b.omega_rad_s.real() - wt);
            });
        } else {
            std::sort(pos_modes.begin(), pos_modes.end(), [](const CertifiedMode1D &a, const CertifiedMode1D &b) {
                return a.omega_rad_s.real() < b.omega_rad_s.real();
            });
        }

        const size_t keep = std::min<size_t>(pos_modes.size(), req);
        pos_modes.resize(keep);
        if (desc.target_kind == kTargetNearest) {
            std::sort(pos_modes.begin(), pos_modes.end(), [](const CertifiedMode1D &a, const CertifiedMode1D &b) {
                return a.omega_rad_s.real() < b.omega_rad_s.real();
            });
        }

        for (const auto &m : pos_modes) {
            if (!std::isfinite(m.max_block_residual) || m.max_block_residual > resid_tol) {
                std::ostringstream ess;
                ess << std::scientific << std::setprecision(3)
                    << "solve_floquet_1d_ext: unscaled block residual " << m.max_block_residual
                    << " (eps_q=" << m.eps_q << ", eps_u=" << m.eps_u << ", eps_v=" << m.eps_v
                    << ", eps_g=" << m.eps_g << ", omega_re=" << m.omega_rad_s.real()
                    << ") exceeded tolerance " << resid_tol
                    << " at k_idx=" << ki;
                err_out = ess.str();
                return false;
            }
        }
        selected_per_k[ki] = std::move(pos_modes);
    }

    /* Dimensionally homogeneous M_track(omega_ref) branch tracking */
    const auto branch_ids = track_branches_m_track(ref_pencil, selected_per_k);

    const uint32_t cap = out.capacity_modes_per_k;
    const int export_n_u = (ref_pencil.base_n_u > 0 || ref_pencil.n_u == 0)
                               ? ref_pencil.base_n_u
                               : ref_pencil.n_u;
    const uint32_t want_stride = static_cast<uint32_t>(2 * (ref_pencil.n_q + export_n_u));
    uint32_t total_found = 0u;

    for (uint32_t ki = 0; ki < nk; ++ki) {
        const uint32_t nf = static_cast<uint32_t>(selected_per_k[ki].size());
        out.out_modes_found_per_k[ki] = nf;
        total_found += nf;
        for (uint32_t mi = 0; mi < cap; ++mi) {
            const size_t slot = static_cast<size_t>(ki) * cap + mi;
            if (mi < nf) {
                const auto &m = selected_per_k[ki][mi];
                out.out_omega_re_rad_s[slot] = m.omega_rad_s.real();
                out.out_omega_im_rad_s[slot] = m.omega_rad_s.imag();
                out.out_chi_ph[slot] = m.chi_ph;
                out.out_eps_q[slot] = m.eps_q;
                out.out_eps_u[slot] = m.eps_u;
                out.out_eps_v[slot] = m.eps_v;
                out.out_max_block_residual[slot] = m.max_block_residual;
                out.out_branch_id[slot] = branch_ids[ki][mi];
                if (out.out_modes_q_u_re_im != nullptr && out.mode_stride_doubles >= want_stride) {
                    double *dst = out.out_modes_q_u_re_im + slot * static_cast<size_t>(out.mode_stride_doubles);
                    size_t off = 0;
                    for (const auto &c : m.q) { dst[off++] = c.real(); dst[off++] = c.imag(); }
                    if (ref_pencil.split_pairs.empty()) {
                        for (const auto &c : m.u) { dst[off++] = c.real(); dst[off++] = c.imag(); }
                    } else {
                        std::vector<Complex> u_exp(m.u.begin(), m.u.begin() + export_n_u);
                        for (const auto &sp : ref_pencil.split_pairs) {
                            u_exp[static_cast<size_t>(sp.first)] =
                                0.5 * (m.u[static_cast<size_t>(sp.first)] + m.u[static_cast<size_t>(sp.second)]);
                        }
                        for (const auto &c : u_exp) { dst[off++] = c.real(); dst[off++] = c.imag(); }
                    }
                }
            } else {
                out.out_omega_re_rad_s[slot] = 0.0;
                out.out_omega_im_rad_s[slot] = 0.0;
                out.out_chi_ph[slot] = 0.0;
                out.out_eps_q[slot] = 0.0;
                out.out_eps_u[slot] = 0.0;
                out.out_eps_v[slot] = 0.0;
                out.out_max_block_residual[slot] = 0.0;
                out.out_branch_id[slot] = 0u;
            }
        }
    }

    out.out_used_gpu = used_gpu_any ? 1u : 0u;
    out.out_n_q_dof = static_cast<uint32_t>(ref_pencil.n_q);
    out.out_n_u_dof = static_cast<uint32_t>(export_n_u);
    out.out_total_modes_found = total_found;
    out.out_raw_si_scale_ratio = raw_ratio_max;
    out.out_scaled_scale_ratio = scaled_ratio_max;
    return true;
}

} // namespace

bool solve_floquet_1d_v22(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    fullmag_fdm_floquet_1d_ext_result_v1 &out,
    std::string &err_out)
{
    return solve_floquet_1d_impl(desc, v21, v22, nullptr, out, err_out);
}

bool solve_floquet_1d_v21(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    fullmag_fdm_floquet_1d_ext_result_v1 &out,
    std::string &err_out)
{
    return solve_floquet_1d_impl(desc, v21, nullptr, nullptr, out, err_out);
}

bool solve_floquet_1d_piezo(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    const fullmag_fdm_floquet_1d_piezo_desc_v1 &piezo,
    fullmag_fdm_floquet_1d_ext_result_v1 &out,
    std::string &err_out)
{
    return solve_floquet_1d_impl(desc, nullptr, nullptr, &piezo, out, err_out);
}

bool solve_floquet_1d_ext(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    fullmag_fdm_floquet_1d_ext_result_v1 &out,
    std::string &err_out)
{
    return solve_floquet_1d_impl(desc, nullptr, nullptr, nullptr, out, err_out);
}

/* ============================================================================
 * Public Entrypoint 2: 3D Virieux Harmonic Balance Driven Frequency-Response
 *   CPU: oneMKL PARDISO mtype=13
 *   GPU: NVIDIA cuDSS CUDSS_C_64F (CUDSS_DATA_NPIVOTS == 0 verified!)
 * ============================================================================ */

namespace {

bool solve_harmonic_balance_3d_impl(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 &desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    const fullmag_fdm_piezo_desc_v1 *piezo,
    fullmag_fdm_harmonic_balance_3d_result_v1 &out,
    std::string &err_out,
    double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_phi_e_re_im, uint64_t phi_e_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count)
{
    err_out.clear();
    if (desc.abi_version != FULLMAG_FDM_HARMONIC_BALANCE_3D_ABI_V1 ||
        (desc.struct_size != sizeof(fullmag_fdm_harmonic_balance_3d_desc_v1) &&
         desc.struct_size != sizeof(fullmag_fdm_harmonic_balance_3d_desc_susceptibility_v1)) ||
        out.abi_version != FULLMAG_FDM_HARMONIC_BALANCE_3D_ABI_V1 ||
        out.struct_size != sizeof(fullmag_fdm_harmonic_balance_3d_result_v1)) {
        err_out = "solve_harmonic_balance_3d: ABI version or struct_size mismatch";
        return false;
    }
    if (desc.mech_desc == nullptr || desc.freq_count == 0u || desc.frequencies_hz == nullptr ||
        desc.m0_aos == nullptr || desc.ms_cell == nullptr || desc.aex_cell == nullptr ||
        desc.alpha_cell == nullptr) {
        err_out = "solve_harmonic_balance_3d: null required input pointer";
        return false;
    }
    if (v22 != nullptr) {
        if (v22->abi_version != FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 ||
            v22->struct_size != sizeof(fullmag_fdm_spectral_v22_interfaces_desc_v1)) {
            err_out = "solve_harmonic_balance_3d_v22: v22 ABI version or struct_size mismatch";
            return false;
        }
        if (v22->interface_count > 0u && v22->interfaces == nullptr) {
            err_out = "solve_harmonic_balance_3d_v22: null interfaces pointer with nonzero interface_count";
            return false;
        }
    }

    std::vector<ParsedSpectralV21Entry> v21_mats;
    bool any_barnett_v21 = false, any_shape_v21 = false;
    if (!parse_spectral_v21_desc(v21, desc.mech_desc->material_count, v21_mats,
                                 any_barnett_v21, any_shape_v21, err_out)) {
        return false;
    }
    const bool any_v21_active = any_barnett_v21 || any_shape_v21;
    double *susceptibility = nullptr;
    if (desc.struct_size == sizeof(fullmag_fdm_harmonic_balance_3d_desc_susceptibility_v1)) {
        const auto *fields = reinterpret_cast<const fullmag_fdm_harmonic_balance_3d_desc_susceptibility_v1 *>(&desc);
        susceptibility = fields->out_susceptibility;
        if ((!susceptibility && fields->susceptibility_double_count != 0u) ||
            (susceptibility && fields->susceptibility_double_count < 22ull * desc.freq_count)) {
            err_out = "invalid coupled susceptibility output buffer";
            return false;
        }
    }
    if (out.out_m_complex_re_im == nullptr ||
        out.out_mean_delta_u_re_im == nullptr || out.out_disp_amplitude_m == nullptr ||
        out.out_absorbed_power_w == nullptr || out.out_eps_q == nullptr ||
        out.out_eps_u == nullptr || out.out_max_block_residual == nullptr) {
        err_out = "solve_harmonic_balance_3d: null required output buffer";
        return false;
    }

    /* 1. Reuse Task 9 CpuHpcWorkspace for exact 3D Virieux staggered topology, materials, BCs & drives */
    CpuHpcWorkspace ws{};
    if (!cpu::cpu_hpc_workspace_init(ws, *desc.mech_desc, desc.mech_ext, err_out)) {
        return false;
    }
    if (desc.include_mechanics != 0u && v22 != nullptr && v22->interface_count > 0u) {
        const uint32_t nmat = desc.mech_desc->material_count;
        std::vector<uint32_t> mat_kin(nmat, FULLMAG_FDM_KINEMATICS_SMALL_STRAIN);
        std::vector<uint32_t> mat_con(nmat, FULLMAG_FDM_CONSTITUTIVE_SVK);
        fullmag_fdm_elastodynamics_v22_desc_v1 v22_ws{};
        v22_ws.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
        v22_ws.struct_size = static_cast<uint32_t>(sizeof(v22_ws));
        v22_ws.kinematics = FULLMAG_FDM_KINEMATICS_SMALL_STRAIN;
        v22_ws.newton_max_iterations = 1u;
        v22_ws.load_steps = 1u;
        v22_ws.material_count = nmat;
        v22_ws.newton_rtol = 1.0e-10;
        v22_ws.newton_atol = 1.0e-12;
        v22_ws.mat_kinematics = mat_kin.data();
        v22_ws.mat_constitutive_model = mat_con.data();
        v22_ws.interfaces = v22->interfaces;
        v22_ws.interface_count = v22->interface_count;
        if (!cpu::cpu_hpc_set_v22(ws, v22_ws, err_out)) {
            return false;
        }
    }
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const uint64_t n_cells = ws.n_cells;
    if ((out_u_cell_re_im == nullptr && u_double_count != 0u) ||
        (out_u_cell_re_im != nullptr && n_cells > u_double_count / (6ull * desc.freq_count))) {
        err_out = "solve_harmonic_balance_3d: displacement phasor buffer too short";
        return false;
    }
    if ((out_phi_e_re_im == nullptr && phi_e_double_count != 0u) ||
        (out_phi_e_re_im != nullptr && n_cells > phi_e_double_count / (2ull * desc.freq_count))) {
        err_out = "solve_harmonic_balance_3d: electric potential phasor buffer too short";
        return false;
    }
    const bool output_tensors = out_strain || out_stress;
    if ((output_tensors && (!desc.include_mechanics || !desc.freq_count ||
            n_cells > tensor_double_count / (12ull * desc.freq_count) ||
            n_cells > std::numeric_limits<size_t>::max() / sizeof(double) / (12ull * desc.freq_count))) ||
        (!output_tensors && tensor_double_count)) {
        err_out = "harmonic strain/stress requires active mechanics and a full six-component complex tensor buffer";
        return false;
    }
    if (n_cells > UINT32_MAX || out.n_cells != static_cast<uint32_t>(n_cells) || out.freq_count != desc.freq_count) {
        err_out = "solve_harmonic_balance_3d: output dimension mismatch";
        return false;
    }
    if (ws.plane_stress_2d) {
        err_out = "solve_harmonic_balance_3d: PlaneStress2D is not supported in 3D harmonic balance";
        return false;
    }
    if (ws.pml.enabled) {
        err_out = "solve_harmonic_balance_3d: AdeCfsPml boundary conditions are not supported in 3D harmonic balance "
                  "(use Lysmer-Kuhlemeyer dashpots, Sponge ABL, Free, or Clamped BCs)";
        return false;
    }
    {
        const double kx_chk = desc.k_vector_rad_per_m[0];
        const double ky_chk = desc.k_vector_rad_per_m[1];
        const double kz_chk = desc.k_vector_rad_per_m[2];
        if (!std::isfinite(kx_chk) || !std::isfinite(ky_chk) || !std::isfinite(kz_chk)) {
            err_out = "solve_harmonic_balance_3d: k_vector_rad_per_m must be finite";
            return false;
        }
        if (std::fabs(kx_chk) > 1.0e-12 || std::fabs(ky_chk) > 1.0e-12 || std::fabs(kz_chk) > 1.0e-12) {
            err_out = "solve_harmonic_balance_3d: nonzero Bloch wavevector k != 0 is not supported in 3D harmonic balance "
                      "(use 1D-in-z Floquet for k != 0 dispersion, or k = [0, 0, 0] for 3D harmonic response)";
            return false;
        }
    }
    if (desc.include_demag != 0u &&
        (ws.periodic[0] != 0u || ws.periodic[1] != 0u || ws.periodic[2] != 0u)) {
        err_out = "solve_harmonic_balance_3d: 3D Newell demagnetization does not support periodic boundary conditions";
        return false;
    }
    for (const auto &dm : ws.drives.meta) {
        if (dm.kind != 2u) {
            err_out = "solve_harmonic_balance_3d: non-harmonic time-domain acoustic drive (kind=" +
                      std::to_string(dm.kind) + ") is not supported in frequency-domain harmonic balance";
            return false;
        }
    }
    const double gamma0 = (desc.gamma0_m_a_s > 0.0) ? desc.gamma0_m_a_s : kDefaultGamma0;
    const double vc = ws.vc;
    const bool include_mech = (desc.include_mechanics != 0u);
    const bool include_mag_damp = (desc.include_mag_damping != 0u);
    const bool include_mech_damp = (desc.include_mech_damping != 0u);

    /* 1b. Optional Track B1 piezoelectric 8-octant FVM topology & K_{phi,phi} assembly */
    std::vector<Complex> piezo_bc_phasors;
    if (piezo != nullptr) {
        fullmag_fdm_piezo_desc_v1 piezo_cfg = *piezo;
        piezo_cfg.gauss_solver_policy = FULLMAG_FDM_PIEZO_GAUSS_SOLVER_PCG;
        if (!cpu::cpu_hpc_set_piezo(ws, piezo_cfg, err_out)) {
            return false;
        }
        piezo_bc_phasors.resize(ws.piezo.bcs.size(), Complex(0.0, 0.0));
        for (size_t bi = 0; bi < ws.piezo.bcs.size(); ++bi) {
            const auto &bc = ws.piezo.bcs[bi];
            if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_GROUNDED) {
                piezo_bc_phasors[bi] = Complex(0.0, 0.0);
            } else if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_DIRICHLET_POTENTIAL ||
                       bc.kind == FULLMAG_FDM_ELECTRIC_BC_IDT_VOLTAGE) {
                const double pr = bc.voltage_phasor_re_im[0];
                const double pi = bc.voltage_phasor_re_im[1];
                if (!std::isfinite(pr) || !std::isfinite(pi)) {
                    err_out = "solve_harmonic_balance_3d: non-finite electric BC voltage_phasor_re_im";
                    return false;
                }
                if (pr != 0.0 || pi != 0.0) {
                    piezo_bc_phasors[bi] = Complex(pr, pi);
                } else {
                    piezo_bc_phasors[bi] = bc.voltage_v * std::polar(1.0, bc.phase_rad);
                }
            }
        }
    }

    /* 2. Index FM cells and build local tangent frames */
    std::vector<int> q_pair_of_cell(static_cast<size_t>(n_cells), -1);
    std::vector<uint64_t> cell_of_qpair;
    std::vector<std::array<double, 3>> m0_cell(static_cast<size_t>(n_cells));
    std::vector<std::array<double, 3>> e1_cell(static_cast<size_t>(n_cells));
    std::vector<std::array<double, 3>> e2_cell(static_cast<size_t>(n_cells));
    double ms_ref = 0.0, rho_ref = 0.0;

    for (uint64_t c = 0; c < n_cells; ++c) {
        const uint16_t mid = ws.material_id_mask[c];
        if (mid > 0u) rho_ref = std::max(rho_ref, ws.materials[mid].rho);
        if (desc.ms_cell[c] > 0.0) {
            q_pair_of_cell[c] = static_cast<int>(cell_of_qpair.size());
            cell_of_qpair.push_back(c);
            ms_ref = std::max(ms_ref, desc.ms_cell[c]);
            build_tangent_basis(desc.m0_aos + 3u * c,
                                e1_cell[c].data(), e2_cell[c].data(), m0_cell[c].data());
        }
    }
    const int n_fm = static_cast<int>(cell_of_qpair.size());
    const int n_q = 2 * n_fm;
    fullmag::spectral::CartesianMagneticProbes probes;
    if (susceptibility) {
        if (n_fm == 0) {
            err_out = "coupled susceptibility requires a nonempty magnetic volume";
            return false;
        }
        probes.resize(n_q);
        probes.magnetic_volume_m3 = n_fm * vc;
    }

    const bool has_schoenberg = include_mech && ws.v22.has_schoenberg;
    const int n_u_base = include_mech ? static_cast<int>(ws.n_dof) : 0;
    const int n_u_split = has_schoenberg ? static_cast<int>(ws.v22.split_faces.size()) : 0;
    const int n_u = n_u_base + n_u_split;
    const int n_g_base = include_mech ? static_cast<int>(ws.ghost_edges.size()) : 0;
    const int n_g_slip = has_schoenberg ? static_cast<int>(ws.v22.slip_edges.size()) : 0;
    const int n_g = n_g_base + n_g_slip;
    const int n_phi = ws.piezo.active ? static_cast<int>(ws.piezo.n_dof) : 0;
    const int n_tot = n_q + n_u + n_g + n_phi;
    if (n_tot <= 0) {
        err_out = "solve_harmonic_balance_3d: empty 3D harmonic balance system";
        return false;
    }
    if (desc.include_demag != 0u && n_fm > 512) {
        err_out = "solve_harmonic_balance_3d: exact 3D Newell demag in direct sparse harmonic balance "
                  "supports up to 512 ferromagnetic cells (got " + std::to_string(n_fm) + ")";
        return false;
    }
    if (ms_ref <= 0.0) ms_ref = 140.0e3;
    if (rho_ref <= 0.0) rho_ref = 5170.0;

    /* 3. Reference frequency & congruent scaling S = diag(I_q, u_ref * I_u, gamma_ref * I_g, phi_ref * I_phi) */
    double f_sum = 0.0;
    for (uint32_t fi = 0; fi < desc.freq_count; ++fi) {
        if (!std::isfinite(desc.frequencies_hz[fi]) || desc.frequencies_hz[fi] <= 0.0) {
            err_out = "solve_harmonic_balance_3d: frequencies_hz must be finite and strictly positive";
            return false;
        }
        f_sum += desc.frequencies_hz[fi];
    }
    const double mu0_eff = any_v21_active ? fullmag::fdm::mel::vacuum_permeability : kMu0;
    const double w_ref = kTwoPi * (f_sum / static_cast<double>(desc.freq_count));
    const double c_ref = (n_q == 0)
        ? (rho_ref * vc * w_ref)
        : ((mu0_eff * ms_ref * vc) / gamma0);
    const double e_scale = c_ref * w_ref;
    const double u_ref = (n_q == 0)
        ? 1.0
        : std::sqrt((mu0_eff * ms_ref) / (gamma0 * rho_ref * w_ref));
    const double h_ref = std::min({ws.dx, ws.dy, ws.dz});
    const double g_ref = u_ref / h_ref;
    double phi_ref = 1.0;
    if (n_phi > 0) {
        double eps_sum = 0.0;
        uint64_t pcnt = 0u;
        for (const auto &cd : ws.piezo.cells) {
            const uint16_t pmid = ws.material_id_mask[cd.cell_idx];
            if (pmid > 0u && pmid < ws.piezo.materials.size() && ws.piezo.materials[pmid].active) {
                const auto &pm = ws.piezo.materials[pmid];
                eps_sum += (pm.eps_s[0][0] + pm.eps_s[1][1] + pm.eps_s[2][2]) / 3.0;
                ++pcnt;
            }
        }
        const double eps_ref = (pcnt > 0u) ? (eps_sum / static_cast<double>(pcnt)) : piezo_common::kEps0;
        phi_ref = h_ref * std::sqrt(e_scale / std::max(eps_ref * vc, 1.0e-90));
    }

    std::vector<double> dof_scale(static_cast<size_t>(n_tot), 1.0);
    for (int i = 0; i < n_u; ++i) dof_scale[static_cast<size_t>(n_q + i)] = u_ref;
    for (int i = 0; i < n_g; ++i) dof_scale[static_cast<size_t>(n_q + n_u + i)] = g_ref;
    for (int i = 0; i < n_phi; ++i) dof_scale[static_cast<size_t>(n_q + n_u + n_g + i)] = phi_ref;

    const double inv_e = 1.0 / e_scale;

    /* 4. Reconstruct static equilibrium strain eps0 and rotation rot0 from certified u0_cell_aos */
    std::vector<std::array<double, 6>> eps0_cell;
    std::vector<std::array<double, 3>> rot0_cell;
    reconstruct_static_strain_and_rot_from_cell_u0(ws, desc.u0_cell_aos, eps0_cell, rot0_cell);

    /* 5. Assemble unscaled SI sparse operators L, B1, M2 and scaled versions simultaneously!
     *    Unscaled equation: (L_si + i*omega*B1_si - omega^2*M2_si) x = f_si
     *    Scaled equation:   (L_s  + i*w_s  *B1_s  - w_s^2  *M2_s ) x_s = f_s
     *    where w_s = omega / w_ref,
     *          L_s(r,c)  = (S_r * S_c / e_scale) * L_si(r,c)
     *          B1_s(r,c) = (S_r * S_c * w_ref / e_scale) * B1_si(r,c)
     *          M2_s(r,c) = (S_r * S_c * w_ref^2 / e_scale) * M2_si(r,c) */
    HarmonicSparseBuilder sb_si(n_tot);
    HarmonicSparseBuilder sb_scaled(n_tot);

    auto add_L_both = [&](int r, int c, Complex v_si) {
        if (r < 0 || c < 0 || (v_si.real() == 0.0 && v_si.imag() == 0.0)) return;
        sb_si.add_L(r, c, v_si);
        sb_scaled.add_L(r, c, v_si * (dof_scale[static_cast<size_t>(r)] * dof_scale[static_cast<size_t>(c)] * inv_e));
    };
    auto add_B1_both = [&](int r, int c, Complex v_si) {
        if (r < 0 || c < 0 || (v_si.real() == 0.0 && v_si.imag() == 0.0)) return;
        sb_si.add_B1(r, c, v_si);
        sb_scaled.add_B1(r, c, v_si * (dof_scale[static_cast<size_t>(r)] * dof_scale[static_cast<size_t>(c)] * w_ref * inv_e));
    };
    auto add_M2_both = [&](int r, int c, Complex v_si) {
        if (r < 0 || c < 0 || (v_si.real() == 0.0 && v_si.imag() == 0.0)) return;
        sb_si.add_M2(r, c, v_si);
        sb_scaled.add_M2(r, c, v_si * (dof_scale[static_cast<size_t>(r)] * dof_scale[static_cast<size_t>(c)] * w_ref * w_ref * inv_e));
    };

    using LinExpr3D = HarmonicStencil;
    std::vector<HarmonicTensorCell> tensor_cells(output_tensors ? static_cast<size_t>(n_cells) : 0);

    auto add_bilinear_L = [&](double coeff, const LinExpr3D &a, const LinExpr3D &b) {
        if (coeff == 0.0) return;
        for (const auto &ta : a)
            for (const auto &tb : b)
                add_L_both(ta.dof, tb.dof, Complex(coeff * ta.w * tb.w, 0.0));
    };
    auto add_bilinear_B1 = [&](double coeff, const LinExpr3D &a, const LinExpr3D &b) {
        if (coeff == 0.0) return;
        for (const auto &ta : a)
            for (const auto &tb : b)
                add_B1_both(ta.dof, tb.dof, Complex(coeff * ta.w * tb.w, 0.0));
    };

    auto cell_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> uint64_t {
        return (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
    };
    auto fx_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int {
        const int32_t d = ws.faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix].dof_idx;
        return (d >= 0) ? (n_q + static_cast<int>(d)) : -1;
    };
    auto fy_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int {
        const int32_t d = ws.faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix].dof_idx;
        return (d >= 0) ? (n_q + static_cast<int>(d)) : -1;
    };
    auto fz_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int {
        const int32_t d = ws.faces_z[(static_cast<uint64_t>(iz) * ny + iy) * nx + ix].dof_idx;
        return (d >= 0) ? (n_q + static_cast<int>(d)) : -1;
    };
    auto face_dof = [&](uint8_t axis, int32_t f) -> int {
        if (f < 0) return -1;
        int32_t d = -1;
        if (axis == 0u) d = ws.faces_x[static_cast<size_t>(f)].dof_idx;
        else if (axis == 1u) d = ws.faces_y[static_cast<size_t>(f)].dof_idx;
        else d = ws.faces_z[static_cast<size_t>(f)].dof_idx;
        return (d >= 0) ? (n_q + static_cast<int>(d)) : -1;
    };
    auto split_face_plus_dof = [&](uint8_t axis, int32_t f) -> int {
        if (f < 0) return -1;
        if (has_schoenberg) {
            const uint32_t sp = ws.v22.face_to_split[axis][static_cast<size_t>(f)];
            if (sp != UINT32_MAX) return n_q + n_u_base + static_cast<int>(sp);
        }
        return face_dof(axis, f);
    };
    auto fx_idx_of = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix);
    };
    auto fy_idx_of = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix);
    };
    auto fz_idx_of = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * ny + iy) * nx + ix);
    };
    auto slip_edge_dof = [&](int fam, size_t ei) -> int {
        if (!has_schoenberg) return -1;
        const uint32_t se = ws.v22.edge_to_slip[fam][ei];
        return (se != UINT32_MAX) ? (n_q + n_u + n_g_base + static_cast<int>(se)) : -1;
    };

    /* 5A. Magnetic Blocks (Zeeman, B_qq, Bond Exchange, optional 3D Newell Demag) */
    const double kx = desc.k_vector_rad_per_m[0];
    const double ky = desc.k_vector_rad_per_m[1];
    const double kz = desc.k_vector_rad_per_m[2];
    const Complex bloch_wrap[3] = {
        std::exp(Complex(0.0, -kx * static_cast<double>(nx) * ws.dx)),
        std::exp(Complex(0.0, -ky * static_cast<double>(ny) * ws.dy)),
        std::exp(Complex(0.0, -kz * static_cast<double>(nz) * ws.dz)),
    };

    std::vector<Complex> f_si(static_cast<size_t>(n_tot), Complex(0.0, 0.0));

    for (int f = 0; f < n_fm; ++f) {
        const uint64_t c = cell_of_qpair[static_cast<size_t>(f)];
        const double ms_c = desc.ms_cell[c];
        const double al_c = include_mag_damp ? desc.alpha_cell[c] : 0.0;
        const double ck = (mu0_eff * ms_c * vc) / gamma0;
        const int r0 = 2 * f;

        /* -i*omega * B_qq -> B1_si = -B_qq = ck * [[+alpha, -1], [+1, +alpha]] */
        add_B1_both(r0 + 0, r0 + 0, Complex(+ck * al_c, 0.0));
        add_B1_both(r0 + 0, r0 + 1, Complex(-ck, 0.0));
        add_B1_both(r0 + 1, r0 + 0, Complex(+ck, 0.0));
        add_B1_both(r0 + 1, r0 + 1, Complex(+ck * al_c, 0.0));

        /* Zeeman static parallel stiffness */
        const double *he = (desc.h_ext_cell_aos != nullptr) ? (desc.h_ext_cell_aos + 3u * c) : desc.h_ext_a_m;
        const double k_zee = mu0_eff * ms_c * vc * dot3(m0_cell[c].data(), he);
        add_L_both(r0 + 0, r0 + 0, Complex(k_zee, 0.0));
        add_L_both(r0 + 1, r0 + 1, Complex(k_zee, 0.0));

        /* RF magnetic excitation RHS: f_q[a] = +mu0 * Ms * Vc * (e_a . H_rf) */
        Complex hrf[3]{};
        if (desc.h_rf_cell_re_im != nullptr) {
            hrf[0] = Complex(desc.h_rf_cell_re_im[6u * c + 0u], desc.h_rf_cell_re_im[6u * c + 1u]);
            hrf[1] = Complex(desc.h_rf_cell_re_im[6u * c + 2u], desc.h_rf_cell_re_im[6u * c + 3u]);
            hrf[2] = Complex(desc.h_rf_cell_re_im[6u * c + 4u], desc.h_rf_cell_re_im[6u * c + 5u]);
        } else {
            hrf[0] = Complex(desc.h_rf_re_a_m[0], desc.h_rf_im_a_m[0]);
            hrf[1] = Complex(desc.h_rf_re_a_m[1], desc.h_rf_im_a_m[1]);
            hrf[2] = Complex(desc.h_rf_re_a_m[2], desc.h_rf_im_a_m[2]);
        }
        const double pref_rf = mu0_eff * ms_c * vc;
        if (susceptibility) {
            for (int axis = 0; axis < 3; ++axis) {
                probes.loads[axis][r0] = pref_rf * e1_cell[c][axis];
                probes.loads[axis][r0 + 1] = pref_rf * e2_cell[c][axis];
            }
        }
        f_si[static_cast<size_t>(r0 + 0)] += pref_rf * (e1_cell[c][0] * hrf[0] + e1_cell[c][1] * hrf[1] + e1_cell[c][2] * hrf[2]);
        f_si[static_cast<size_t>(r0 + 1)] += pref_rf * (e2_cell[c][0] * hrf[0] + e2_cell[c][1] * hrf[1] + e2_cell[c][2] * hrf[2]);
    }

    /* 3D Bond Exchange */
    if (desc.include_exchange != 0u) {
        const double inv_h[3] = {ws.inv_dx, ws.inv_dy, ws.inv_dz};
        const uint32_t dims_u[3] = {nx, ny, nz};
        for (uint32_t iz = 0; iz < nz; ++iz) {
            for (uint32_t iy = 0; iy < ny; ++iy) {
                for (uint32_t ix = 0; ix < nx; ++ix) {
                    const uint64_t ca = cell_idx(ix, iy, iz);
                    const int fa = q_pair_of_cell[ca];
                    if (fa < 0) continue;
                    const uint32_t pos[3] = {ix, iy, iz};
                    for (int ax = 0; ax < 3; ++ax) {
                        const bool per = (ws.periodic[ax] != 0u);
                        if (!per && pos[ax] + 1u >= dims_u[ax]) continue;
                        const bool wraps = (per && pos[ax] + 1u == dims_u[ax]);
                        uint32_t nb[3] = {ix, iy, iz};
                        nb[ax] = (pos[ax] + 1u) % dims_u[ax];
                        const uint64_t cb = cell_idx(nb[0], nb[1], nb[2]);
                        const int fb = q_pair_of_cell[cb];
                        if (fb < 0) continue;
                        const double aa = desc.aex_cell[ca], ab = desc.aex_cell[cb];
                        if (!(aa > 0.0 && ab > 0.0)) continue;
                        const double a_bond = (2.0 * aa * ab) / (aa + ab);
                        const double J_ab = 2.0 * a_bond * vc * inv_h[ax] * inv_h[ax];
                        const Complex ph = wraps ? bloch_wrap[ax] : Complex(1.0, 0.0);
                        const Complex phc = std::conj(ph);
                        const double mdot = dot3(m0_cell[ca].data(), m0_cell[cb].data());
                        const int ra = 2 * fa, rb = 2 * fb;
                        add_L_both(ra + 0, ra + 0, Complex(J_ab * mdot, 0.0));
                        add_L_both(ra + 1, ra + 1, Complex(J_ab * mdot, 0.0));
                        add_L_both(rb + 0, rb + 0, Complex(J_ab * mdot, 0.0));
                        add_L_both(rb + 1, rb + 1, Complex(J_ab * mdot, 0.0));
                        const double *ea[2] = {e1_cell[ca].data(), e2_cell[ca].data()};
                        const double *eb[2] = {e1_cell[cb].data(), e2_cell[cb].data()};
                        for (int r = 0; r < 2; ++r) {
                            for (int s = 0; s < 2; ++s) {
                                const double ed = dot3(ea[r], eb[s]);
                                add_L_both(ra + r, rb + s, Complex(-J_ab * ed, 0.0) * ph);
                                add_L_both(rb + s, ra + r, Complex(-J_ab * ed, 0.0) * phc);
                            }
                        }
                    }
                }
            }
        }
    }

    /* Optional 3D Exact Newell Demag (for N_FM <= 512) */
    if (desc.include_demag != 0u && n_fm > 0) {
        std::vector<std::array<uint32_t, 3>> coords(static_cast<size_t>(n_fm));
        for (int f = 0; f < n_fm; ++f) {
            const uint64_t c = cell_of_qpair[static_cast<size_t>(f)];
            const uint32_t ix = static_cast<uint32_t>(c % nx);
            const uint32_t rem = static_cast<uint32_t>(c / nx);
            coords[static_cast<size_t>(f)] = {{ix, rem % ny, rem / ny}};
        }
        for (int fa = 0; fa < n_fm; ++fa) {
            const uint64_t ca = cell_of_qpair[static_cast<size_t>(fa)];
            const double msa = desc.ms_cell[ca];
            const double *ea[2] = {e1_cell[ca].data(), e2_cell[ca].data()};
            double hd0[3]{0.0, 0.0, 0.0};
            for (int fb = 0; fb < n_fm; ++fb) {
                const uint64_t cb = cell_of_qpair[static_cast<size_t>(fb)];
                const double msb = desc.ms_cell[cb];
                const double *eb[2] = {e1_cell[cb].data(), e2_cell[cb].data()};
                const double rx = (static_cast<double>(coords[static_cast<size_t>(fa)][0]) -
                                   static_cast<double>(coords[static_cast<size_t>(fb)][0])) * ws.dx;
                const double ry = (static_cast<double>(coords[static_cast<size_t>(fa)][1]) -
                                   static_cast<double>(coords[static_cast<size_t>(fb)][1])) * ws.dy;
                const double rz = (static_cast<double>(coords[static_cast<size_t>(fa)][2]) -
                                   static_cast<double>(coords[static_cast<size_t>(fb)][2])) * ws.dz;
                double N3[3][3]{};
                eval_newell_tensor_3d(rx, ry, rz, ws.dx, ws.dy, ws.dz, N3);
                for (int i = 0; i < 3; ++i)
                    for (int j = 0; j < 3; ++j)
                        hd0[i] -= N3[i][j] * msb * m0_cell[cb][j];
                const double pref = mu0_eff * vc * msa * msb;
                for (int r = 0; r < 2; ++r) {
                    for (int s = 0; s < 2; ++s) {
                        double val = 0.0;
                        for (int i = 0; i < 3; ++i)
                            for (int j = 0; j < 3; ++j)
                                val += ea[r][i] * N3[i][j] * eb[s][j];
                        add_L_both(2 * fa + r, 2 * fb + s, Complex(pref * val, 0.0));
                    }
                }
            }
            const double kd0 = mu0_eff * msa * vc * dot3(m0_cell[ca].data(), hd0);
            add_L_both(2 * fa + 0, 2 * fa + 0, Complex(kd0, 0.0));
            add_L_both(2 * fa + 1, 2 * fa + 1, Complex(kd0, 0.0));
        }
    }

    /* 5B. Mechanical Edge Stencils (gamma = 2*eps_edge, omega = omega_edge), Masses, Damping & Drives */
    std::array<std::vector<LinExpr3D>, 3> edge_gamma;
    std::array<std::vector<LinExpr3D>, 3> edge_omega;

    if (include_mech) {
        /* Mass & Rayleigh/ABL/LK-normal diagonal terms on active faces */
        auto add_face_diags = [&](const std::vector<cpu::CpuFaceInfo> &faces) {
            for (const auto &fi : faces) {
                if (fi.dof_idx < 0) continue;
                const int d = n_q + static_cast<int>(fi.dof_idx);
                add_M2_both(d, d, Complex(fi.mass, 0.0));
                if (include_mech_damp) {
                    /* fi.rayleigh_damping & fi.abl_damping have units [1/s]; multiply by fi.mass [kg]
                     * to match fi.impedance_normal [kg/s] in D_uu [kg/s]! */
                    const double damp = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
                    if (damp > 0.0) add_B1_both(d, d, Complex(damp, 0.0));
                }
            }
        };
        add_face_diags(ws.faces_x);
        add_face_diags(ws.faces_y);
        add_face_diags(ws.faces_z);
        if (has_schoenberg) {
            for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
                const auto &sf = ws.v22.split_faces[sp];
                const int d_sp = n_q + n_u_base + static_cast<int>(sp);
                add_M2_both(d_sp, d_sp, Complex(sf.mass_plus, 0.0));
                if (include_mech_damp) {
                    const double damp = sf.mass_plus * (sf.rayleigh_plus + sf.abl_plus);
                    if (damp > 0.0) add_B1_both(d_sp, d_sp, Complex(damp, 0.0));
                }
            }
        }

        /* Edge shear & rotation expressions matching edge_known_gammas_cpu 1:1 */
        for (int fam = 0; fam < 3; ++fam) {
            const uint8_t p_ax = (fam == kEdgeYz) ? 1u : 0u;
            const uint8_t q_ax = (fam == kEdgeXy) ? 1u : 2u;
            const double inv_dq = (q_ax == 0u) ? ws.inv_dx : ((q_ax == 1u) ? ws.inv_dy : ws.inv_dz);
            const double inv_dp = (p_ax == 0u) ? ws.inv_dx : ((p_ax == 1u) ? ws.inv_dy : ws.inv_dz);
            const size_t ne = ws.edges[fam].size();
            edge_gamma[fam].resize(ne);
            edge_omega[fam].resize(ne);

            for (size_t ei = 0; ei < ne; ++ei) {
                const auto &e = ws.edges[fam][ei];
                if (e.kind == kEdgeAir || e.volume <= 0.0) continue;

                LinExpr3D g1, g2;
                auto push_dof = [](LinExpr3D &v, int d, double w) {
                    if (d >= 0 && w != 0.0) v.push_back({d, w});
                };
                auto push_face_avg = [&](LinExpr3D &v, uint8_t ax, int32_t f_idx, double w) {
                    if (f_idx < 0 || w == 0.0) return;
                    if (has_schoenberg && ws.v22.face_to_split[ax][static_cast<size_t>(f_idx)] != UINT32_MAX) {
                        push_dof(v, face_dof(ax, f_idx), 0.5 * w);
                        push_dof(v, split_face_plus_dof(ax, f_idx), 0.5 * w);
                    } else {
                        push_dof(v, face_dof(ax, f_idx), w);
                    }
                };

                if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletP || e.kind == kEdgeGhostP) {
                    if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                        push_face_avg(g1, p_ax, e.f_p_m, -inv_dq);
                        push_face_avg(g1, p_ax, e.f_p_p, +inv_dq);
                    } else if (e.f_p_m >= 0) {
                        push_face_avg(g1, p_ax, e.f_p_m, -2.0 * inv_dq);
                    } else if (e.f_p_p >= 0) {
                        push_face_avg(g1, p_ax, e.f_p_p, +2.0 * inv_dq);
                    }
                } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                    if (e.f_p_m >= 0) push_face_avg(g1, p_ax, e.f_p_m, -2.0 * inv_dq);
                    else if (e.f_p_p >= 0) push_face_avg(g1, p_ax, e.f_p_p, +2.0 * inv_dq);
                }

                if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ || e.kind == kEdgeGhostQ) {
                    if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                        push_face_avg(g2, q_ax, e.f_q_m, -inv_dp);
                        push_face_avg(g2, q_ax, e.f_q_p, +inv_dp);
                    } else if (e.f_q_m >= 0) {
                        push_face_avg(g2, q_ax, e.f_q_m, -2.0 * inv_dp);
                    } else if (e.f_q_p >= 0) {
                        push_face_avg(g2, q_ax, e.f_q_p, +2.0 * inv_dp);
                    }
                } else if (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
                    if (e.f_q_m >= 0) push_face_avg(g2, q_ax, e.f_q_m, -2.0 * inv_dp);
                    else if (e.f_q_p >= 0) push_face_avg(g2, q_ax, e.f_q_p, +2.0 * inv_dp);
                }

                const int sd = slip_edge_dof(fam, ei);
                if (sd >= 0) {
                    const uint32_t se_idx = ws.v22.edge_to_slip[fam][ei];
                    if (ws.v22.slip_edges[se_idx].normal_is_q) g1.push_back({sd, -1.0});
                    else g2.push_back({sd, -1.0});
                }

                LinExpr3D gam, omg;
                if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ ||
                    e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
                    for (const auto &t : g1) { gam.push_back(t); omg.push_back({t.dof, +0.5 * t.w}); }
                    for (const auto &t : g2) { gam.push_back(t); omg.push_back({t.dof, -0.5 * t.w}); }
                } else if (e.kind == kEdgeGhostQ && e.ghost_idx >= 0) {
                    const int gd = n_q + n_u + static_cast<int>(e.ghost_idx);
                    gam.push_back({gd, 1.0});
                    omg.push_back({gd, 0.5});
                    for (const auto &t : g2) omg.push_back({t.dof, -t.w});
                } else if (e.kind == kEdgeGhostP && e.ghost_idx >= 0) {
                    const int gd = n_q + n_u + static_cast<int>(e.ghost_idx);
                    gam.push_back({gd, 1.0});
                    omg.push_back({gd, -0.5});
                    for (const auto &t : g1) omg.push_back({t.dof, +t.w});
                } else if (e.kind == kEdgeCornerBothFree && e.ghost_idx >= 0) {
                    const int gd = n_q + n_u + static_cast<int>(e.ghost_idx);
                    gam.push_back({gd, 1.0});
                }

                edge_gamma[fam][ei] = gam;
                edge_omega[fam][ei] = omg;

                if (e.c_eff > 0.0) {
                    add_bilinear_L(e.volume * e.c_eff, gam, gam);
                }
                if (include_mech_damp && e.eta_eff > 0.0) {
                    add_bilinear_B1(e.volume * e.eta_eff, gam, gam);
                }
                /* Tangential LK dashpots on free edges: face impedance AND exact ghost-shear traction balance
                 * matching cpu_hpc_workspace.cpp:462-475, 1362-1375:
                 *   tp_lk = -(e.impedance_p / area_q) * (i*omega*u_p), tq_lk = -(e.impedance_q / area_p) * (i*omega*u_q)
                 *   t_target = w_p * tp_lk + w_q * tq_lk -> LHS ghost row gets -V_e * t_target = +i*omega * V_e * (w_p * Zp/Aq * u_p + w_q * Zq/Ap * u_q) */
                if (include_mech_damp) {
                    const int gd = (e.ghost_idx >= 0) ? (n_q + n_u + static_cast<int>(e.ghost_idx)) : -1;
                    double w_p = 0.0;
                    double w_q = 0.0;
                    if (e.kind == kEdgeGhostQ) {
                        w_p = static_cast<double>(e.sign_q);
                    } else if (e.kind == kEdgeGhostP) {
                        w_q = static_cast<double>(e.sign_p);
                    } else if (e.kind == kEdgeCornerBothFree) {
                        w_p = 0.5 * static_cast<double>(e.sign_q);
                        w_q = 0.5 * static_cast<double>(e.sign_p);
                    }
                    if (e.impedance_p > 0.0) {
                        const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                        const int fd = face_dof(p_ax, fp_in);
                        if (fd >= 0) {
                            add_B1_both(fd, fd, Complex(e.impedance_p, 0.0));
                            if (gd >= 0 && w_p != 0.0) {
                                const double area_q = 2.0 * e.volume * inv_dq;
                                if (area_q > 0.0) {
                                    add_B1_both(gd, fd, Complex(e.volume * w_p * (e.impedance_p / area_q), 0.0));
                                }
                            }
                        }
                    }
                    if (e.impedance_q > 0.0) {
                        const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
                        const int fd = face_dof(q_ax, fq_in);
                        if (fd >= 0) {
                            add_B1_both(fd, fd, Complex(e.impedance_q, 0.0));
                            if (gd >= 0 && w_q != 0.0) {
                                const double area_p = 2.0 * e.volume * inv_dp;
                                if (area_p > 0.0) {
                                    add_B1_both(gd, fd, Complex(e.volume * w_q * (e.impedance_q / area_p), 0.0));
                                }
                            }
                        }
                    }
                }
            }
            if (any_v21_active) {
                /* Pass-2 corner edge rotation copy matching compute_edge_kinematics_cpu so
                 * rigid-body rotation and pure film tilt are exact on free-cube corners! */
                for (size_t ei = 0; ei < ne; ++ei) {
                    const auto &e = ws.edges[fam][ei];
                    if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
                        edge_omega[fam][ei] = edge_omega[fam][static_cast<size_t>(e.opp_edge_idx)];
                    }
                }
            }
        }

        /* Track B2 (v2.2): Schoenberg linear-slip interface K_lab + i*omega*D_lab assembly */
        if (has_schoenberg) {
            for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
                const auto &sf = ws.v22.split_faces[sp];
                const auto &iface = ws.v22.interfaces[sf.iface_idx];
                const int d_m = face_dof(sf.axis, static_cast<int32_t>(sf.face_idx));
                const int d_p = n_q + n_u_base + static_cast<int>(sp);
                LinExpr3D wn_expr;
                wn_expr.push_back({d_p, +1.0});
                if (d_m >= 0) wn_expr.push_back({d_m, -1.0});
                if (sf.k_nn != 0.0) add_bilinear_L(sf.area * sf.k_nn, wn_expr, wn_expr);
                if (include_mech_damp && sf.d_nn > 0.0) add_bilinear_B1(sf.area * sf.d_nn, wn_expr, wn_expr);

                const bool has_offdiag_d = (iface.d_lab[0][1] != 0.0) || (iface.d_lab[0][2] != 0.0) || (iface.d_lab[1][2] != 0.0);
                const bool any_offdiag = iface.has_offdiag_k || (include_mech_damp && has_offdiag_d);
                if (any_offdiag) {
                    LinExpr3D wt_expr[2];
                    for (int slot = 0; slot < 2; ++slot) {
                        const int cnt = sf.tan_slip_counts[slot];
                        if (cnt <= 0) continue;
                        const double inv_cnt = 1.0 / static_cast<double>(cnt);
                        for (int k = 0; k < cnt; ++k) {
                            const uint32_t se_idx = sf.tan_slip_edges[slot][k];
                            const int d_se = n_q + n_u + n_g_base + static_cast<int>(se_idx);
                            wt_expr[slot].push_back({d_se, inv_cnt * ws.v22.slip_edges[se_idx].h_axis});
                        }
                    }
                    for (int slot = 0; slot < 2; ++slot) {
                        if (wt_expr[slot].empty()) continue;
                        const double k_nt = iface.k_lab[sf.axis][sf.tan_axes[slot]];
                        if (k_nt != 0.0) {
                            add_bilinear_L(sf.area * k_nt, wn_expr, wt_expr[slot]);
                            add_bilinear_L(sf.area * k_nt, wt_expr[slot], wn_expr);
                        }
                        if (include_mech_damp) {
                            const double d_nt = iface.d_lab[sf.axis][sf.tan_axes[slot]];
                            if (d_nt != 0.0) {
                                add_bilinear_B1(sf.area * d_nt, wn_expr, wt_expr[slot]);
                                add_bilinear_B1(sf.area * d_nt, wt_expr[slot], wn_expr);
                            }
                        }
                    }
                    if (!wt_expr[0].empty() && !wt_expr[1].empty()) {
                        const double k_12 = iface.k_lab[sf.tan_axes[0]][sf.tan_axes[1]];
                        if (k_12 != 0.0) {
                            add_bilinear_L(sf.area * k_12, wt_expr[0], wt_expr[1]);
                            add_bilinear_L(sf.area * k_12, wt_expr[1], wt_expr[0]);
                        }
                        if (include_mech_damp) {
                            const double d_12 = iface.d_lab[sf.tan_axes[0]][sf.tan_axes[1]];
                            if (d_12 != 0.0) {
                                add_bilinear_B1(sf.area * d_12, wt_expr[0], wt_expr[1]);
                                add_bilinear_B1(sf.area * d_12, wt_expr[1], wt_expr[0]);
                            }
                        }
                    }
                }
            }
            for (size_t se_idx = 0; se_idx < ws.v22.slip_edges.size(); ++se_idx) {
                const auto &se = ws.v22.slip_edges[se_idx];
                const int d_se = n_q + n_u + n_g_base + static_cast<int>(se_idx);
                const LinExpr3D w_expr = {{d_se, se.h_axis}};
                if (se.k_slip != 0.0) add_bilinear_L(se.area_e * se.k_slip, w_expr, w_expr);
                if (include_mech_damp && se.d_slip > 0.0) add_bilinear_B1(se.area_e * se.d_slip, w_expr, w_expr);
            }
        }

        /* Harmonic acoustic drives (meta.kind == 2 -> CompiledAcousticDrive::Harmonic) */
        for (const auto &fe : ws.drives.face_entries) {
            if (fe.drive_idx >= ws.drives.meta.size()) continue;
            if (ws.drives.meta[fe.drive_idx].kind != 2u) continue;
            const int d = face_dof(fe.axis, static_cast<int32_t>(fe.face_idx));
            if (has_schoenberg && ws.v22.face_to_split[fe.axis][fe.face_idx] != UINT32_MAX) {
                const int dp = split_face_plus_dof(fe.axis, static_cast<int32_t>(fe.face_idx));
                const Complex half_f(0.5 * fe.re_force_n, 0.5 * fe.im_force_n);
                if (d >= 0) f_si[static_cast<size_t>(d)] += half_f;
                if (dp >= 0) f_si[static_cast<size_t>(dp)] += half_f;
            } else if (d >= 0) {
                f_si[static_cast<size_t>(d)] += Complex(fe.re_force_n, fe.im_force_n);
            }
        }
        for (const auto &ge : ws.drives.ghost_entries) {
            if (ge.drive_idx >= ws.drives.meta.size()) continue;
            if (ws.drives.meta[ge.drive_idx].kind != 2u) continue;
            if (ge.ghost_idx >= ws.ghost_edges.size()) continue;
            const auto &gref = ws.ghost_edges[ge.ghost_idx];
            const auto &e = ws.edges[gref.family][static_cast<size_t>(gref.edge_idx)];
            const uint8_t p_ax = (e.family == kEdgeYz) ? 1u : 0u;
            const uint8_t q_ax = (e.family == kEdgeXy) ? 1u : 2u;
            const double inv_dp = (p_ax == 0u) ? ws.inv_dx : ((p_ax == 1u) ? ws.inv_dy : ws.inv_dz);
            const double inv_dq = (q_ax == 0u) ? ws.inv_dx : ((q_ax == 1u) ? ws.inv_dy : ws.inv_dz);
            const Complex tp(ge.re_tp, ge.im_tp);
            const Complex tq(ge.re_tq, ge.im_tq);
            /* 1. Tangential face force on adjacent interior face (matches absorbers_and_drives.rs:1895-1908) */
            if (std::abs(tp) > 0.0) {
                const double area_q = 2.0 * e.volume * inv_dq;
                const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                const int fd = face_dof(p_ax, fp_in);
                if (fd >= 0) f_si[static_cast<size_t>(fd)] += area_q * tp;
            }
            if (std::abs(tq) > 0.0) {
                const double area_p = 2.0 * e.volume * inv_dp;
                const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
                const int fd = face_dof(q_ax, fq_in);
                if (fd >= 0) f_si[static_cast<size_t>(fd)] += area_p * tq;
            }
            /* 2. Variational ghost traction RHS: V_e * t_target */
            Complex t_target(0.0, 0.0);
            if (e.kind == kEdgeGhostQ) t_target = static_cast<double>(e.sign_q) * tp;
            else if (e.kind == kEdgeGhostP) t_target = static_cast<double>(e.sign_p) * tq;
            else t_target = 0.5 * (static_cast<double>(e.sign_q) * tp + static_cast<double>(e.sign_p) * tq);
            const int gd = n_q + n_u + static_cast<int>(ge.ghost_idx);
            f_si[static_cast<size_t>(gd)] += e.volume * t_target;
        }
    }

    /* 5C. Per-Cell Elastic Normal/Aniso Stiffness, Magnetic Anisotropy, Mel0, K_qu, Melcher K_rot */
    const uint32_t ey_yz = ws.edge_dims[kEdgeYz][1];
    const uint32_t ex_xz = ws.edge_dims[kEdgeXz][0];
    const uint32_t ex_xy = ws.edge_dims[kEdgeXy][0];
    const uint32_t ey_xy = ws.edge_dims[kEdgeXy][1];
    for (uint32_t iz = 0; iz < nz; ++iz) {
        const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
        for (uint32_t iy = 0; iy < ny; ++iy) {
            const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
                const uint64_t c = cell_idx(ix, iy, iz);
                const uint16_t mid = ws.material_id_mask[c];
                const int f = q_pair_of_cell[c];

                std::array<LinExpr3D, 6> cell_eps;
                std::array<LinExpr3D, 3> cell_rot;

                if (include_mech && mid > 0u) {
                    const auto &mat = ws.materials[mid];
                    auto push = [](LinExpr3D &v, int d, double w) { if (d >= 0 && w != 0.0) v.push_back({d, w}); };
                    push(cell_eps[0], split_face_plus_dof(0u, fx_idx_of(ix, iy, iz)), -ws.inv_dx);
                    push(cell_eps[0], fx_dof(ixp, iy, iz), +ws.inv_dx);
                    push(cell_eps[1], split_face_plus_dof(1u, fy_idx_of(ix, iy, iz)), -ws.inv_dy);
                    push(cell_eps[1], fy_dof(ix, iyp, iz), +ws.inv_dy);
                    push(cell_eps[2], split_face_plus_dof(2u, fz_idx_of(ix, iy, iz)), -ws.inv_dz);
                    push(cell_eps[2], fz_dof(ix, iy, izp), +ws.inv_dz);

                    auto e_yz = [&](uint32_t y_, uint32_t z_) -> size_t { return static_cast<size_t>((static_cast<uint64_t>(z_) * ey_yz + y_) * nx + ix); };
                    auto e_xz = [&](uint32_t x_, uint32_t z_) -> size_t { return static_cast<size_t>((static_cast<uint64_t>(z_) * ny + iy) * ex_xz + x_); };
                    auto e_xy = [&](uint32_t x_, uint32_t y_) -> size_t { return static_cast<size_t>((static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_); };

                    auto accum_avg = [](LinExpr3D &dst, const LinExpr3D &src, double scale) {
                        for (const auto &t : src) dst.push_back({t.dof, t.w * scale});
                    };
                    const size_t yz_ids[4] = {e_yz(iy, iz), e_yz(iyp, iz), e_yz(iy, izp), e_yz(iyp, izp)};
                    const size_t xz_ids[4] = {e_xz(ix, iz), e_xz(ixp, iz), e_xz(ix, izp), e_xz(ixp, izp)};
                    const size_t xy_ids[4] = {e_xy(ix, iy), e_xy(ixp, iy), e_xy(ix, iyp), e_xy(ixp, iyp)};
                    for (int k = 0; k < 4; ++k) {
                        accum_avg(cell_eps[3], edge_gamma[kEdgeYz][yz_ids[k]], 0.25);
                        accum_avg(cell_rot[0], edge_omega[kEdgeYz][yz_ids[k]], 0.25);
                        accum_avg(cell_eps[4], edge_gamma[kEdgeXz][xz_ids[k]], 0.25);
                        accum_avg(cell_rot[1], edge_omega[kEdgeXz][xz_ids[k]], 0.25);
                        accum_avg(cell_eps[5], edge_gamma[kEdgeXy][xy_ids[k]], 0.25);
                        accum_avg(cell_rot[2], edge_omega[kEdgeXy][xy_ids[k]], 0.25);
                    }

                    if (output_tensors) {
                        auto &form = tensor_cells[c];
                        form.engineering_strain = cell_eps;
                        if (out_stress) {
                            std::copy_n(yz_ids, 4, form.edge_ids[kEdgeYz].begin());
                            std::copy_n(xz_ids, 4, form.edge_ids[kEdgeXz].begin());
                            std::copy_n(xy_ids, 4, form.edge_ids[kEdgeXy].begin());
                        }
                    }

                    const double th = ws.theta_cell[c];
                    for (int I = 0; I < 6; ++I) {
                        for (int J = 0; J < 6; ++J) {
                            if (I >= 3 && I == J) continue;
                            const bool is_norm = (I < 3 && J < 3);
                            const double cij = is_norm ? mat.c_voigt[I][J] : (th * mat.delta_c_anis[I][J]);
                            if (cij != 0.0) {
                                add_bilinear_L(vc * cij, cell_eps[static_cast<size_t>(I)], cell_eps[static_cast<size_t>(J)]);
                            }
                            if (include_mech_damp) {
                                /* mat.eta_voigt and mat.delta_eta_anis ALREADY include Rayleigh beta_r_s * C_lab
                                 * (baked in ElasticMaterialData::from_plan -> native_hpc.rs -> cpu_hpc_workspace.cpp)!
                                 * Do NOT add + mat.beta_k * cij again (matches e.eta_eff on shear edges). */
                                const double eij = is_norm ? mat.eta_voigt[I][J] : (th * mat.delta_eta_anis[I][J]);
                                if (eij != 0.0) {
                                    add_bilinear_B1(vc * eij, cell_eps[static_cast<size_t>(I)], cell_eps[static_cast<size_t>(J)]);
                                }
                            }
                        }
                    }

                    /* Track B1: Cell-level piezoelectric K_oc, K_{ug,phi}, K_{phi,ug}, and complex voltage RHS */
                    if (n_phi > 0 && ws.piezo.cell_to_phi_dof[c] >= 0) {
                        const auto &cd = ws.piezo.cells[static_cast<size_t>(ws.piezo.cell_to_phi_dof[c])];
                        const int phi_off = n_q + n_u + n_g;
                        for (int I = 0; I < 6; ++I) {
                            for (int J = 0; J < 6; ++J) {
                                if (cd.c_oc[I][J] != 0.0) {
                                    add_bilinear_L(vc * cd.c_oc[I][J],
                                                   cell_eps[static_cast<size_t>(I)],
                                                   cell_eps[static_cast<size_t>(J)]);
                                }
                            }
                        }
                        Complex g_dir[6]{};
                        for (uint8_t a = 0; a < cd.k_count; ++a) {
                            const uint8_t sa = cd.k_slots[a];
                            const int32_t pdofs[2] = {cd.slot_d0[sa], cd.slot_d1[sa]};
                            const double pw[2] = {cd.slot_w0[sa], cd.slot_w1[sa]};
                            if (cd.slot_kind[sa] == piezo_common::kSlotDirichlet && cd.slot_bc_idx[sa] >= 0) {
                                const double out_s = ((sa & 1u) == 1u) ? 1.0 : -1.0;
                                const double inv_ha = (sa / 2u == 0u) ? ws.inv_dx : ((sa / 2u == 1u) ? ws.inv_dy : ws.inv_dz);
                                g_dir[sa] = (2.0 * out_s * inv_ha * cd.slot_bc_weight[sa]) *
                                            piezo_bc_phasors[static_cast<size_t>(cd.slot_bc_idx[sa])];
                            }
                            for (int I = 0; I < 6; ++I) {
                                const double pt = cd.p_tilde[sa][I];
                                if (pt == 0.0) continue;
                                const double coeff = vc * pt;
                                for (const auto &tu : cell_eps[static_cast<size_t>(I)]) {
                                    for (int kp = 0; kp < 2; ++kp) {
                                        const int32_t dp = pdofs[kp];
                                        if (dp < 0 || ws.piezo.is_gauge_pinned[static_cast<size_t>(dp)] != 0u) continue;
                                        const double val = coeff * tu.w * pw[kp];
                                        add_L_both(tu.dof, phi_off + dp, Complex(val, 0.0));
                                        add_L_both(phi_off + dp, tu.dof, Complex(val, 0.0));
                                    }
                                    if (g_dir[sa] != Complex(0.0, 0.0)) {
                                        f_si[static_cast<size_t>(tu.dof)] -= (coeff * tu.w) * g_dir[sa];
                                    }
                                }
                            }
                        }
                        for (uint8_t b = 0; b < cd.k_count; ++b) {
                            const uint8_t sb = cd.k_slots[b];
                            Complex sum_gd(0.0, 0.0);
                            for (uint8_t a = 0; a < cd.k_count; ++a) {
                                const uint8_t sa = cd.k_slots[a];
                                if (g_dir[sa] != Complex(0.0, 0.0) && cd.e_tilde[sb][sa] != 0.0) {
                                    sum_gd += cd.e_tilde[sb][sa] * g_dir[sa];
                                }
                            }
                            if (sum_gd == Complex(0.0, 0.0)) continue;
                            const Complex flux_b = vc * sum_gd;
                            const int32_t pdofs[2] = {cd.slot_d0[sb], cd.slot_d1[sb]};
                            const double pw[2] = {cd.slot_w0[sb], cd.slot_w1[sb]};
                            for (int kp = 0; kp < 2; ++kp) {
                                const int32_t dp = pdofs[kp];
                                if (dp < 0 || ws.piezo.is_gauge_pinned[static_cast<size_t>(dp)] != 0u) continue;
                                f_si[static_cast<size_t>(phi_off + dp)] += pw[kp] * flux_b;
                            }
                        }
                    }
                }

                if (f < 0) continue;

                /* Magnetic anisotropy (with exact rot0 pullback) + stress-free delta_kc1_ms + Melcher rotation */
                const bool has_mat = (mid > 0u);
                const CpuElasticMaterial empty_mat{};
                const CpuElasticMaterial &mat = has_mat ? ws.materials[mid] : empty_mat;

                const double ku1_v = (desc.ku1_cell != nullptr) ? desc.ku1_cell[c] : (mat.has_uniaxial ? mat.ku1 : 0.0);
                const double ku2_v = (desc.ku2_cell != nullptr) ? desc.ku2_cell[c] : (mat.has_uniaxial ? mat.ku2 : 0.0);
                const double *u_ax = (desc.anis_u_cell_aos != nullptr) ? (desc.anis_u_cell_aos + 3u * c) : mat.u_axis;
                const double kc1_v = (desc.kc1_cell != nullptr) ? desc.kc1_cell[c] : (mat.has_cubic ? mat.kc1 : 0.0);
                const double kc2_v = (desc.kc2_cell != nullptr) ? desc.kc2_cell[c] : (mat.has_cubic ? mat.kc2 : 0.0);
                const double kc3_v = (desc.kc3_cell != nullptr) ? desc.kc3_cell[c] : (mat.has_cubic ? mat.kc3 : 0.0);
                const double *c1_ax = (desc.cubic_c1_cell_aos != nullptr) ? (desc.cubic_c1_cell_aos + 3u * c) : mat.c1;
                const double *c2_ax = (desc.cubic_c2_cell_aos != nullptr) ? (desc.cubic_c2_cell_aos + 3u * c) : mat.c2;
                const double *c3_ax = (desc.cubic_c3_cell_aos != nullptr) ? (desc.cubic_c3_cell_aos + 3u * c) : mat.c3;

                double rot9[9] = {
                    mat.crystal_rot[0][0], mat.crystal_rot[0][1], mat.crystal_rot[0][2],
                    mat.crystal_rot[1][0], mat.crystal_rot[1][1], mat.crystal_rot[1][2],
                    mat.crystal_rot[2][0], mat.crystal_rot[2][1], mat.crystal_rot[2][2],
                };
                if (!has_mat) {
                    rot9[0] = 1.0; rot9[4] = 1.0; rot9[8] = 1.0;
                }

                AnisotropyGradHess ani{};
                eval_anisotropy_grad_hess_with_rot0(
                    (ku1_v != 0.0 || ku2_v != 0.0), ku1_v, ku2_v, u_ax,
                    (kc1_v != 0.0 || kc2_v != 0.0 || kc3_v != 0.0), kc1_v, kc2_v, kc3_v, c1_ax, c2_ax, c3_ax,
                    has_mat && (mat.anisotropy_reference_stress_free != 0u),
                    has_mat ? mat.delta_kc1_ms : 0.0, rot9,
                    has_mat && (mat.include_rotation != 0u), rot0_cell[static_cast<size_t>(c)].data(),
                    m0_cell[c].data(), ani);

                double A_ani[2][2]{}, G_qw[2][3]{}, K_ww[3][3]{};
                eval_melcher_rotation_tensors(ani, m0_cell[c].data(), e1_cell[c].data(), e2_cell[c].data(),
                                              A_ani, G_qw, K_ww);
                const int r0 = 2 * f;
                for (int a = 0; a < 2; ++a)
                    for (int b = 0; b < 2; ++b)
                        add_L_both(r0 + a, r0 + b, Complex(vc * A_ani[a][b], 0.0));

                if (has_mat && mat.mel_law_kind != kMelNone) {
                    double kqq_mel0[2][2]{}, G_qu[2][6]{};
                    eval_mel_local_derivatives(
                        mat.mel_law_kind, mat.b1, mat.b2, mat.b3, mat.b4, mat.iso_b_pa, rot9,
                        m0_cell[c].data(), e1_cell[c].data(), e2_cell[c].data(),
                        eps0_cell[static_cast<size_t>(c)].data(), kqq_mel0, G_qu);
                    if (out_stress) {
                        for (int a = 0; a < 2; ++a)
                            std::copy_n(G_qu[a], 6, tensor_cells[c].magnetic_stress[a].begin());
                    }
                    for (int a = 0; a < 2; ++a)
                        for (int b = 0; b < 2; ++b)
                            add_L_both(r0 + a, r0 + b, Complex(vc * kqq_mel0[a][b], 0.0));

                    if (include_mech) {
                        for (int a = 0; a < 2; ++a) {
                            for (int I = 0; I < 6; ++I) {
                                const double gv = vc * G_qu[a][I];
                                if (gv == 0.0) continue;
                                for (const auto &t : cell_eps[static_cast<size_t>(I)]) {
                                    add_L_both(r0 + a, t.dof, Complex(gv * t.w, 0.0));
                                    add_L_both(t.dof, r0 + a, Complex(gv * t.w, 0.0));
                                }
                            }
                        }
                    }
                }
                if (include_mech && has_mat && mat.include_rotation != 0u) {
                    for (int a = 0; a < 2; ++a) {
                        for (int p_idx = 0; p_idx < 3; ++p_idx) {
                            const double gw = vc * G_qw[a][p_idx];
                            if (gw == 0.0) continue;
                            for (const auto &t : cell_rot[static_cast<size_t>(p_idx)]) {
                                add_L_both(r0 + a, t.dof, Complex(gw * t.w, 0.0));
                                add_L_both(t.dof, r0 + a, Complex(gw * t.w, 0.0));
                            }
                        }
                    }
                    for (int p_idx = 0; p_idx < 3; ++p_idx) {
                        for (int q_idx = 0; q_idx < 3; ++q_idx) {
                            const double kw = vc * K_ww[p_idx][q_idx];
                            if (kw != 0.0) {
                                add_bilinear_L(kw, cell_rot[static_cast<size_t>(p_idx)], cell_rot[static_cast<size_t>(q_idx)]);
                            }
                        }
                    }
                }

                /* PR 2 (v2.1) Pillar 2: Nanson surface-tilt shape-anisotropy coupling in 3D HB */
                if (has_mat && any_shape_v21 &&
                    static_cast<size_t>(mid - 1u) < v21_mats.size() &&
                    v21_mats[static_cast<size_t>(mid - 1u)].shape) {
                    const double *n0 = v21_mats[static_cast<size_t>(mid - 1u)].n0;
                    const double ms_c = desc.ms_cell[c];
                    double kqq_sh[2][2]{}, gqs_sh[2][3]{}, kss_sh[3][3]{};
                    eval_shape_rotation_spectral_tensors(
                        ms_c, n0,
                        m0_cell[c].data(), e1_cell[c].data(), e2_cell[c].data(),
                        eps0_cell[static_cast<size_t>(c)].data(),
                        rot0_cell[static_cast<size_t>(c)].data(),
                        kqq_sh, gqs_sh, kss_sh);
                    for (int a = 0; a < 2; ++a)
                        for (int b = 0; b < 2; ++b)
                            add_L_both(r0 + a, r0 + b, Complex(vc * kqq_sh[a][b], 0.0));

                    if (out_stress) {
                        /* Add linearized shape symmetric stress d(sigma_shape_sym_I)/dq_a to tensor_cells */
                        double P_perp[3][3]{};
                        for (int i = 0; i < 3; ++i)
                            for (int j = 0; j < 3; ++j)
                                P_perp[i][j] = ((i == j) ? 1.0 : 0.0) - n0[i] * n0[j];
                        for (int a = 0; a < 2; ++a) {
                            double p_a[3]{};
                            for (int j = 0; j < 3; ++j)
                                for (int k = 0; k < 3; ++k)
                                    p_a[j] += P_perp[j][k] * gqs_sh[a][k];
                            tensor_cells[c].magnetic_stress[a][0] += -n0[0] * p_a[0];
                            tensor_cells[c].magnetic_stress[a][1] += -n0[1] * p_a[1];
                            tensor_cells[c].magnetic_stress[a][2] += -n0[2] * p_a[2];
                            tensor_cells[c].magnetic_stress[a][3] += -0.5 * (n0[1] * p_a[2] + n0[2] * p_a[1]);
                            tensor_cells[c].magnetic_stress[a][4] += -0.5 * (n0[0] * p_a[2] + n0[2] * p_a[0]);
                            tensor_cells[c].magnetic_stress[a][5] += -0.5 * (n0[0] * p_a[1] + n0[1] * p_a[0]);
                        }
                    }

                    if (include_mech) {
                        auto accum_s = [](LinExpr3D &dst, const LinExpr3D &src, double sc) {
                            if (sc == 0.0) return;
                            for (const auto &t : src) dst.push_back({t.dof, t.w * sc});
                        };
                        std::array<LinExpr3D, 3> gtn;
                        accum_s(gtn[0], cell_eps[0], n0[0]);
                        accum_s(gtn[0], cell_eps[5], 0.5 * n0[1]);
                        accum_s(gtn[0], cell_rot[2], -n0[1]);
                        accum_s(gtn[0], cell_eps[4], 0.5 * n0[2]);
                        accum_s(gtn[0], cell_rot[1], -n0[2]);

                        accum_s(gtn[1], cell_eps[5], 0.5 * n0[0]);
                        accum_s(gtn[1], cell_rot[2], +n0[0]);
                        accum_s(gtn[1], cell_eps[1], n0[1]);
                        accum_s(gtn[1], cell_eps[3], 0.5 * n0[2]);
                        accum_s(gtn[1], cell_rot[0], -n0[2]);

                        accum_s(gtn[2], cell_eps[4], 0.5 * n0[0]);
                        accum_s(gtn[2], cell_rot[1], +n0[0]);
                        accum_s(gtn[2], cell_eps[3], 0.5 * n0[1]);
                        accum_s(gtn[2], cell_rot[0], +n0[1]);
                        accum_s(gtn[2], cell_eps[2], n0[2]);

                        LinExpr3D gtn_dot_n0;
                        for (int j = 0; j < 3; ++j) accum_s(gtn_dot_n0, gtn[static_cast<size_t>(j)], n0[j]);
                        std::array<LinExpr3D, 3> B_s;
                        for (int j = 0; j < 3; ++j) {
                            accum_s(B_s[static_cast<size_t>(j)], gtn[static_cast<size_t>(j)], -1.0);
                            accum_s(B_s[static_cast<size_t>(j)], gtn_dot_n0, +n0[j]);
                        }

                        for (int a = 0; a < 2; ++a) {
                            for (int j = 0; j < 3; ++j) {
                                const double gv = vc * gqs_sh[a][j];
                                if (gv == 0.0) continue;
                                for (const auto &t : B_s[static_cast<size_t>(j)]) {
                                    add_L_both(r0 + a, t.dof, Complex(gv * t.w, 0.0));
                                    add_L_both(t.dof, r0 + a, Complex(gv * t.w, 0.0));
                                }
                            }
                        }
                        for (int i = 0; i < 3; ++i) {
                            for (int j = 0; j < 3; ++j) {
                                const double kv = vc * kss_sh[i][j];
                                if (kv != 0.0) {
                                    add_bilinear_L(kv, B_s[static_cast<size_t>(i)], B_s[static_cast<size_t>(j)]);
                                }
                            }
                        }
                    }
                }

                /* PR 2 (v2.1) Pillar 1: Barnett gyromagnetic / EdH Rayleigh block in 3D HB (B1) */
                if (include_mech && has_mat && any_barnett_v21 &&
                    static_cast<size_t>(mid - 1u) < v21_mats.size() &&
                    v21_mats[static_cast<size_t>(mid - 1u)].barnett) {
                    const double ms_c = desc.ms_cell[c];
                    const double al_c = include_mag_damp ? desc.alpha_cell[c] : 0.0;
                    if (ms_c > 0.0 && al_c > 0.0) {
                        const double w_bar = ((mu0_eff * ms_c * vc) / gamma0) * al_c;
                        const double v_bar[2][3] = {
                            {-e2_cell[c][0], -e2_cell[c][1], -e2_cell[c][2]},
                            {+e1_cell[c][0], +e1_cell[c][1], +e1_cell[c][2]},
                        };
                        for (int a = 0; a < 2; ++a) {
                            LinExpr3D L_bar;
                            const double s0 = -v_bar[a][0];
                            const double s1 = +v_bar[a][1];
                            const double s2 = -v_bar[a][2];
                            if (s0 != 0.0) for (const auto &t : cell_rot[0]) L_bar.push_back({t.dof, t.w * s0});
                            if (s1 != 0.0) for (const auto &t : cell_rot[1]) L_bar.push_back({t.dof, t.w * s1});
                            if (s2 != 0.0) for (const auto &t : cell_rot[2]) L_bar.push_back({t.dof, t.w * s2});
                            for (const auto &t : L_bar) {
                                add_B1_both(r0 + a, t.dof, Complex(w_bar * t.w, 0.0));
                                add_B1_both(t.dof, r0 + a, Complex(w_bar * t.w, 0.0));
                            }
                            add_bilinear_B1(w_bar, L_bar, L_bar);
                        }
                    }
                }
            }
        }
    }

    /* 5D. Lower-right electrostatic block -K_{phi,phi} (and pure-electrostatic voltage lifting when !include_mech) */
    if (n_phi > 0) {
        const int phi_off = n_q + n_u + n_g;
        for (int r = 0; r < n_phi; ++r) {
            const int64_t beg = ws.piezo.full_ia[static_cast<size_t>(r)];
            const int64_t end = ws.piezo.full_ia[static_cast<size_t>(r + 1)];
            for (int64_t p = beg; p < end; ++p) {
                const int col = static_cast<int>(ws.piezo.full_ja[static_cast<size_t>(p)]);
                add_L_both(phi_off + r, phi_off + col, Complex(-ws.piezo.full_vals[static_cast<size_t>(p)], 0.0));
            }
        }
        if (!include_mech) {
            for (const auto &cd : ws.piezo.cells) {
                Complex g_dir[6]{};
                for (uint8_t a = 0; a < cd.k_count; ++a) {
                    const uint8_t sa = cd.k_slots[a];
                    if (cd.slot_kind[sa] == piezo_common::kSlotDirichlet && cd.slot_bc_idx[sa] >= 0) {
                        const double out_s = ((sa & 1u) == 1u) ? 1.0 : -1.0;
                        const double inv_ha = (sa / 2u == 0u) ? ws.inv_dx : ((sa / 2u == 1u) ? ws.inv_dy : ws.inv_dz);
                        g_dir[sa] = (2.0 * out_s * inv_ha * cd.slot_bc_weight[sa]) *
                                    piezo_bc_phasors[static_cast<size_t>(cd.slot_bc_idx[sa])];
                    }
                }
                for (uint8_t b = 0; b < cd.k_count; ++b) {
                    const uint8_t sb = cd.k_slots[b];
                    Complex sum_gd(0.0, 0.0);
                    for (uint8_t a = 0; a < cd.k_count; ++a) {
                        const uint8_t sa = cd.k_slots[a];
                        if (g_dir[sa] != Complex(0.0, 0.0) && cd.e_tilde[sb][sa] != 0.0) {
                            sum_gd += cd.e_tilde[sb][sa] * g_dir[sa];
                        }
                    }
                    if (sum_gd == Complex(0.0, 0.0)) continue;
                    const Complex flux_b = vc * sum_gd;
                    const int32_t pdofs[2] = {cd.slot_d0[sb], cd.slot_d1[sb]};
                    const double pw[2] = {cd.slot_w0[sb], cd.slot_w1[sb]};
                    for (int kp = 0; kp < 2; ++kp) {
                        const int32_t dp = pdofs[kp];
                        if (dp < 0 || ws.piezo.is_gauge_pinned[static_cast<size_t>(dp)] != 0u) continue;
                        f_si[static_cast<size_t>(phi_off + dp)] += pw[kp] * flux_b;
                    }
                }
            }
        }
    }

    /* 6. Finalize full CSR (both unscaled SI for exact residual certification & congruently scaled for direct solve) */
    const HarmonicCsrUnion csr_si = sb_si.finalize(false);
    const HarmonicCsrUnion csr_scaled = sb_scaled.finalize(false);

    const size_t columns = susceptibility ? 4u : 1u;
    auto physical_rhs = [&](size_t column) -> const std::vector<Complex> & {
        return column == 0 ? f_si : probes.loads[column - 1];
    };
    std::vector<Complex> rhs_columns(columns * static_cast<size_t>(n_tot));
    for (size_t column = 0; column < columns; ++column) {
        const auto &rhs = physical_rhs(column);
        for (size_t i = 0; i < rhs.size(); ++i)
            rhs_columns[column * n_tot + i] = rhs[i] * (dof_scale[i] * inv_e);
    }

    /* 8. Unscale Solutions, Certify Exact 04 §3.4.5 Unscaled Per-Block Residuals (<= 1e-8), & Compute Observables */
    static constexpr int kNumBlocks = 4;
    auto dof_block = [&](int idx) -> int {
        if (idx < n_q) return 0;
        if (idx < n_q + n_u) return 1;
        if (idx < n_q + n_u + n_g) return 2;
        return 3;
    };
    /* Precompute unscaled SI block Frobenius norms ||L_ab||_F, ||B1_ab||_F, ||M2_ab||_F and ||f_a||_2 */
    double frob_L[kNumBlocks][kNumBlocks]{};
    double frob_B1[kNumBlocks][kNumBlocks]{};
    double frob_M2[kNumBlocks][kNumBlocks]{};
    std::vector<std::array<double, kNumBlocks>> load_norms(columns);
    for (size_t column = 0; column < columns; ++column) {
        const auto &rhs = physical_rhs(column);
        for (size_t i = 0; i < rhs.size(); ++i) load_norms[column][dof_block(static_cast<int>(i))] += std::norm(rhs[i]);
        for (auto &value : load_norms[column]) value = std::sqrt(value);
    }
    for (int r = 0; r < n_tot; ++r) {
        const int a = dof_block(r);
        for (int k = csr_si.row_offsets[static_cast<size_t>(r)];
             k < csr_si.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            const int b = dof_block(csr_si.col_indices[static_cast<size_t>(k)]);
            frob_L[a][b] += std::norm(csr_si.L_val[static_cast<size_t>(k)]);
            frob_B1[a][b] += std::norm(csr_si.B1_val[static_cast<size_t>(k)]);
            frob_M2[a][b] += std::norm(csr_si.M2_val[static_cast<size_t>(k)]);
        }
    }
    for (int a = 0; a < kNumBlocks; ++a) {
        for (int b = 0; b < kNumBlocks; ++b) {
            frob_L[a][b] = std::sqrt(frob_L[a][b]);
            frob_B1[a][b] = std::sqrt(frob_B1[a][b]);
            frob_M2[a][b] = std::sqrt(frob_M2[a][b]);
        }
    }
    const int blk_size[kNumBlocks] = {n_q, n_u, n_g, n_phi};
    auto block_rel_hb = [](double res_n, double act_n, double coupled_scale) -> double {
        const double dec_thresh = 1.0e-12 * coupled_scale;
        if (coupled_scale > kEpsMinResidual && act_n <= dec_thresh && res_n <= dec_thresh) {
            return res_n / (coupled_scale + kEpsMinResidual);
        }
        return res_n / (act_n + kEpsMinResidual);
    };
    constexpr double kHbResidualTol = 1.0e-8;

    auto consume = [&](size_t fi, size_t column, const Complex *solution) -> bool {
        const auto &rhs = physical_rhs(column);
        const auto &f_blk_norm = load_norms[column];
        const double omega = kTwoPi * desc.frequencies_hz[fi];
        const double om2 = omega * omega;

        std::vector<Complex> x_si(static_cast<size_t>(n_tot));
        double x_blk_norm[kNumBlocks]{};
        for (int i = 0; i < n_tot; ++i) {
            const Complex xi = solution[i] * dof_scale[static_cast<size_t>(i)];
            if (!std::isfinite(xi.real()) || !std::isfinite(xi.imag())) {
                err_out = "solve_harmonic_balance_3d: non-finite solution entry at freq_idx=" + std::to_string(fi);
                return false;
            }
            x_si[static_cast<size_t>(i)] = xi;
            x_blk_norm[dof_block(i)] += std::norm(xi);
        }
        for (int b = 0; b < kNumBlocks; ++b) x_blk_norm[b] = std::sqrt(x_blk_norm[b]);

        /* Exact 04 §3.4.5 unscaled per-block operator-norm residual (4 blocks: q, u, g, phi) */
        double res2[kNumBlocks]{};
        double norm2_L[kNumBlocks][kNumBlocks]{};
        double norm2_B1[kNumBlocks][kNumBlocks]{};
        double norm2_M2[kNumBlocks][kNumBlocks]{};
        for (int r = 0; r < n_tot; ++r) {
            const int a = dof_block(r);
            Complex row_L[kNumBlocks]{};
            Complex row_B1[kNumBlocks]{};
            Complex row_M2[kNumBlocks]{};
            for (int k = csr_si.row_offsets[static_cast<size_t>(r)];
                 k < csr_si.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                const int c = csr_si.col_indices[static_cast<size_t>(k)];
                const int b = dof_block(c);
                const Complex xc = x_si[static_cast<size_t>(c)];
                row_L[b] += csr_si.L_val[static_cast<size_t>(k)] * xc;
                row_B1[b] += csr_si.B1_val[static_cast<size_t>(k)] * xc;
                row_M2[b] += csr_si.M2_val[static_cast<size_t>(k)] * xc;
            }
            Complex zx(0.0, 0.0);
            for (int b = 0; b < kNumBlocks; ++b) {
                zx += row_L[b] + Complex(0.0, omega) * row_B1[b] - om2 * row_M2[b];
                norm2_L[a][b] += std::norm(row_L[b]);
                norm2_B1[a][b] += std::norm(row_B1[b]);
                norm2_M2[a][b] += std::norm(row_M2[b]);
            }
            res2[a] += std::norm(zx - (static_cast<size_t>(r) < rhs.size() ? rhs[r] : Complex{}));
        }

        double eps_blk[kNumBlocks]{};
        for (int a = 0; a < kNumBlocks; ++a) {
            if (blk_size[a] <= 0) continue;
            double act_a = f_blk_norm[a];
            double csc_a = f_blk_norm[a];
            for (int b = 0; b < kNumBlocks; ++b) {
                act_a += std::sqrt(norm2_L[a][b]) + omega * std::sqrt(norm2_B1[a][b]) + om2 * std::sqrt(norm2_M2[a][b]);
                csc_a += (frob_L[a][b] + omega * frob_B1[a][b] + om2 * frob_M2[a][b]) * x_blk_norm[b];
            }
            eps_blk[a] = block_rel_hb(std::sqrt(res2[a]), act_a, csc_a);
        }
        const double eps_q = eps_blk[0];
        const double eps_u = eps_blk[1];
        const double eps_g = eps_blk[2];
        const double eps_phi = eps_blk[3];
        const double max_res = std::max({eps_q, eps_u, eps_g, eps_phi});
        if (!std::isfinite(max_res) || max_res > kHbResidualTol) {
            std::ostringstream ess;
            ess << std::scientific << std::setprecision(3)
                << "solve_harmonic_balance_3d: unscaled per-block residual " << max_res
                << " (eps_q=" << eps_q << ", eps_u=" << eps_u << ", eps_g=" << eps_g
                << ", eps_phi=" << eps_phi
                << ") exceeded certification gate " << kHbResidualTol
                << " for RHS " << column << " at freq_idx=" << fi << " (f=" << desc.frequencies_hz[fi] << " Hz)";
            err_out = ess.str();
            return false;
        }

        if (column != 0) {
            if (!probes.record_column(column - 1, x_si.data(), max_res, mu0_eff, susceptibility + 22 * fi)) {
                err_out = "nonfinite magnetic moment or volume in coupled susceptibility";
                return false;
            }
            return true;
        }

        /* Time-averaged absorbed power P_abs = 0.5 * omega * Im(x^H * f) */
        Complex xhf(0.0, 0.0);
        for (int i = 0; i < n_tot; ++i) {
            xhf += std::conj(x_si[static_cast<size_t>(i)]) * f_si[static_cast<size_t>(i)];
        }
        const double p_abs = 0.5 * omega * xhf.imag();

        if (out_phi_e_re_im != nullptr) {
            double *phi_dst = out_phi_e_re_im + 2u * static_cast<size_t>(n_cells) * fi;
            std::fill_n(phi_dst, 2u * static_cast<size_t>(n_cells), 0.0);
            if (n_phi > 0) {
                const int phi_off = n_q + n_u + n_g;
                for (const auto &cd : ws.piezo.cells) {
                    const Complex pv = x_si[static_cast<size_t>(phi_off + cd.phi_dof)];
                    phi_dst[2u * static_cast<size_t>(cd.cell_idx) + 0u] = pv.real();
                    phi_dst[2u * static_cast<size_t>(cd.cell_idx) + 1u] = pv.imag();
                }
            }
        }

        if (output_tensors) {
            const size_t offset = 12 * static_cast<size_t>(n_cells) * fi;
            if (!write_harmonic_cell_tensors(ws, tensor_cells, edge_gamma, q_pair_of_cell, x_si,
                    omega, include_mech_damp, out_strain ? out_strain + offset : nullptr,
                    out_stress ? out_stress + offset : nullptr)) {
                err_out = "nonfinite harmonic strain/stress from assembled Virieux and ghost stencils";
                return false;
            }
            if (out_stress != nullptr && n_phi > 0) {
                double *st_dst = out_stress + offset;
                const int phi_off = n_q + n_u + n_g;
                for (const auto &cd : ws.piezo.cells) {
                    const size_t cc = static_cast<size_t>(cd.cell_idx);
                    std::array<Complex, 6> eps_c{};
                    for (int I = 0; I < 6; ++I) {
                        Complex s(0.0, 0.0);
                        for (const auto &t : tensor_cells[cc].engineering_strain[static_cast<size_t>(I)]) {
                            s += t.w * x_si[static_cast<size_t>(t.dof)];
                        }
                        eps_c[static_cast<size_t>(I)] = s;
                    }
                    Complex g_k[6]{};
                    for (uint8_t a = 0; a < cd.k_count; ++a) {
                        const uint8_t sa = cd.k_slots[a];
                        Complex gv(0.0, 0.0);
                        if (cd.slot_d0[sa] >= 0) gv += cd.slot_w0[sa] * x_si[static_cast<size_t>(phi_off + cd.slot_d0[sa])];
                        if (cd.slot_d1[sa] >= 0) gv += cd.slot_w1[sa] * x_si[static_cast<size_t>(phi_off + cd.slot_d1[sa])];
                        if (cd.slot_kind[sa] == piezo_common::kSlotDirichlet && cd.slot_bc_idx[sa] >= 0) {
                            const double out_s = ((sa & 1u) == 1u) ? 1.0 : -1.0;
                            const double inv_ha = (sa / 2u == 0u) ? ws.inv_dx : ((sa / 2u == 1u) ? ws.inv_dy : ws.inv_dz);
                            gv += (2.0 * out_s * inv_ha * cd.slot_bc_weight[sa]) *
                                  piezo_bc_phasors[static_cast<size_t>(cd.slot_bc_idx[sa])];
                        }
                        g_k[sa] = gv;
                    }
                    for (int I = 0; I < 6; ++I) {
                        Complex sp(0.0, 0.0);
                        for (uint8_t a = 0; a < cd.k_count; ++a) {
                            const uint8_t sa = cd.k_slots[a];
                            sp += cd.p_tilde[sa][I] * g_k[sa];
                        }
                        for (int J = 0; J < 6; ++J) {
                            sp += cd.c_oc[I][J] * eps_c[static_cast<size_t>(J)];
                        }
                        st_dst[12u * cc + 2u * static_cast<size_t>(I) + 0u] += sp.real();
                        st_dst[12u * cc + 2u * static_cast<size_t>(I) + 1u] += sp.imag();
                    }
                }
            }
        }
        /* Pack full 3D magnetization phasor delta_m = q1*e1 + q2*e2 and q1, q2 */
        double *m_dst = out.out_m_complex_re_im + static_cast<size_t>(fi) * 6u * static_cast<size_t>(n_cells);
        double *q_dst = out.out_q_complex_re_im ? out.out_q_complex_re_im + static_cast<size_t>(fi) * 4u * n_cells : nullptr;
        std::memset(m_dst, 0, 6u * static_cast<size_t>(n_cells) * sizeof(double));
        if (q_dst) std::fill_n(q_dst, 4u * n_cells, 0.0);
        for (int f = 0; f < n_fm; ++f) {
            const uint64_t c = cell_of_qpair[static_cast<size_t>(f)];
            const Complex q1 = x_si[static_cast<size_t>(2 * f + 0)];
            const Complex q2 = x_si[static_cast<size_t>(2 * f + 1)];
            if (q_dst) {
                q_dst[4u * c + 0u] = q1.real();
                q_dst[4u * c + 1u] = q1.imag();
                q_dst[4u * c + 2u] = q2.real();
                q_dst[4u * c + 3u] = q2.imag();
            }
            for (int comp = 0; comp < 3; ++comp) {
                const Complex dm = q1 * e1_cell[c][comp] + q2 * e2_cell[c][comp];
                m_dst[6u * c + 2u * static_cast<size_t>(comp) + 0u] = dm.real();
                m_dst[6u * c + 2u * static_cast<size_t>(comp) + 1u] = dm.imag();
            }
        }

        double *u_dst = nullptr;
        if (out_u_cell_re_im != nullptr) {
            u_dst = out_u_cell_re_im + 6u * static_cast<size_t>(fi) * n_cells;
            std::fill_n(u_dst, 6u * n_cells, 0.0);
        }
        /* Mean & max mechanical displacement amplitude across active mechanical cells */
        Complex mean_u[3]{};
        double max_disp = 0.0;
        if (include_mech && n_u > 0) {
            uint64_t mech_cells = 0u;
            for (uint32_t iz = 0; iz < nz; ++iz) {
                const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
                for (uint32_t iy = 0; iy < ny; ++iy) {
                    const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
                    for (uint32_t ix = 0; ix < nx; ++ix) {
                        const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
                        const uint64_t c = cell_idx(ix, iy, iz);
                        if (ws.material_id_mask[c] == 0u) continue;
                        auto rd = [&](int d) -> Complex { return (d >= 0) ? x_si[static_cast<size_t>(d)] : Complex(0.0, 0.0); };
                        const Complex ux = 0.5 * (rd(split_face_plus_dof(0u, fx_idx_of(ix, iy, iz))) + rd(fx_dof(ixp, iy, iz)));
                        const Complex uy = 0.5 * (rd(split_face_plus_dof(1u, fy_idx_of(ix, iy, iz))) + rd(fy_dof(ix, iyp, iz)));
                        const Complex uz = 0.5 * (rd(split_face_plus_dof(2u, fz_idx_of(ix, iy, iz))) + rd(fz_dof(ix, iy, izp)));
                        const Complex displacement[3] = {ux, uy, uz};
                        for (int component = 0; component < 3; ++component) {
                            mean_u[component] += displacement[component];
                            if (u_dst != nullptr) {
                                const size_t j = 6u * c + 2u * component;
                                u_dst[j] = displacement[component].real();
                                u_dst[j + 1] = displacement[component].imag();
                            }
                        }
                        max_disp = std::max(max_disp, std::sqrt(std::norm(ux) + std::norm(uy) + std::norm(uz)));
                        ++mech_cells;
                    }
                }
            }
            if (mech_cells > 0u) {
                const double inv_mc = 1.0 / static_cast<double>(mech_cells);
                for (int comp = 0; comp < 3; ++comp) mean_u[comp] *= inv_mc;
            }
        }

        double *mu_dst = out.out_mean_delta_u_re_im + 6u * static_cast<size_t>(fi);
        mu_dst[0] = mean_u[0].real(); mu_dst[1] = mean_u[0].imag();
        mu_dst[2] = mean_u[1].real(); mu_dst[3] = mean_u[1].imag();
        mu_dst[4] = mean_u[2].real(); mu_dst[5] = mean_u[2].imag();
        out.out_disp_amplitude_m[fi] = max_disp;
        out.out_absorbed_power_w[fi] = p_abs;
        out.out_eps_q[fi] = eps_q;
        out.out_eps_u[fi] = eps_u;
        out.out_max_block_residual[fi] = max_res;
        return true;
    };

    std::vector<double> w_scaled(desc.freq_count);
    for (uint32_t fi = 0; fi < desc.freq_count; ++fi) {
        w_scaled[fi] = (kTwoPi * desc.frequencies_hz[fi]) / w_ref;
    }

    /* 7. Solve Congruently-Scaled Complex Sparse Linear Systems on CPU (MKL PARDISO mtype=13) or GPU (cuDSS CUDSS_C_64F) */
    uint64_t cudss_npivots_total = 0u;
    bool used_gpu = false;

    if (desc.use_gpu != 0u) {
        /* Always use CUDSS_MTYPE_GENERAL + FULL CSR so arbitrary damped/lossless complex systems
         * match CPU MKL PARDISO mtype=13 identically with zero Hermitian assumptions! */
        if (!gpu_cudss_harmonic_balance_sweep(
                n_tot, false,
                csr_scaled.row_offsets, csr_scaled.col_indices,
                csr_scaled.L_val, csr_scaled.B1_val, csr_scaled.M2_val,
                w_scaled, rhs_columns, columns, consume, cudss_npivots_total, err_out)) {
            return false; /* STRICT: NO silent CPU fallback! */
        }
        used_gpu = true;
    } else {
        const size_t nnz = csr_scaled.col_indices.size();
        std::vector<int64_t> ia64(static_cast<size_t>(n_tot + 1));
        std::vector<int64_t> ja64(nnz);
        for (int i = 0; i <= n_tot; ++i) ia64[static_cast<size_t>(i)] = csr_scaled.row_offsets[static_cast<size_t>(i)];
        for (size_t k = 0; k < nnz; ++k) ja64[k] = csr_scaled.col_indices[k];
        std::vector<double> vals_interleaved(2u * nnz);
        std::vector<Complex> solution(n_tot);
        /* Reuse PARDISO Phase 11 symbolic analysis ONCE for the fixed CSR sparsity pattern,
         * running only Phase 22 (numeric refactorization) + Phase 33 (solve) per frequency point! */
        MklPardisoElasticSolver pardiso;
        for (uint32_t fi = 0; fi < desc.freq_count; ++fi) {
            const double ws_f = w_scaled[fi];
            const double ws2 = ws_f * ws_f;
            for (size_t k = 0; k < nnz; ++k) {
                const Complex z = csr_scaled.L_val[k] +
                                  Complex(0.0, ws_f) * csr_scaled.B1_val[k] -
                                  ws2 * csr_scaled.M2_val[k];
                vals_interleaved[2u * k + 0u] = z.real();
                vals_interleaved[2u * k + 1u] = z.imag();
            }
            if (fi == 0u) {
                if (!pardiso.analyze_csr(n_tot, 13, 0, ia64, ja64, vals_interleaved, err_out)) {
                    return false;
                }
            }
            if (!pardiso.refactorize_values_csr(vals_interleaved, err_out)) return false;
            for (size_t column = 0; column < columns; ++column) {
                const auto *rhs = reinterpret_cast<const double *>(rhs_columns.data() + column * n_tot);
                if (!pardiso.solve_csr(rhs, reinterpret_cast<double *>(solution.data()), err_out) ||
                    !consume(fi, column, solution.data())) return false;
            }
        }
        used_gpu = false;
    }

    out.out_cudss_npivots_total = cudss_npivots_total;
    out.out_used_gpu = used_gpu ? 1u : 0u;
    out.out_n_q_dof = static_cast<uint32_t>(n_q);
    out.out_n_u_dof = static_cast<uint32_t>(n_u);
    out.out_n_ghost_dof = static_cast<uint32_t>(n_g);
    return true;
}

} // namespace

bool solve_harmonic_balance_3d_v22(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 &desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    fullmag_fdm_harmonic_balance_3d_result_v1 &out,
    std::string &err_out, double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count)
{
    return solve_harmonic_balance_3d_impl(
        desc, v21, v22, nullptr, out, err_out,
        out_u_cell_re_im, u_double_count, nullptr, 0u,
        out_strain, out_stress, tensor_double_count);
}

bool solve_harmonic_balance_3d_v21(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 &desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    fullmag_fdm_harmonic_balance_3d_result_v1 &out,
    std::string &err_out, double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count)
{
    return solve_harmonic_balance_3d_impl(
        desc, v21, nullptr, nullptr, out, err_out,
        out_u_cell_re_im, u_double_count, nullptr, 0u,
        out_strain, out_stress, tensor_double_count);
}

bool solve_harmonic_balance_3d_piezo(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 &desc,
    const fullmag_fdm_piezo_desc_v1 &piezo,
    fullmag_fdm_harmonic_balance_3d_result_v1 &out,
    std::string &err_out,
    double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_phi_e_re_im, uint64_t phi_e_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count)
{
    return solve_harmonic_balance_3d_impl(
        desc, nullptr, nullptr, &piezo, out, err_out,
        out_u_cell_re_im, u_double_count, out_phi_e_re_im, phi_e_double_count,
        out_strain, out_stress, tensor_double_count);
}

bool solve_harmonic_balance_3d(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 &desc,
    fullmag_fdm_harmonic_balance_3d_result_v1 &out,
    std::string &err_out, double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count)
{
    return solve_harmonic_balance_3d_impl(
        desc, nullptr, nullptr, nullptr, out, err_out,
        out_u_cell_re_im, u_double_count, nullptr, 0u,
        out_strain, out_stress, tensor_double_count);
}

/* ============================================================================
 * Public Entrypoint 3: Task 14 Spectral Probes
 * ============================================================================ */

namespace {

bool run_probe_anisotropy_and_rayleigh_checks(std::string &out_json, std::string &err_out) {
    err_out.clear();
    const double id9[9] = {1, 0, 0, 0, 1, 0, 0, 0, 1};
    const double u_z[3] = {0.0, 0.0, 1.0};
    const double c1[3] = {1.0, 0.0, 0.0};
    const double c2[3] = {0.0, 1.0, 0.0};
    const double c3[3] = {0.0, 0.0, 1.0};

    /* 1. Uniaxial Ku2 easy-axis (s=1) tangent stiffness = 2*(Ku1 + 2*Ku2) and tilted s=0.8 gradient + Hessian vs FD */
    const double ku1 = 2.0e4;
    const double ku2 = 5.0e3;
    const double m_z[3] = {0.0, 0.0, 1.0};
    const double e1_z[3] = {1.0, 0.0, 0.0};
    const double e2_z[3] = {0.0, 1.0, 0.0};
    AnisotropyGradHess ani_z{};
    eval_anisotropy_grad_hess(true, ku1, ku2, u_z, false, 0, 0, 0, c1, c2, c3, false, 0.0, id9, m_z, ani_z);
    double A_z[2][2]{}, G_qw_z[2][3]{}, K_ww_z[3][3]{};
    eval_melcher_rotation_tensors(ani_z, m_z, e1_z, e2_z, A_z, G_qw_z, K_ww_z);
    const double expected_easy_stiff = 2.0 * (ku1 + 2.0 * ku2);
    const double ku2_easy_rel_err = std::max(std::fabs(A_z[0][0] - expected_easy_stiff),
                                             std::fabs(A_z[1][1] - expected_easy_stiff)) / expected_easy_stiff;

    const double m_tilt[3] = {0.6, 0.0, 0.8};
    AnisotropyGradHess ani_t{};
    eval_anisotropy_grad_hess(true, ku1, ku2, u_z, false, 0, 0, 0, c1, c2, c3, false, 0.0, id9, m_tilt, ani_t);
    const double expected_gz = -2.0 * ku1 * 0.8 - 4.0 * ku2 * 0.8 * 0.8 * 0.8;
    const double expected_hzz = -2.0 * ku1 - 12.0 * ku2 * 0.8 * 0.8;
    const double ku2_tilt_rel_err = std::max(std::fabs(ani_t.g[2] - expected_gz) / std::fabs(expected_gz),
                                             std::fabs(ani_t.H[2][2] - expected_hzz) / std::fabs(expected_hzz));

    /* 2. Cubic Kc3 along [111]: H_i = -8*Kc3*c_i / (9*mu0*Ms) and Hessian vs central FD */
    const double kc3 = 4.2e4;
    const double ms_test = 800.0e3;
    const double comp = 1.0 / std::sqrt(3.0);
    const double m_111[3] = {comp, comp, comp};
    AnisotropyGradHess ani_c3{};
    eval_anisotropy_grad_hess(false, 0, 0, u_z, true, 0.0, 0.0, kc3, c1, c2, c3, false, 0.0, id9, m_111, ani_c3);
    const double expected_h_111 = -8.0 * kc3 * comp / (9.0 * kMu0 * ms_test);
    double kc3_field_rel_err = 0.0;
    for (int i = 0; i < 3; ++i) {
        const double h_i = -ani_c3.g[i] / (kMu0 * ms_test);
        kc3_field_rel_err = std::max(kc3_field_rel_err, std::fabs(h_i - expected_h_111) / std::fabs(expected_h_111));
    }
    const double eps_fd = 1.0e-6;
    double kc3_hess_rel_err = 0.0;
    const double m_gen[3] = {0.35, 0.55, std::sqrt(1.0 - 0.35 * 0.35 - 0.55 * 0.55)};
    AnisotropyGradHess ani_gen{};
    eval_anisotropy_grad_hess(false, 0, 0, u_z, true, 0.0, 0.0, kc3, c1, c2, c3, false, 0.0, id9, m_gen, ani_gen);
    for (int j = 0; j < 3; ++j) {
        double mp[3] = {m_gen[0], m_gen[1], m_gen[2]};
        double mm[3] = {m_gen[0], m_gen[1], m_gen[2]};
        mp[j] += eps_fd;
        mm[j] -= eps_fd;
        AnisotropyGradHess ap{}, am{};
        eval_anisotropy_grad_hess(false, 0, 0, u_z, true, 0.0, 0.0, kc3, c1, c2, c3, false, 0.0, id9, mp, ap);
        eval_anisotropy_grad_hess(false, 0, 0, u_z, true, 0.0, 0.0, kc3, c1, c2, c3, false, 0.0, id9, mm, am);
        for (int i = 0; i < 3; ++i) {
            const double h_fd = (ap.g[i] - am.g[i]) / (2.0 * eps_fd);
            kc3_hess_rel_err = std::max(kc3_hess_rel_err, std::fabs(ani_gen.H[i][j] - h_fd) / kc3);
        }
    }

    /* 3. Solid-air u0 interior reconstruction (MUST NOT difference across air material_id_mask == 0!) */
    CpuHpcWorkspace ws_air{};
    ws_air.nx = 4; ws_air.ny = 1; ws_air.nz = 1;
    ws_air.n_cells = 4;
    ws_air.dx = 10.0e-9; ws_air.dy = 10.0e-9; ws_air.dz = 10.0e-9;
    ws_air.inv_dx = 1.0 / ws_air.dx; ws_air.inv_dy = 1.0 / ws_air.dy; ws_air.inv_dz = 1.0 / ws_air.dz;
    ws_air.periodic[0] = ws_air.periodic[1] = ws_air.periodic[2] = 0u;
    ws_air.material_id_mask = {0u, 1u, 1u, 0u}; /* air | solid | solid | air */
    const double target_exx = 1.25e-5;
    const double u_offset = 1.0e-3; /* Huge rigid offset that would corrupt strain if differenced against air u0=0! */
    std::vector<double> u0_air(12, 0.0);
    u0_air[3u * 1u + 0u] = u_offset;
    u0_air[3u * 2u + 0u] = u_offset + target_exx * ws_air.dx;
    std::vector<std::array<double, 6>> eps0_air;
    std::vector<std::array<double, 3>> rot0_air;
    reconstruct_static_strain_and_rot_from_cell_u0(ws_air, u0_air.data(), eps0_air, rot0_air);
    const double solid_air_eps_err = std::max(
        std::fabs(eps0_air[1][0] - target_exx),
        std::fabs(eps0_air[2][0] - target_exx)) / target_exx;

    /* 4. Static rotation rot0_xyz SO(3) covariance check */
    const double alpha_rot = 0.07;
    const double rot0_v[3] = {0.0, alpha_rot, 0.0}; /* omega_xz -> rotates z toward +x */
    const double m_rot[3] = {std::sin(alpha_rot), 0.0, std::cos(alpha_rot)};
    double e1_r[3]{}, e2_r[3]{}, m_r_norm[3]{};
    build_tangent_basis(m_rot, e1_r, e2_r, m_r_norm);
    AnisotropyGradHess ani_rot{};
    eval_anisotropy_grad_hess_with_rot0(
        true, ku1, 0.0, u_z, false, 0, 0, 0, c1, c2, c3, false, 0.0, id9,
        true, rot0_v, m_r_norm, ani_rot);
    double A_rot[2][2]{}, G_rot[2][3]{}, K_rot[3][3]{};
    eval_melcher_rotation_tensors(ani_rot, m_r_norm, e1_r, e2_r, A_rot, G_rot, K_rot);
    const double rot0_cov_err = std::max(std::fabs(A_rot[0][0] - 2.0 * ku1),
                                         std::fabs(A_rot[1][1] - 2.0 * ku1)) / (2.0 * ku1);

    /* 5. PARDISO Phase 11 symbolic analysis reuse across a 3-frequency complex mtype=13 sweep */
    const int64_t n_p = 4;
    const std::vector<int64_t> ia_p = {0, 2, 5, 8, 10};
    const std::vector<int64_t> ja_p = {0, 1, 0, 1, 2, 1, 2, 3, 2, 3};
    const std::vector<double> rhs_p = {1.0, 0.0, 0.0, 1.0, -0.5, 0.25, 0.3, -0.7};
    std::vector<double> sol_p(8, 0.0);
    MklPardisoElasticSolver pardiso;
    double pardiso_max_res = 0.0;
    const double freqs[3] = {1.0, 2.5, 4.0};
    for (int fi = 0; fi < 3; ++fi) {
        const double w = freqs[fi];
        std::vector<double> vals_p(2u * ja_p.size(), 0.0);
        for (int64_t r = 0; r < n_p; ++r) {
            for (int64_t k = ia_p[static_cast<size_t>(r)]; k < ia_p[static_cast<size_t>(r + 1)]; ++k) {
                const int64_t col = ja_p[static_cast<size_t>(k)];
                if (r == col) {
                    vals_p[2u * static_cast<size_t>(k) + 0u] = 4.0 - 0.1 * w * w;
                    vals_p[2u * static_cast<size_t>(k) + 1u] = 0.25 * w;
                } else {
                    vals_p[2u * static_cast<size_t>(k) + 0u] = -1.0;
                    vals_p[2u * static_cast<size_t>(k) + 1u] = (col > r) ? (0.05 * w) : (-0.05 * w);
                }
            }
        }
        if (fi == 0) {
            if (!pardiso.analyze_csr(n_p, 13, 0, ia_p, ja_p, vals_p, err_out)) return false;
        }
        if (!pardiso.refactorize_values_csr(vals_p, err_out) ||
            !pardiso.solve_csr(rhs_p.data(), sol_p.data(), err_out)) {
            return false;
        }
        double rn2 = 0.0, bn2 = 0.0;
        for (int64_t r = 0; r < n_p; ++r) {
            Complex acc(0.0, 0.0);
            for (int64_t k = ia_p[static_cast<size_t>(r)]; k < ia_p[static_cast<size_t>(r + 1)]; ++k) {
                const int64_t col = ja_p[static_cast<size_t>(k)];
                const Complex a_rc(vals_p[2u * static_cast<size_t>(k) + 0u], vals_p[2u * static_cast<size_t>(k) + 1u]);
                const Complex x_c(sol_p[2u * static_cast<size_t>(col) + 0u], sol_p[2u * static_cast<size_t>(col) + 1u]);
                acc += a_rc * x_c;
            }
            const Complex b_r(rhs_p[2u * static_cast<size_t>(r) + 0u], rhs_p[2u * static_cast<size_t>(r) + 1u]);
            rn2 += std::norm(acc - b_r);
            bn2 += std::norm(b_r);
        }
        pardiso_max_res = std::max(pardiso_max_res, std::sqrt(rn2 / bn2));
    }

    std::ostringstream os;
    os << std::scientific << std::setprecision(15)
       << "{"
       << "\"ku2_easy_rel_err\":" << ku2_easy_rel_err << ","
       << "\"ku2_tilt_rel_err\":" << ku2_tilt_rel_err << ","
       << "\"kc3_field_rel_err\":" << kc3_field_rel_err << ","
       << "\"kc3_hess_rel_err\":" << kc3_hess_rel_err << ","
       << "\"solid_air_eps_err\":" << solid_air_eps_err << ","
       << "\"rot0_cov_err\":" << rot0_cov_err << ","
       << "\"pardiso_phase11_count\":" << pardiso.phase11_count() << ","
       << "\"pardiso_phase22_count\":" << pardiso.phase22_count() << ","
       << "\"pardiso_max_res\":" << pardiso_max_res
       << "}";
    out_json = os.str();
    return true;
}

bool run_probe_kv_free_surface_ghost_damping(bool use_gpu, std::string &out_json, std::string &err_out) {
    err_out.clear();
    const uint32_t nz = 4u;
    const double dz = 20.0e-9;
    std::vector<fullmag_fdm_floquet_1d_layer_v1> layers(nz);
    for (uint32_t k = 0; k < nz; ++k) {
        layers[k] = make_yig_layer(170.0e3, 2.0e-3, true, false);
        /* Nonzero Kelvin-Voigt shear viscosity & Rayleigh stiffness damping on free-surface film! */
        layers[k].eta_kv_voigt_lab[3 * 6 + 3] = 1.5e-3;
        layers[k].eta_kv_voigt_lab[4 * 6 + 4] = 1.5e-3;
        layers[k].eta_kv_voigt_lab[5 * 6 + 5] = 1.5e-3;
        layers[k].beta_k_s = 1.0e-13;
    }

    const double k_vec[3] = {2.0e7, 0.0, 0.0};
    fullmag_fdm_floquet_1d_ext_desc_v1 desc{};
    desc.abi_version = FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1;
    desc.struct_size = sizeof(desc);
    desc.nz = nz;
    desc.dx_m = dz; desc.dy_m = dz; desc.dz_m = dz;
    desc.gamma0_m_a_s = kDefaultGamma0;
    desc.periodic_z = 0u;
    desc.bc_z_minus = kBcFree;
    desc.bc_z_plus = kBcFree;
    desc.include_exchange = 1u;
    desc.include_demag = 1u;
    desc.include_mechanics = 1u;
    desc.include_k_rot_uu = 1u;
    desc.use_gpu = use_gpu ? 1u : 0u;
    desc.target_kind = kTargetLowest;
    desc.requested_mode_count = 6u;
    desc.modal_residual_tol = 1.0e-8;
    desc.layers = layers.data();
    desc.k_point_count = 1u;
    desc.k_vectors_rad_per_m = k_vec;

    Floquet1DPencil pen{};
    std::vector<CertifiedMode1D> all_modes;
    bool used_gpu = false;
    if (!solve_floquet_1d_single_k(desc, k_vec[0], k_vec[1], k_vec[2], pen, all_modes, used_gpu, err_out)) {
        return false;
    }

    std::vector<CertifiedMode1D> phys;
    for (const auto &m : all_modes) {
        if (!std::isfinite(m.omega_rad_s.real()) || !std::isfinite(m.omega_rad_s.imag())) continue;
        if (m.omega_rad_s.real() <= 1.0e-3 || m.omega_rad_s.real() <= 1.0e-9 * std::fabs(m.omega_rad_s.imag())) continue;
        phys.push_back(m);
    }
    std::sort(phys.begin(), phys.end(), [](const CertifiedMode1D &a, const CertifiedMode1D &b) {
        return a.omega_rad_s.real() < b.omega_rad_s.real();
    });
    if (phys.size() > 6u) phys.resize(6u);

    double max_res = 0.0;
    double max_eps_g = 0.0;
    double min_omega_im = 1.0e300;
    for (const auto &m : phys) {
        max_res = std::max(max_res, m.max_block_residual);
        max_eps_g = std::max(max_eps_g, m.eps_g);
        min_omega_im = std::min(min_omega_im, m.omega_rad_s.imag());
    }

    std::ostringstream os;
    os << std::scientific << std::setprecision(15)
       << "{"
       << "\"used_gpu\":" << (used_gpu ? "true" : "false") << ","
       << "\"n_g_visc\":" << pen.n_g_visc << ","
       << "\"modes_count\":" << phys.size() << ","
       << "\"max_block_residual\":" << max_res << ","
       << "\"max_eps_g\":" << max_eps_g << ","
       << "\"min_omega_im_rad_s\":" << min_omega_im << ","
       << "\"omega_re_rad_s\":[";
    for (size_t i = 0; i < phys.size(); ++i) {
        if (i > 0) os << ",";
        os << phys[i].omega_rad_s.real();
    }
    os << "],\"omega_im_rad_s\":[";
    for (size_t i = 0; i < phys.size(); ++i) {
        if (i > 0) os << ",";
        os << phys[i].omega_rad_s.imag();
    }
    os << "]}";
    out_json = os.str();
    return true;
}

bool run_probe_piezo_saw_vacuum(bool use_gpu, std::string &out_json, std::string &err_out) {
    err_out.clear();
    struct PiezoSawPreset {
        const char *name;
        double rho;
        double c_cryst[6][6];
        double e_cryst[3][6];
        double eps_r_11;
        double eps_r_33;
        double rot[9]; /* lab = R * cryst */
    };

    auto make_trigonal_c = [](double c11, double c12, double c13, double c14, double c33, double c44, double out_c[6][6]) {
        for (int i = 0; i < 6; ++i)
            for (int j = 0; j < 6; ++j) out_c[i][j] = 0.0;
        const double c66 = 0.5 * (c11 - c12);
        out_c[0][0] = c11; out_c[1][1] = c11; out_c[2][2] = c33;
        out_c[0][1] = out_c[1][0] = c12;
        out_c[0][2] = out_c[2][0] = c13;
        out_c[1][2] = out_c[2][1] = c13;
        out_c[0][3] = out_c[3][0] = +c14;
        out_c[1][3] = out_c[3][1] = -c14;
        out_c[3][3] = c44;
        out_c[4][4] = c44;
        out_c[5][5] = c66;
        out_c[4][5] = out_c[5][4] = +c14;
    };
    auto make_hex_c = [](double c11, double c12, double c13, double c33, double c44, double out_c[6][6]) {
        for (int i = 0; i < 6; ++i)
            for (int j = 0; j < 6; ++j) out_c[i][j] = 0.0;
        out_c[0][0] = c11; out_c[1][1] = c11; out_c[2][2] = c33;
        out_c[0][1] = out_c[1][0] = c12;
        out_c[0][2] = out_c[2][0] = c13;
        out_c[1][2] = out_c[2][1] = c13;
        out_c[3][3] = c44;
        out_c[4][4] = c44;
        out_c[5][5] = 0.5 * (c11 - c12);
    };
    auto make_trigonal_e = [](double e15, double e22, double e31, double e33, double out_e[3][6]) {
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 6; ++j) out_e[i][j] = 0.0;
        out_e[0][4] = e15; out_e[0][5] = -e22;
        out_e[1][0] = -e22; out_e[1][1] = e22; out_e[1][3] = e15;
        out_e[2][0] = e31; out_e[2][1] = e31; out_e[2][2] = e33;
    };
    auto make_hex_e = [](double e15, double e31, double e33, double out_e[3][6]) {
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 6; ++j) out_e[i][j] = 0.0;
        out_e[0][4] = e15;
        out_e[1][3] = e15;
        out_e[2][0] = e31; out_e[2][1] = e31; out_e[2][2] = e33;
    };

    const double th128 = 128.0 * kPi / 180.0;
    const double c128 = std::cos(th128), s128 = std::sin(th128);
    PiezoSawPreset presets[5]{};

    presets[0].name = "YZ-LiNbO3";
    presets[0].rho = 4647.0;
    make_trigonal_c(203.0e9, 53.0e9, 75.0e9, 9.0e9, 245.0e9, 60.0e9, presets[0].c_cryst);
    make_trigonal_e(3.70, 2.50, 0.20, 1.30, presets[0].e_cryst);
    presets[0].eps_r_11 = 44.0; presets[0].eps_r_33 = 29.0;
    { const double r[9] = {0.0, 0.0, 1.0,  1.0, 0.0, 0.0,  0.0, 1.0, 0.0}; std::memcpy(presets[0].rot, r, sizeof(r)); }

    presets[1].name = "128YX-LiNbO3";
    presets[1].rho = 4647.0;
    make_trigonal_c(203.0e9, 53.0e9, 75.0e9, 9.0e9, 245.0e9, 60.0e9, presets[1].c_cryst);
    make_trigonal_e(3.70, 2.50, 0.20, 1.30, presets[1].e_cryst);
    presets[1].eps_r_11 = 44.0; presets[1].eps_r_33 = 29.0;
    { const double r[9] = {1.0, 0.0, 0.0,  0.0, s128, -c128,  0.0, c128, s128}; std::memcpy(presets[1].rot, r, sizeof(r)); }

    presets[2].name = "YX-LiTaO3";
    presets[2].rho = 7454.0;
    make_trigonal_c(233.0e9, 47.0e9, 80.0e9, -11.0e9, 275.0e9, 94.0e9, presets[2].c_cryst);
    make_trigonal_e(2.60, 1.60, 0.0, 1.90, presets[2].e_cryst);
    presets[2].eps_r_11 = 41.0; presets[2].eps_r_33 = 43.0;
    { const double r[9] = {1.0, 0.0, 0.0,  0.0, 0.0, -1.0,  0.0, 1.0, 0.0}; std::memcpy(presets[2].rot, r, sizeof(r)); }

    presets[3].name = "AlN";
    presets[3].rho = 3260.0;
    make_hex_c(345.0e9, 125.0e9, 120.0e9, 395.0e9, 118.0e9, presets[3].c_cryst);
    make_hex_e(-0.48, -0.58, 1.55, presets[3].e_cryst);
    presets[3].eps_r_11 = 8.0; presets[3].eps_r_33 = 9.5;
    { const double r[9] = {1.0, 0.0, 0.0,  0.0, 1.0, 0.0,  0.0, 0.0, 1.0}; std::memcpy(presets[3].rot, r, sizeof(r)); }

    presets[4].name = "ZnO";
    presets[4].rho = 5680.0;
    make_hex_c(209.7e9, 121.1e9, 105.1e9, 210.9e9, 42.47e9, presets[4].c_cryst);
    make_hex_e(-0.48, -0.573, 1.32, presets[4].e_cryst);
    presets[4].eps_r_11 = 8.55; presets[4].eps_r_33 = 10.2;
    { const double r[9] = {1.0, 0.0, 0.0,  0.0, 1.0, 0.0,  0.0, 0.0, 1.0}; std::memcpy(presets[4].rot, r, sizeof(r)); }

    const uint32_t nz = 96u;
    const double h_sub = 1.8e-6;
    const double dz = h_sub / static_cast<double>(nz);
    const double k_saw = 1.0e7; /* k*H = 18 */
    const double k_vec[3] = {k_saw, 0.0, 0.0};
    bool used_gpu_any = false;

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{\"case\":\"" << (use_gpu ? "piezo_saw_vacuum_gpu" : "piezo_saw_vacuum_cpu") << "\""
        << ",\"used_gpu\":";

    std::ostringstream mats_ss;
    mats_ss << std::setprecision(16) << "{";

    for (int pi = 0; pi < 5; ++pi) {
        const auto &pr = presets[pi];
        double bond[6][6]{};
        build_bond_m_sigma(pr.rot, bond);

        /* Rotate C_lab = M_sigma * C_cryst * M_sigma^T */
        double c_lab[36]{};
        for (int I = 0; I < 6; ++I) {
            for (int J = 0; J < 6; ++J) {
                double s = 0.0;
                for (int a = 0; a < 6; ++a)
                    for (int b = 0; b < 6; ++b)
                        s += bond[I][a] * pr.c_cryst[a][b] * bond[J][b];
                c_lab[I * 6 + J] = s;
            }
        }
        /* Rotate e_lab = R * e_cryst * M_sigma^T */
        double e_lab[18]{};
        for (int i = 0; i < 3; ++i) {
            for (int J = 0; J < 6; ++J) {
                double s = 0.0;
                for (int a = 0; a < 3; ++a)
                    for (int b = 0; b < 6; ++b)
                        s += pr.rot[3 * i + a] * pr.e_cryst[a][b] * bond[J][b];
                e_lab[i * 6 + J] = s;
            }
        }
        /* Rotate eps_lab = R * diag(eps_11, eps_11, eps_33) * R^T */
        const double eps_diag[3] = {
            pr.eps_r_11 * piezo_common::kEps0,
            pr.eps_r_11 * piezo_common::kEps0,
            pr.eps_r_33 * piezo_common::kEps0,
        };
        double eps_m[3][3]{};
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                for (int a = 0; a < 3; ++a)
                    eps_m[i][j] += pr.rot[3 * i + a] * eps_diag[a] * pr.rot[3 * j + a];
        const double eps_upper[6] = {
            eps_m[0][0], eps_m[0][1], eps_m[0][2],
            eps_m[1][1], eps_m[1][2], eps_m[2][2],
        };

        std::vector<fullmag_fdm_floquet_1d_layer_v1> layers(nz);
        std::vector<fullmag_fdm_floquet_1d_piezo_layer_v1> p_layers(nz);
        for (uint32_t k = 0; k < nz; ++k) {
            layers[k].rho_kg_m3 = pr.rho;
            std::memcpy(layers[k].c_voigt_lab, c_lab, sizeof(c_lab));
            std::memcpy(layers[k].crystal_rot_row_major, pr.rot, sizeof(pr.rot));
            layers[k].is_ferromagnet = 0u;
            p_layers[k].piezo_active = 1u;
            std::memcpy(p_layers[k].e_voigt_lab_c_m2, e_lab, sizeof(e_lab));
            std::memcpy(p_layers[k].epsilon_s_lab_upper, eps_upper, sizeof(eps_upper));
        }

        auto solve_v_saw = [&](uint32_t top_elec_bc, double &v_out) -> bool {
            fullmag_fdm_floquet_1d_ext_desc_v1 d{};
            d.abi_version = FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1;
            d.struct_size = sizeof(d);
            d.nz = nz;
            d.dx_m = 2.0e-9;
            d.dy_m = 2.0e-9;
            d.dz_m = dz;
            d.gamma0_m_a_s = kDefaultGamma0;
            d.periodic_z = 0u;
            d.bc_z_minus = kBcClamped;
            d.bc_z_plus = kBcFree;
            d.include_exchange = 0u;
            d.include_demag = 0u;
            d.include_mechanics = 1u;
            d.include_k_rot_uu = 0u;
            d.use_gpu = use_gpu ? 1u : 0u;
            d.target_kind = kTargetLowest;
            d.requested_mode_count = 4u;
            d.modal_residual_tol = 1.0e-8;
            d.layers = layers.data();
            d.k_point_count = 1u;
            d.k_vectors_rad_per_m = k_vec;

            fullmag_fdm_floquet_1d_piezo_desc_v1 pd{};
            pd.abi_version = FULLMAG_FDM_PIEZOELECTRIC_ABI_V1;
            pd.struct_size = sizeof(pd);
            pd.layer_count = nz;
            pd.electric_bc_z_minus = FULLMAG_FDM_ELECTRIC_BC_GROUNDED;
            pd.electric_bc_z_plus = top_elec_bc;
            pd.layers = p_layers.data();

            Floquet1DPencil pen{};
            std::vector<CertifiedMode1D> all_modes;
            bool ug = false;
            if (!solve_floquet_1d_single_k(d, k_saw, 0.0, 0.0, pen, all_modes, ug, err_out, nullptr, &pd)) {
                return false;
            }
            used_gpu_any = used_gpu_any || ug;
            double best_w = std::numeric_limits<double>::infinity();
            for (const auto &m : all_modes) {
                if (!std::isfinite(m.omega_rad_s.real())) continue;
                if (m.omega_rad_s.real() > 1.0e5 && m.omega_rad_s.real() < best_w) {
                    best_w = m.omega_rad_s.real();
                }
            }
            if (!std::isfinite(best_w)) {
                err_out = std::string("run_probe_piezo_saw_vacuum: no SAW mode found for ") + pr.name;
                return false;
            }
            v_out = best_w / k_saw;
            return true;
        };

        double v_sh = 0.0, v_vac = 0.0, v_dn0 = 0.0;
        if (!solve_v_saw(FULLMAG_FDM_ELECTRIC_BC_GROUNDED, v_sh) ||
            !solve_v_saw(FULLMAG_FDM_ELECTRIC_BC_VACUUM_HALFSPACE, v_vac) ||
            !solve_v_saw(FULLMAG_FDM_ELECTRIC_BC_OPEN_CIRCUIT, v_dn0)) {
            return false;
        }
        const double k2_vac = 2.0 * (v_vac - v_sh) / v_vac;
        const double k2_dn0 = 2.0 * (v_dn0 - v_sh) / v_dn0;
        if (pi > 0) mats_ss << ",";
        mats_ss << "\"" << pr.name << "\":{"
                << "\"v_short_m_s\":" << v_sh
                << ",\"v_open_vac_m_s\":" << v_vac
                << ",\"v_open_dn0_m_s\":" << v_dn0
                << ",\"k2_vac\":" << k2_vac
                << ",\"k2_dn0\":" << k2_dn0
                << "}";
    }
    mats_ss << "}";

    oss << (used_gpu_any ? "true" : "false")
        << ",\"ok\":true"
        << ",\"k_rad_per_m\":" << k_saw
        << ",\"nz\":" << nz
        << ",\"materials\":" << mats_ss.str()
        << "}";
    out_json = oss.str();
    return true;
}

} // namespace

bool run_fdm_spectral_probe(
    const char *case_name,
    std::string &out_json,
    std::string &err_out)
{
    err_out.clear();
    out_json.clear();
    if (case_name == nullptr) {
        err_out = "run_fdm_spectral_probe: null case_name";
        return false;
    }
    const std::string c(case_name);
    if (c == "pma_goldstone_and_demag_cpu") return run_probe_pma_goldstone_and_demag(false, out_json, err_out);
    if (c == "pma_goldstone_and_demag_gpu") return run_probe_pma_goldstone_and_demag(true, out_json, err_out);
    if (c == "yig_anticrossing_cpu") return run_probe_yig_anticrossing(false, out_json, err_out);
    if (c == "yig_anticrossing_gpu") return run_probe_yig_anticrossing(true, out_json, err_out);
    if (c == "anisotropy_and_rayleigh_checks") return run_probe_anisotropy_and_rayleigh_checks(out_json, err_out);
    if (c == "kv_free_surface_ghost_damping_cpu") return run_probe_kv_free_surface_ghost_damping(false, out_json, err_out);
    if (c == "kv_free_surface_ghost_damping_gpu") return run_probe_kv_free_surface_ghost_damping(true, out_json, err_out);
    if (c == "piezo_saw_vacuum_cpu") return run_probe_piezo_saw_vacuum(false, out_json, err_out);
    if (c == "piezo_saw_vacuum_gpu") return run_probe_piezo_saw_vacuum(true, out_json, err_out);
    err_out = "run_fdm_spectral_probe: unknown probe case '" + c + "'";
    return false;
}

#if !(defined(FULLMAG_HAS_CUDA) && FULLMAG_HAS_CUDA)
bool gpu_cusolver_zgeev_colmajor(
    int, const std::vector<Complex> &, std::vector<Complex> &, std::vector<Complex> &, std::string &err_out)
{
    err_out = "gpu_cusolver_zgeev_colmajor: libfullmag_fdm built without CUDA";
    return false;
}
bool gpu_cudss_harmonic_balance_sweep(
    int, bool, const std::vector<int> &, const std::vector<int> &,
    const std::vector<Complex> &, const std::vector<Complex> &, const std::vector<Complex> &,
    const std::vector<double> &, const std::vector<Complex> &, size_t,
    const HarmonicSolutionConsumer &, uint64_t &, std::string &err_out)
{
    err_out = "gpu_cudss_harmonic_balance_sweep: libfullmag_fdm built without CUDA";
    return false;
}
#endif

} // namespace spectral
} // namespace fdm
} // namespace fullmag
