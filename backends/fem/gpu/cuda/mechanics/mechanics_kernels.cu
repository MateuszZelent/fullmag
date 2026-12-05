/*
 * FEM GPU CUDA kernels for bidirectional magnetoelasticity:
 *   - Union CSR effective matrix assembly & Dirichlet/pinned-row masking
 *   - Sync-free CUBLAS_POINTER_MODE_DEVICE Frozen-Factor PCG & Hypre PCG control kernels
 *   - M-orthogonal RBM projection & oblique RollerSymmetry orthogonal transform
 *   - DeviceCsrTriple forward f_mel (STRICTLY WITHOUT w_a nodal volume factor!) and
 *     exact discrete variational adjoint H_mel + E_mel (including Bond crystal rotation
 *     and Melcher O(omega^2) rotational coupling)
 *   - GPU K_rot(m) CSR assembly
 *   - GPU AcousticDriveIR evaluation (IdtSurfaceTraction .cos(), PicosecondLaserStrain
 *     with tau_cool_s, HarmonicSurfaceTraction, Tabulated / TimeEnvelopeIR)
 *   - GPU ADE-CFS-PML RHS correction & exponential memory integrator
 *   - GPU Philox cuRAND quadrature-point FDT Langevin thermal noise
 *   - GPU Central Difference (-D_L V^{n+1/2}) & mass-scaled Generalized-alpha steppers
 *   - GPU cubic Hermite stage interpolation & submesh vertex field reconstruction
 */

#include "core/cubic_anisotropy_derivatives.hpp"
#include "gpu/cuda/mechanics/cudss_elastic_solver.hpp"
#include "gpu/cuda/mechanics/mechanical_state.hpp"

#include <cuda_runtime.h>
#include <curand_kernel.h>

#include <cmath>
#include <cstdint>

namespace fullmag::fem {

namespace {

constexpr int kBlockSize = 256;
constexpr double kOneThird = 1.0 / 3.0;
constexpr double kPi = 3.14159265358979323846;
constexpr double kMu0Vacuum = 4.0 * kPi * 1.0e-7;
constexpr double kBoltzmannJPerK = 1.380649e-23;

__device__ __forceinline__ double dev_dot3(const double a[3], const double b[3])
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

__device__ __forceinline__ void dev_cross3(const double a[3], const double b[3], double out[3])
{
    out[0] = a[1] * b[2] - a[2] * b[1];
    out[1] = a[2] * b[0] - a[0] * b[2];
    out[2] = a[0] * b[1] - a[1] * b[0];
}

__device__ __forceinline__ void dev_mat3_vec(const double R[9], const double v[3], double out[3])
{
    out[0] = R[0] * v[0] + R[1] * v[1] + R[2] * v[2];
    out[1] = R[3] * v[0] + R[4] * v[1] + R[5] * v[2];
    out[2] = R[6] * v[0] + R[7] * v[1] + R[8] * v[2];
}

__device__ __forceinline__ void dev_mat3_t_vec(const double R[9], const double v[3], double out[3])
{
    out[0] = R[0] * v[0] + R[3] * v[1] + R[6] * v[2];
    out[1] = R[1] * v[0] + R[4] * v[1] + R[7] * v[2];
    out[2] = R[2] * v[0] + R[5] * v[1] + R[8] * v[2];
}

__device__ __forceinline__ void dev_atomic_min_double(double *addr, double val)
{
    unsigned long long *addr_ull = reinterpret_cast<unsigned long long *>(addr);
    unsigned long long old = *addr_ull;
    unsigned long long assumed;
    do {
        assumed = old;
        const double cur = __longlong_as_double(assumed);
        if (!(val < cur)) return;
        old = atomicCAS(addr_ull, assumed, __double_as_longlong(val));
    } while (assumed != old);
}

__device__ __forceinline__ void dev_atomic_max_double(double *addr, double val)
{
    unsigned long long *addr_ull = reinterpret_cast<unsigned long long *>(addr);
    unsigned long long old = *addr_ull;
    unsigned long long assumed;
    do {
        assumed = old;
        const double cur = __longlong_as_double(assumed);
        if (!(val > cur)) return;
        old = atomicCAS(addr_ull, assumed, __double_as_longlong(val));
    } while (assumed != old);
}

struct DevGreenLagrangeEval {
    double F[3][3];
    double J;
    double E_voigt[6];
    double E_ten[6];
    double S_voigt[6];
    double S_mat[3][3];
    double P_row9[9];
    double D_voigt[6][6];
    double psi;
    double max_abs_e;
};

__device__ __forceinline__ bool dev_eval_green_lagrange_point(
    const double gu[3][3],
    const DeviceMelMaterial &mat,
    bool compute_tangent,
    DevGreenLagrangeEval &out)
{
    for (int i = 0; i < 3; ++i) {
        for (int J = 0; J < 3; ++J) {
            const double h = gu[i][J];
            if (!isfinite(h)) {
                out.J = 0.0;
                return false;
            }
            out.F[i][J] = ((i == J) ? 1.0 : 0.0) + h;
        }
    }
    const double J =
        out.F[0][0] * (out.F[1][1] * out.F[2][2] - out.F[1][2] * out.F[2][1]) -
        out.F[0][1] * (out.F[1][0] * out.F[2][2] - out.F[1][2] * out.F[2][0]) +
        out.F[0][2] * (out.F[1][0] * out.F[2][1] - out.F[1][1] * out.F[2][0]);
    out.J = J;
    if (!isfinite(J) || !(J > 0.0)) {
        return false;
    }

    double E[3][3];
    double max_e = 0.0;
    for (int I = 0; I < 3; ++I) {
        for (int K = I; K < 3; ++K) {
            const double hth = gu[0][I] * gu[0][K] + gu[1][I] * gu[1][K] + gu[2][I] * gu[2][K];
            const double eik = 0.5 * (gu[I][K] + gu[K][I] + hth);
            E[I][K] = eik;
            E[K][I] = eik;
            const double ae = fabs(eik);
            if (ae > max_e) max_e = ae;
        }
    }
    out.max_abs_e = max_e;
    out.E_ten[0] = E[0][0]; out.E_ten[1] = E[1][1]; out.E_ten[2] = E[2][2];
    out.E_ten[3] = E[1][2]; out.E_ten[4] = E[0][2]; out.E_ten[5] = E[0][1];
    out.E_voigt[0] = E[0][0]; out.E_voigt[1] = E[1][1]; out.E_voigt[2] = E[2][2];
    out.E_voigt[3] = 2.0 * E[1][2]; out.E_voigt[4] = 2.0 * E[0][2]; out.E_voigt[5] = 2.0 * E[0][1];

    if (mat.constitutive_model == FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN) {
        double C[3][3];
        for (int I = 0; I < 3; ++I) {
            for (int K = 0; K < 3; ++K) {
                C[I][K] = ((I == K) ? 1.0 : 0.0) + 2.0 * E[I][K];
            }
        }
        const double tr_e = E[0][0] + E[1][1] + E[2][2];
        const double cof2_e =
            (E[0][0] * E[1][1] - E[0][1] * E[1][0]) +
            (E[0][0] * E[2][2] - E[0][2] * E[2][0]) +
            (E[1][1] * E[2][2] - E[1][2] * E[2][1]);
        const double det_e =
            E[0][0] * (E[1][1] * E[2][2] - E[1][2] * E[2][1]) -
            E[0][1] * (E[1][0] * E[2][2] - E[1][2] * E[2][0]) +
            E[0][2] * (E[1][0] * E[2][1] - E[1][1] * E[2][0]);
        const double d_c = 2.0 * tr_e + 4.0 * cof2_e + 8.0 * det_e;
        const double det_c = 1.0 + d_c;
        if (!isfinite(det_c) || !(det_c > 0.0)) return false;
        const double ln_j = 0.5 * log1p(d_c);
        const double inv_det_c = 1.0 / det_c;

        double Cinv[3][3];
        Cinv[0][0] = (C[1][1] * C[2][2] - C[1][2] * C[2][1]) * inv_det_c;
        Cinv[1][1] = (C[0][0] * C[2][2] - C[0][2] * C[2][0]) * inv_det_c;
        Cinv[2][2] = (C[0][0] * C[1][1] - C[0][1] * C[1][0]) * inv_det_c;
        Cinv[0][1] = Cinv[1][0] = (C[0][2] * C[2][1] - C[0][1] * C[2][2]) * inv_det_c;
        Cinv[0][2] = Cinv[2][0] = (C[0][1] * C[1][2] - C[0][2] * C[1][1]) * inv_det_c;
        Cinv[1][2] = Cinv[2][1] = (C[0][2] * C[1][0] - C[0][0] * C[1][2]) * inv_det_c;

        const double mu = mat.mu_eff;
        const double lam = mat.lambda_eff;
        for (int I = 0; I < 3; ++I) {
            for (int K = I; K < 3; ++K) {
                const double cinv_e = Cinv[I][0] * E[0][K] + Cinv[I][1] * E[1][K] + Cinv[I][2] * E[2][K];
                const double e_cinv = E[I][0] * Cinv[0][K] + E[I][1] * Cinv[1][K] + E[I][2] * Cinv[2][K];
                const double sik = mu * (cinv_e + e_cinv) + lam * ln_j * Cinv[I][K];
                out.S_mat[I][K] = sik;
                out.S_mat[K][I] = sik;
            }
        }
        out.S_voigt[0] = out.S_mat[0][0]; out.S_voigt[1] = out.S_mat[1][1]; out.S_voigt[2] = out.S_mat[2][2];
        out.S_voigt[3] = out.S_mat[1][2]; out.S_voigt[4] = out.S_mat[0][2]; out.S_voigt[5] = out.S_mat[0][1];
        out.psi = mu * (tr_e - ln_j) + 0.5 * lam * ln_j * ln_j;
        if (out.psi < 0.0 && out.psi > -1.0e-12 * (mu + fabs(lam) + 1.0)) {
            out.psi = 0.0;
        }
        if (compute_tangent) {
            const int pI[6] = {0, 1, 2, 1, 0, 0};
            const int pJ[6] = {0, 1, 2, 2, 2, 1};
            const double coeff2 = mu - lam * ln_j;
            for (int a = 0; a < 6; ++a) {
                const int Ia = pI[a], Ja = pJ[a];
                for (int b = a; b < 6; ++b) {
                    const int Ib = pI[b], Jb = pJ[b];
                    const double d_ab =
                        lam * Cinv[Ia][Ja] * Cinv[Ib][Jb] +
                        coeff2 * (Cinv[Ia][Ib] * Cinv[Ja][Jb] + Cinv[Ia][Jb] * Cinv[Ja][Ib]);
                    out.D_voigt[a][b] = d_ab;
                    out.D_voigt[b][a] = d_ab;
                }
            }
        }
    } else {
        for (int a = 0; a < 6; ++a) out.S_voigt[a] = 0.0;
        int upper = 0;
        for (int a = 0; a < 6; ++a) {
            for (int b = a; b < 6; ++b, ++upper) {
                const double cab = mat.C21[upper];
                out.S_voigt[a] += cab * out.E_voigt[b];
                if (a != b) out.S_voigt[b] += cab * out.E_voigt[a];
                if (compute_tangent) {
                    out.D_voigt[a][b] = cab;
                    out.D_voigt[b][a] = cab;
                }
            }
        }
        out.S_mat[0][0] = out.S_voigt[0]; out.S_mat[0][1] = out.S_voigt[5]; out.S_mat[0][2] = out.S_voigt[4];
        out.S_mat[1][0] = out.S_voigt[5]; out.S_mat[1][1] = out.S_voigt[1]; out.S_mat[1][2] = out.S_voigt[3];
        out.S_mat[2][0] = out.S_voigt[4]; out.S_mat[2][1] = out.S_voigt[3]; out.S_mat[2][2] = out.S_voigt[2];
        double psi2 = 0.0;
        for (int a = 0; a < 6; ++a) psi2 += out.E_voigt[a] * out.S_voigt[a];
        out.psi = 0.5 * psi2;
    }

    for (int i = 0; i < 3; ++i) {
        for (int K = 0; K < 3; ++K) {
            out.P_row9[3 * i + K] =
                out.F[i][0] * out.S_mat[0][K] +
                out.F[i][1] * out.S_mat[1][K] +
                out.F[i][2] * out.S_mat[2][K];
        }
    }
    return isfinite(out.psi);
}

__device__ __forceinline__ void dev_bond_m_sigma(const double r[9], double M[6][6])
{
    for (int i = 0; i < 3; ++i) {
        const double r0 = r[i * 3 + 0];
        const double r1 = r[i * 3 + 1];
        const double r2 = r[i * 3 + 2];
        M[i][0] = r0 * r0;
        M[i][1] = r1 * r1;
        M[i][2] = r2 * r2;
        M[i][3] = 2.0 * r1 * r2;
        M[i][4] = 2.0 * r0 * r2;
        M[i][5] = 2.0 * r0 * r1;
    }
    const int sp[3][2] = {{1, 2}, {0, 2}, {0, 1}};
    for (int s = 0; s < 3; ++s) {
        const int a = sp[s][0];
        const int b = sp[s][1];
        const double ra0 = r[a * 3 + 0], ra1 = r[a * 3 + 1], ra2 = r[a * 3 + 2];
        const double rb0 = r[b * 3 + 0], rb1 = r[b * 3 + 1], rb2 = r[b * 3 + 2];
        M[3 + s][0] = ra0 * rb0;
        M[3 + s][1] = ra1 * rb1;
        M[3 + s][2] = ra2 * rb2;
        M[3 + s][3] = ra1 * rb2 + ra2 * rb1;
        M[3 + s][4] = ra0 * rb2 + ra2 * rb0;
        M[3 + s][5] = ra0 * rb1 + ra1 * rb0;
    }
}

__device__ __forceinline__ void dev_eval_sym_mel_stress_lab(
    const DeviceMelMaterial &mat,
    const double m_lab[3],
    double out_sig_v[6])
{
    for (int i = 0; i < 6; ++i) out_sig_v[i] = 0.0;
    if (mat.mel_kind == 0u) return;

    double mc[3];
    dev_mat3_t_vec(mat.R_cryst_to_lab, m_lab, mc);
    double sc[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    if (mat.mel_kind == 1u || mat.mel_kind == 2u) {
        const double b1 = mat.b1;
        const double b2 = (mat.mel_kind == 2u) ? mat.b1 : mat.b2;
        sc[0] = b1 * (mc[0] * mc[0] - kOneThird);
        sc[1] = b1 * (mc[1] * mc[1] - kOneThird);
        sc[2] = b1 * (mc[2] * mc[2] - kOneThird);
        sc[3] = b2 * (mc[1] * mc[2]);
        sc[4] = b2 * (mc[0] * mc[2]);
        sc[5] = b2 * (mc[0] * mc[1]);
    } else if (mat.mel_kind == 3u) {
        const double m3d = mc[2] * mc[2] - kOneThird;
        sc[0] = mat.b1 * (mc[0] * mc[0] - kOneThird) + mat.b2 * m3d;
        sc[1] = mat.b1 * (mc[1] * mc[1] - kOneThird) + mat.b2 * m3d;
        sc[2] = mat.b3 * m3d;
        sc[3] = mat.b4 * (mc[1] * mc[2]);
        sc[4] = mat.b4 * (mc[0] * mc[2]);
        sc[5] = mat.b1 * (mc[0] * mc[1]);
    }
    double M[6][6];
    dev_bond_m_sigma(mat.R_cryst_to_lab, M);
    for (int i = 0; i < 6; ++i) {
        double s = 0.0;
        for (int j = 0; j < 6; ++j) s += M[i][j] * sc[j];
        out_sig_v[i] = s;
    }
}

__device__ __forceinline__ void dev_eval_sym_mel_energy_and_neg_dm(
    const DeviceMelMaterial &mat,
    const double m_lab[3],
    const double eps_v_lab[6],
    double &out_energy,
    double out_neg_de_dm[3])
{
    out_energy = 0.0;
    out_neg_de_dm[0] = out_neg_de_dm[1] = out_neg_de_dm[2] = 0.0;
    if (mat.mel_kind == 0u) return;

    double M[6][6];
    dev_bond_m_sigma(mat.R_cryst_to_lab, M);
    double ec[6];
    for (int i = 0; i < 6; ++i) {
        double s = 0.0;
        for (int j = 0; j < 6; ++j) s += M[j][i] * eps_v_lab[j];
        ec[i] = s;
    }
    double mc[3];
    dev_mat3_t_vec(mat.R_cryst_to_lab, m_lab, mc);

    double de_dmc[3] = {0.0, 0.0, 0.0};
    if (mat.mel_kind == 1u || mat.mel_kind == 2u) {
        const double b1 = mat.b1;
        const double b2 = (mat.mel_kind == 2u) ? mat.b1 : mat.b2;
        out_energy =
            b1 * ((mc[0] * mc[0] - kOneThird) * ec[0] +
                  (mc[1] * mc[1] - kOneThird) * ec[1] +
                  (mc[2] * mc[2] - kOneThird) * ec[2]) +
            b2 * (mc[1] * mc[2] * ec[3] + mc[0] * mc[2] * ec[4] + mc[0] * mc[1] * ec[5]);
        de_dmc[0] = 2.0 * b1 * mc[0] * ec[0] + b2 * (mc[2] * ec[4] + mc[1] * ec[5]);
        de_dmc[1] = 2.0 * b1 * mc[1] * ec[1] + b2 * (mc[2] * ec[3] + mc[0] * ec[5]);
        de_dmc[2] = 2.0 * b1 * mc[2] * ec[2] + b2 * (mc[1] * ec[3] + mc[0] * ec[4]);
    } else if (mat.mel_kind == 3u) {
        const double m3d = mc[2] * mc[2] - kOneThird;
        out_energy =
            mat.b1 * ((mc[0] * mc[0] - kOneThird) * ec[0] +
                      (mc[1] * mc[1] - kOneThird) * ec[1] +
                      mc[0] * mc[1] * ec[5]) +
            mat.b2 * (ec[0] + ec[1]) * m3d +
            mat.b3 * ec[2] * m3d +
            mat.b4 * (mc[1] * mc[2] * ec[3] + mc[0] * mc[2] * ec[4]);
        de_dmc[0] = 2.0 * mat.b1 * mc[0] * ec[0] + mat.b1 * mc[1] * ec[5] + mat.b4 * mc[2] * ec[4];
        de_dmc[1] = 2.0 * mat.b1 * mc[1] * ec[1] + mat.b1 * mc[0] * ec[5] + mat.b4 * mc[2] * ec[3];
        de_dmc[2] = 2.0 * mat.b2 * mc[2] * (ec[0] + ec[1]) + 2.0 * mat.b3 * mc[2] * ec[2] +
                    mat.b4 * (mc[1] * ec[3] + mc[0] * ec[4]);
    }
    double de_dml[3];
    dev_mat3_vec(mat.R_cryst_to_lab, de_dmc, de_dml);
    out_neg_de_dm[0] = -de_dml[0];
    out_neg_de_dm[1] = -de_dml[1];
    out_neg_de_dm[2] = -de_dml[2];
}

__device__ __forceinline__ void dev_eval_anisotropy_derivs(
    const DeviceMelMaterial &mat,
    const DeviceMelAnisotropy &ani,
    const double m_lab[3],
    double g[3],
    double H[3][3])
{
    g[0] = g[1] = g[2] = 0.0;
    for (int i = 0; i < 3; ++i) for (int j = 0; j < 3; ++j) H[i][j] = 0.0;

    if (ani.ku1 != 0.0 || ani.ku2 != 0.0) {
        const double s = dev_dot3(m_lab, ani.axis);
        const double de_ds = -2.0 * ani.ku1 * s - 4.0 * ani.ku2 * s * s * s;
        const double d2e_ds2 = -2.0 * ani.ku1 - 12.0 * ani.ku2 * s * s;
        for (int i = 0; i < 3; ++i) {
            g[i] += de_ds * ani.axis[i];
            for (int j = 0; j < 3; ++j) {
                H[i][j] += d2e_ds2 * ani.axis[i] * ani.axis[j];
            }
        }
    }
    if (ani.kc1 != 0.0 || ani.kc2 != 0.0 || ani.kc3 != 0.0) {
        const double *axes = mat.R_cubic_to_lab;
        double mc[3], gl[3];
        dev_mat3_t_vec(axes, m_lab, mc);
        const auto cubic = cubic_crystal_derivatives(mc, ani.kc1, ani.kc2, ani.kc3);
        dev_mat3_vec(axes, cubic.gradient, gl);
        for (int i = 0; i < 3; ++i) {
            g[i] += gl[i];
            for (int a = 0; a < 3; ++a) {
                for (int j = 0; j < 3; ++j) {
                    for (int b = 0; b < 3; ++b) {
                        H[i][j] += axes[3 * i + a] * cubic.hessian[a][b] * axes[3 * j + b];
                    }
                }
            }
        }
    }
}

__device__ __forceinline__ void dev_eval_melcher_rot(
    const DeviceMelMaterial &mat,
    const DeviceMelAnisotropy &ani,
    const double m_lab[3],
    const double theta[3],
    double &out_energy,
    double out_sigma_rot_3x3[9],
    double out_neg_de_dm[3],
    double out_krot_theta[3][3])
{
    out_energy = 0.0;
    for (int i = 0; i < 9; ++i) out_sigma_rot_3x3[i] = 0.0;
    out_neg_de_dm[0] = out_neg_de_dm[1] = out_neg_de_dm[2] = 0.0;
    for (int i = 0; i < 3; ++i) for (int j = 0; j < 3; ++j) out_krot_theta[i][j] = 0.0;

    if (mat.include_rotation == 0u || (ani.ku1 == 0.0 && ani.ku2 == 0.0 &&
        ani.kc1 == 0.0 && ani.kc2 == 0.0 && ani.kc3 == 0.0)) {
        return;
    }
    double g[3], H[3][3];
    dev_eval_anisotropy_derivs(mat, ani, m_lab, g, H);
    const double g_dot_m = dev_dot3(g, m_lab);

    const double e[3][3] = {{1, 0, 0}, {0, 1, 0}, {0, 0, 1}};
    double cols[3][3];
    for (int a = 0; a < 3; ++a) dev_cross3(e[a], m_lab, cols[a]);
    for (int a = 0; a < 3; ++a) {
        double h_col[3];
        for (int i = 0; i < 3; ++i) {
            h_col[i] = H[i][0] * cols[a][0] + H[i][1] * cols[a][1] + H[i][2] * cols[a][2];
        }
        for (int b = 0; b < 3; ++b) {
            const double ta = 0.5 * (g[a] * m_lab[b] + g[b] * m_lab[a]) - ((a == b) ? g_dot_m : 0.0);
            const double tb = dev_dot3(cols[b], h_col);
            out_krot_theta[a][b] = ta + tb;
        }
    }
    for (int a = 0; a < 3; ++a) {
        for (int b = a + 1; b < 3; ++b) {
            const double sym = 0.5 * (out_krot_theta[a][b] + out_krot_theta[b][a]);
            out_krot_theta[a][b] = out_krot_theta[b][a] = sym;
        }
    }

    double k_theta[3];
    for (int i = 0; i < 3; ++i) {
        k_theta[i] = out_krot_theta[i][0] * theta[0] + out_krot_theta[i][1] * theta[1] + out_krot_theta[i][2] * theta[2];
    }
    double g_cross_m[3];
    dev_cross3(g, m_lab, g_cross_m);
    const double tau[3] = {g_cross_m[0] + k_theta[0], g_cross_m[1] + k_theta[1], g_cross_m[2] + k_theta[2]};
    out_energy = dev_dot3(g_cross_m, theta) + 0.5 * dev_dot3(theta, k_theta);

    // sigma_rot_ij = -0.5 * eps_ijk * tau_k
    out_sigma_rot_3x3[0] = 0.0;              out_sigma_rot_3x3[1] = -0.5 * tau[2]; out_sigma_rot_3x3[2] = +0.5 * tau[1];
    out_sigma_rot_3x3[3] = +0.5 * tau[2];    out_sigma_rot_3x3[4] = 0.0;           out_sigma_rot_3x3[5] = -0.5 * tau[0];
    out_sigma_rot_3x3[6] = -0.5 * tau[1];    out_sigma_rot_3x3[7] = +0.5 * tau[0]; out_sigma_rot_3x3[8] = 0.0;

    // Exact analytical -d(e_rot)/dm
    double d1m[3], t_x_m[3], d2m[3], h_d1m[3], h_d2m[3], t_x_g[3], t_x_t_x_g[3], t_x_hd1m[3];
    dev_cross3(m_lab, theta, d1m);
    dev_cross3(theta, m_lab, t_x_m);
    dev_cross3(theta, t_x_m, d2m);
    for (int i = 0; i < 3; ++i) {
        h_d1m[i] = H[i][0] * d1m[0] + H[i][1] * d1m[1] + H[i][2] * d1m[2];
        h_d2m[i] = H[i][0] * d2m[0] + H[i][1] * d2m[1] + H[i][2] * d2m[2];
    }
    dev_cross3(theta, g, t_x_g);
    dev_cross3(theta, t_x_g, t_x_t_x_g);
    dev_cross3(theta, h_d1m, t_x_hd1m);

    double d3[3] = {0.0, 0.0, 0.0};
    if (ani.ku2 != 0.0) {
        const double s = dev_dot3(m_lab, ani.axis);
        const double ve = dev_dot3(d1m, ani.axis);
        const double c = -12.0 * ani.ku2 * s * ve * ve;
        for (int p = 0; p < 3; ++p) d3[p] += c * ani.axis[p];
    }
    if (ani.kc1 != 0.0 || ani.kc2 != 0.0 || ani.kc3 != 0.0) {
        double mc[3], vc[3], gl3[3];
        dev_mat3_t_vec(mat.R_cubic_to_lab, m_lab, mc);
        dev_mat3_t_vec(mat.R_cubic_to_lab, d1m, vc);
        const auto cubic = cubic_crystal_derivatives(mc, ani.kc1, ani.kc2, ani.kc3, vc);
        dev_mat3_vec(mat.R_cubic_to_lab, cubic.half_third_vv, gl3);
        for (int p = 0; p < 3; ++p) d3[p] += gl3[p];
    }
    for (int p = 0; p < 3; ++p) {
        out_neg_de_dm[p] = -(h_d1m[p] + t_x_g[p] + 0.5 * h_d2m[p] + 0.5 * t_x_t_x_g[p] + t_x_hd1m[p] + d3[p]);
    }
}

__device__ __forceinline__ void dev_eval_shape_rotation(
    double ms_local,
    const double n0[3],
    const double m_lab[3],
    const double gu[3][3],
    double &out_energy,
    double out_neg_dm[3],
    double out_sigma_sym6[6],
    double out_sigma_rot_yz_xz_xy[3],
    double out_k_ss[3][3])
{
    out_energy = 0.0;
    out_neg_dm[0] = out_neg_dm[1] = out_neg_dm[2] = 0.0;
    for (int i = 0; i < 6; ++i) out_sigma_sym6[i] = 0.0;
    out_sigma_rot_yz_xz_xy[0] = out_sigma_rot_yz_xz_xy[1] = out_sigma_rot_yz_xz_xy[2] = 0.0;
    for (int i = 0; i < 3; ++i) for (int j = 0; j < 3; ++j) out_k_ss[i][j] = 0.0;
    if (!(ms_local > 0.0)) return;

    const double e_d = kMu0Vacuum * ms_local * ms_local;
    const double g_n[3] = {
        gu[0][0] * n0[0] + gu[1][0] * n0[1] + gu[2][0] * n0[2],
        gu[0][1] * n0[0] + gu[1][1] * n0[1] + gu[2][1] * n0[2],
        gu[0][2] * n0[0] + gu[1][2] * n0[1] + gu[2][2] * n0[2],
    };
    const double gn_dot_n0 = dev_dot3(g_n, n0);
    const double s[3] = {
        -(g_n[0] - gn_dot_n0 * n0[0]),
        -(g_n[1] - gn_dot_n0 * n0[1]),
        -(g_n[2] - gn_dot_n0 * n0[2]),
    };

    const double m_n = dev_dot3(m_lab, n0);
    const double m_perp[3] = {
        m_lab[0] - m_n * n0[0],
        m_lab[1] - m_n * n0[1],
        m_lab[2] - m_n * n0[2],
    };
    const double m_s = dev_dot3(m_lab, s);
    const double s2 = dev_dot3(s, s);
    const double mn2 = m_n * m_n;

    out_energy = e_d * (m_n * m_s + 0.5 * (m_s * m_s - mn2 * s2));
    const double c_n0 = m_s - m_n * s2;
    const double c_s = m_n + m_s;
    for (int i = 0; i < 3; ++i) {
        out_neg_dm[i] = -e_d * (c_n0 * n0[i] + c_s * s[i]);
    }
    const double p_shape[3] = {
        e_d * (c_s * m_perp[0] - mn2 * s[0]),
        e_d * (c_s * m_perp[1] - mn2 * s[1]),
        e_d * (c_s * m_perp[2] - mn2 * s[2]),
    };
    double sig[3][3];
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            sig[i][j] = -n0[i] * p_shape[j];
        }
    }
    out_sigma_sym6[0] = sig[0][0];
    out_sigma_sym6[1] = sig[1][1];
    out_sigma_sym6[2] = sig[2][2];
    out_sigma_sym6[3] = 0.5 * (sig[1][2] + sig[2][1]);
    out_sigma_sym6[4] = 0.5 * (sig[0][2] + sig[2][0]);
    out_sigma_sym6[5] = 0.5 * (sig[0][1] + sig[1][0]);
    out_sigma_rot_yz_xz_xy[0] = 0.5 * (sig[1][2] - sig[2][1]);
    out_sigma_rot_yz_xz_xy[1] = 0.5 * (sig[0][2] - sig[2][0]);
    out_sigma_rot_yz_xz_xy[2] = 0.5 * (sig[0][1] - sig[1][0]);

    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            const double p_perp_ij = ((i == j) ? 1.0 : 0.0) - n0[i] * n0[j];
            out_k_ss[i][j] = e_d * (m_perp[i] * m_perp[j] - mn2 * p_perp_ij);
        }
    }
}

__device__ __forceinline__ double dev_eval_envelope(
    const DeviceAcousticDriveSpec &spec,
    const double *tab_times,
    const double *tab_values,
    double t_s)
{
    switch (spec.env_kind) {
        case 0u: return 1.0;
        case 1u: return spec.env_params[0]; // Constant
        case 2u: // Sinusoidal
            return spec.env_params[0] * sin(2.0 * kPi * spec.env_params[1] * t_s + spec.env_params[2]) +
                   spec.env_params[3];
        case 3u: // Pulse [t_on, t_off]
            return (t_s >= spec.env_params[1] && t_s <= spec.env_params[2]) ? spec.env_params[0] : 0.0;
        case 5u: { // Sinc
            const double x = 2.0 * spec.env_params[2] * (t_s - spec.env_params[1]);
            const double s = (fabs(x) < 1.0e-12) ? 1.0 : (sin(kPi * x) / (kPi * x));
            return spec.env_params[0] * s + spec.env_params[3];
        }
        case 4u: // PiecewiseLinear
        case 6u: { // Tabulated
            if (spec.tab_count <= 0 || tab_times == nullptr || tab_values == nullptr) return 0.0;
            const double *ts = tab_times + spec.tab_offset;
            const double *vs = tab_values + spec.tab_offset;
            const int n = spec.tab_count;
            if (t_s < ts[0]) return (spec.extrap_mode == 1u) ? vs[0] : 0.0;
            if (t_s > ts[n - 1]) return (spec.extrap_mode == 1u) ? vs[n - 1] : 0.0;
            if (t_s == ts[n - 1]) return vs[n - 1];
            // Binary search
            int lo = 0, hi = n - 1;
            while (hi - lo > 1) {
                const int mid = (lo + hi) >> 1;
                if (ts[mid] <= t_s) lo = mid; else hi = mid;
            }
            if (spec.interp_mode == 1u) return vs[lo]; // Previous
            const double dt = ts[hi] - ts[lo];
            const double a = (dt > 0.0) ? ((t_s - ts[lo]) / dt) : 0.0;
            return (1.0 - a) * vs[lo] + a * vs[hi];
        }
        default:
            return 1.0;
    }
}

__device__ __forceinline__ double dev_eval_drive_amplitude(
    const DeviceAcousticDriveSpec &spec,
    const double *tab_times,
    const double *tab_values,
    double t_s)
{
    if (spec.drive_kind == 1u || spec.drive_kind == 3u) {
        double env = dev_eval_envelope(spec, tab_times, tab_values, t_s);
        if (!spec.env_kind && spec.tau_rise_s > 0.0) {
            const double x = (t_s - spec.t0_s) / spec.tau_rise_s;
            env = exp(-0.5 * x * x);
        }
        return env * cos(2.0 * kPi * spec.freq_hz * t_s + spec.phase_rad);
    }
    if (spec.drive_kind == 2u) {
        if (spec.env_kind) return dev_eval_envelope(spec, tab_times, tab_values, t_s);
        const double dt = t_s - spec.t0_s;
        if (spec.tau_cool_s > 0.0) {
            if (dt <= 0.0) return 0.0;
            return -expm1(-dt / fmax(spec.tau_rise_s, 1.0e-30)) * exp(-dt / spec.tau_cool_s);
        }
        if (spec.tau_rise_s > 0.0) return 0.5 * erfc(-dt / (sqrt(2.0) * spec.tau_rise_s));
        return dt >= 0.0 ? 1.0 : 0.0;
    }
    return 1.0;
}

// ─────────────────────────────────────────────────────────────────────────────
// 1. CSR Assembly, Dirichlet Masking & Sync-Free PCG Kernels
// ─────────────────────────────────────────────────────────────────────────────

// Add the assembled damping and optional rotational stiffness to a PA result.
__global__ void add_constrained_damping_and_rotation(int n, const int *offsets, const int *columns,
    const double *damping, const double *rotation, double damping_factor, double rotation_factor,
    const uint8_t *essential, const double *input, double *output)
{
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= n || essential[row]) return;
    double contribution = 0.0;
    for (int j = offsets[row]; j < offsets[row+1]; ++j) {
        const int column = columns[j];
        if (essential[column]) continue;
        const double value = (damping_factor != 0.0 ? damping_factor * damping[j] : 0.0)
            + (rotation_factor != 0.0 ? rotation_factor * rotation[j] : 0.0);
        contribution += value * input[column];
    }
    output[row] += contribution;
}

__global__ void assemble_effective_csr_kernel(
    int nnz,
    const double *__restrict__ M,
    const double *__restrict__ D,
    const double *__restrict__ K,
    const double *__restrict__ Krot,
    double cM,
    double cD,
    double cK,
    bool use_krot,
    double *__restrict__ Ktilde)
{
    const int k = blockIdx.x * blockDim.x + threadIdx.x;
    if (k < nnz) {
        double v = cM * M[k] + cD * D[k] + cK * K[k];
        if (use_krot && Krot != nullptr) {
            v += cK * Krot[k];
        }
        Ktilde[k] = v;
    }
}

__global__ void physical_residual_kernel(int n, const int *offsets, const int *columns,
    const double *M, const double *D, const double *K, const double *Krot, const uint8_t *essential,
    const double *b, const double *x, double cM, double cD, double cK, double *rhs, double *residual)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) return;
    if (essential[i]) { rhs[i] = residual[i] = 0.0; return; }
    double ax = 0.0;
    for (int p = offsets[i]; p < offsets[i+1]; ++p) {
        const double a = cM*M[p] + cD*D[p] + cK*(K[p] + (Krot ? Krot[p] : 0.0));
        ax += a*x[columns[p]];
    }
    rhs[i] = b[i];
    residual[i] = b[i] - ax;
}

__global__ void apply_pinned_dirichlet_csr_kernel(
    int n_dofs,
    const int *__restrict__ offsets,
    const int *__restrict__ columns,
    const uint8_t *__restrict__ pinned_mask,
    double diag_val,
    double *__restrict__ val)
{
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= n_dofs) return;
    const bool r_pin = (pinned_mask[row] != 0u);
    const int start = offsets[row];
    const int end = offsets[row + 1];
    for (int p = start; p < end; ++p) {
        const int col = columns[p];
        if (r_pin || pinned_mask[col] != 0u) {
            val[p] = (row == col) ? diag_val : 0.0;
        }
    }
}

__global__ void mask_pinned_rhs_kernel(
    int n_dofs,
    const uint8_t *__restrict__ pinned_mask,
    const double *__restrict__ b_in,
    double *__restrict__ b_out)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n_dofs) {
        b_out[i] = (pinned_mask[i] != 0u) ? 0.0 : b_in[i];
    }
}

__global__ void pcg_init_check_kernel(
    const double *__restrict__ d_bnorm2,
    const double *__restrict__ d_rnorm2,
    double rel_tol,
    double abs_tol,
    double *__restrict__ d_tol2,
    double *__restrict__ d_final_rnorm2,
    int *__restrict__ d_pcg_status,
    double *__restrict__ d_res_history)
{
    if (threadIdx.x == 0 && blockIdx.x == 0) {
        const double bnorm = sqrt(fmax(*d_bnorm2, 0.0));
        const double tol = rel_tol * bnorm + abs_tol;
        const double tol2 = tol * tol;
        *d_tol2 = tol2;
        const double r0_2 = fmax(*d_rnorm2, 0.0);
        *d_final_rnorm2 = r0_2;
        const int conv = (r0_2 <= tol2) ? 1 : 0;
        d_pcg_status[0] = conv;
        d_pcg_status[1] = 0;
        if (d_res_history != nullptr) {
            const double r0 = sqrt(r0_2);
            d_res_history[0] = (bnorm > 0.0) ? (r0 / bnorm) : r0;
        }
    }
}

__global__ void pcg_alpha_update_kernel(
    int n_dofs,
    const int *__restrict__ d_pcg_status,
    const double *__restrict__ d_rz,
    const double *__restrict__ d_pAp,
    const double *__restrict__ d_p,
    const double *__restrict__ d_q,
    double *__restrict__ d_x,
    double *__restrict__ d_r_rec)
{
    if (d_pcg_status[0] != 0) return;
    const double pAp = *d_pAp;
    if (!(pAp > 0.0)) return;
    const double alpha = (*d_rz) / pAp;
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n_dofs) {
        d_x[i] += alpha * d_p[i];
        d_r_rec[i] -= alpha * d_q[i];
    }
}

__global__ void pcg_subtract_residual_kernel(
    int n_dofs,
    const double *__restrict__ d_b,
    const double *__restrict__ d_Ax,
    double *__restrict__ d_r_true)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n_dofs) {
        d_r_true[i] = d_b[i] - d_Ax[i];
    }
}

__global__ void pcg_check_convergence_kernel(
    int iter,
    int max_hist,
    const double *__restrict__ d_true_rnorm2,
    const double *__restrict__ d_bnorm2,
    const double *__restrict__ d_tol2,
    double *__restrict__ d_final_rnorm2,
    int *__restrict__ d_pcg_status,
    double *__restrict__ d_res_history)
{
    if (threadIdx.x == 0 && blockIdx.x == 0) {
        const double rn2 = fmax(*d_true_rnorm2, 0.0);
        const double bnorm = sqrt(fmax(*d_bnorm2, 0.0));
        if (d_res_history != nullptr && iter >= 0 && iter <= max_hist) {
            const double rn = sqrt(rn2);
            d_res_history[iter] = (bnorm > 0.0) ? (rn / bnorm) : rn;
        }
        if (d_pcg_status[0] == 0) {
            *d_final_rnorm2 = rn2;
            d_pcg_status[1] = iter;
            if (rn2 <= (*d_tol2)) {
                d_pcg_status[0] = 1;
            }
        }
    }
}

__global__ void pcg_beta_update_kernel(
    int n_dofs,
    const int *__restrict__ d_pcg_status,
    const double *__restrict__ d_rz_new,
    double *__restrict__ d_rz,
    const double *__restrict__ d_z,
    double *__restrict__ d_p)
{
    if (d_pcg_status[0] != 0) return;
    const double rz_old = *d_rz;
    const double rz_new = *d_rz_new;
    const double beta = (fabs(rz_old) > 1.0e-300) ? (rz_new / rz_old) : 0.0;
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n_dofs) {
        d_p[i] = d_z[i] + beta * d_p[i];
    }
    if (i == 0) {
        // Wait: all threads in grid read *d_rz simultaneously; updating d_rz in a tiny 1-thread
        // post-kernel prevents any inter-block data race!
    }
}

__global__ void pcg_commit_rz_kernel(
    const int *__restrict__ d_pcg_status,
    const double *__restrict__ d_rz_new,
    double *__restrict__ d_rz)
{
    if (threadIdx.x == 0 && blockIdx.x == 0 && d_pcg_status[0] == 0) {
        *d_rz = *d_rz_new;
    }
}

__global__ void rbm_project_kernel(
    int n_dofs,
    int num_rbm,
    const double *__restrict__ d_rbm_basis,
    const double *__restrict__ d_coeffs,
    double *__restrict__ d_x)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_dofs) return;
    double corr = 0.0;
    for (int k = 0; k < num_rbm; ++k) {
        corr += d_rbm_basis[k * n_dofs + i] * d_coeffs[k];
    }
    d_x[i] -= corr;
}

// ─────────────────────────────────────────────────────────────────────────────
// 2. Element quadrature for the variational force, field and mechanical projections.
// ─────────────────────────────────────────────────────────────────────────────

__device__ __forceinline__ DeviceMelAnisotropy quadrature_anisotropy(
    const MelQuadratureView &grid, int q, const DeviceMelMaterial &mat)
{
    if (grid.d_q_anisotropy) return grid.d_q_anisotropy[q];
    return {mat.ku1, mat.ku2, mat.kc1, mat.kc2, mat.kc3, {mat.easy_axis[0], mat.easy_axis[1], mat.easy_axis[2]}};
}

__device__ __forceinline__ void interpolate_m(const MelQuadratureView &grid, int e, int q,
    const double *mx, const double *my, const double *mz, double m[3])
{
    const int v0 = grid.d_elem_vert_offsets[e];
    const double *psi = grid.d_m_shape + grid.d_q_shape_offsets[q];
    for (int v = v0; v < grid.d_elem_vert_offsets[e + 1]; ++v) {
        const int pv = grid.d_parent_vertices[v];
        const double sa = psi[v - v0];
        m[0] += sa * mx[pv];
        m[1] += sa * my[pv];
        m[2] += sa * mz[pv];
    }
}

__device__ __forceinline__ double interpolate_node_scalar(
    const MelQuadratureView &grid, int e, int q, const double *d_node_field, double fallback)
{
    if (d_node_field == nullptr) return fallback;
    const int v0 = grid.d_elem_vert_offsets[e];
    const double *psi = grid.d_m_shape + grid.d_q_shape_offsets[q];
    double val = 0.0;
    for (int v = v0; v < grid.d_elem_vert_offsets[e + 1]; ++v) {
        val += psi[v - v0] * d_node_field[grid.d_parent_vertices[v]];
    }
    return val;
}

__global__ void quadrature_force_kernel(MelQuadratureView grid,
    const double *mx, const double *my, const double *mz, double *force)
{
    const int q = blockIdx.x * blockDim.x + threadIdx.x;
    if (q >= grid.n_rows) return;
    const int e = grid.d_q_elem[q];
    if (!grid.d_coupled[e] || (grid.d_elem_coupling_end && q >= grid.d_elem_coupling_end[e])) return;
    const auto &mat = grid.d_materials[grid.d_elem_mat[e]];
    double m[3]{}, sig[6];
    interpolate_m(grid, e, q, mx, my, mz, m);
    dev_eval_sym_mel_stress_lab(mat, m, sig);
    double tau[3]{};
    if (mat.include_rotation) {
        const auto ani = quadrature_anisotropy(grid, q, mat);
        double g[3], h[3][3];
        dev_eval_anisotropy_derivs(mat, ani, m, g, h);
        dev_cross3(g, m, tau);
    }

    // Only the first-order rotational stress is an applied force. Its derivative
    // with respect to displacement is assembled separately into K_rot.
    const double sx = 0.5 * tau[0], sy = 0.5 * tau[1], sz = 0.5 * tau[2];
    double stress[3][3] = {
        {sig[0], sig[5] - sz, sig[4] + sy},
        {sig[5] + sz, sig[1], sig[3] - sx},
        {sig[4] - sy, sig[3] + sx, sig[2]},
    };
    if (mat.include_shape_rotation != 0u) {
        const double ms_q = interpolate_node_scalar(grid, e, q, grid.d_ms_node, mat.ms);
        if (ms_q > 0.0) {
            const double *n0 = mat.shape_normal;
            const double e_d = kMu0Vacuum * ms_q * ms_q;
            const double m_n = dev_dot3(m, n0);
            const double p1[3] = {
                e_d * m_n * (m[0] - m_n * n0[0]),
                e_d * m_n * (m[1] - m_n * n0[1]),
                e_d * m_n * (m[2] - m_n * n0[2]),
            };
            for (int i = 0; i < 3; ++i) {
                for (int j = 0; j < 3; ++j) {
                    stress[i][j] -= n0[i] * p1[j];
                }
            }
        }
    }
    const int j0 = grid.d_elem_dof_offsets[e];
    const double *grads = grid.d_grad_xyz + size_t(3) * grid.d_q_grad_offsets[q];
    for (int j = j0; j < grid.d_elem_dof_offsets[e + 1]; ++j) {
        const double *grad = grads + 3 * (j - j0);
        const int dof = 3 * grid.d_scalar_dofs[j];
        for (int c = 0; c < 3; ++c) {
            atomicAdd(force + dof + c, -grid.d_q_weight[q] * dev_dot3(stress[c], grad));
        }
    }
}

template<bool project_maps>
__global__ void quadrature_response_kernel(MelQuadratureView grid,
    const double *mx, const double *my, const double *mz, const double *u, const double *v,
    double *hx, double *hy, double *hz, double *row_energy, MechanicalProjectionView maps,
    const double *d_p,
    const double *d_dm_dt_x, const double *d_dm_dt_y, const double *d_dm_dt_z,
    bool allow_barnett_edh)
{
    const int q = blockIdx.x * blockDim.x + threadIdx.x;
    if (q >= grid.n_rows) return;
    const int e = grid.d_q_elem[q];
    const bool stiffness_row = grid.d_elem_coupling_end && q >= grid.d_elem_coupling_end[e];
    const bool coupled = grid.d_coupled[e] && !stiffness_row;
    const bool project_material = project_maps &&
        (stiffness_row || !grid.d_elem_mean_offset || grid.d_elem_mean_offset[e] < 0);
    if (!project_maps && !coupled) {
        if (row_energy) row_energy[q] = 0.0;
        return;
    }
    const auto &mat = grid.d_materials[grid.d_elem_mat[e]];
    const int j0 = grid.d_elem_dof_offsets[e];
    const int grad0 = grid.d_q_grad_offsets[q];
    const double *grads = grid.d_grad_xyz + size_t(3) * grad0;
    double gu[3][3]{}, gv[3][3]{}, velocity[3]{};
    double mean_div_u = 0.0, mean_div_v = 0.0;
    const double *mean_grad = stiffness_row ? grid.d_mean_grad + 3 * static_cast<size_t>(grid.d_elem_mean_offset[e]) : nullptr;
    for (int j = j0; j < grid.d_elem_dof_offsets[e + 1]; ++j) {
        const int dof = 3 * grid.d_scalar_dofs[j];
        const double *grad = grads + 3 * (j - j0);
        for (int c = 0; c < 3; ++c) {
            for (int k = 0; k < 3; ++k) gu[c][k] += u[dof + c] * grad[k];
            if (project_maps) {
                const double vc = v[dof + c];
                if (stiffness_row) {
                    const double mean = mean_grad[3 * (j - j0) + c];
                    mean_div_u += mean * u[dof + c];
                    mean_div_v += mean * vc;
                } else {
                    velocity[c] += vc * grid.d_u_shape[grad0 + (j - j0)];
                }
                if ((project_material && mat.viscous_stress) || !stiffness_row) {
                    for (int k = 0; k < 3; ++k) gv[c][k] += vc * grad[k];
                }
            }
        }
    }
    double eps[6] = {gu[0][0], gu[1][1], gu[2][2],
        gu[1][2] + gu[2][1], gu[0][2] + gu[2][0], gu[0][1] + gu[1][0]};
    const bool is_gl = (mat.kinematics == FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE);
    DevGreenLagrangeEval gl_eval{};
    bool gl_ok = false;
    if (is_gl) {
        gl_ok = dev_eval_green_lagrange_point(gu, mat, false, gl_eval);
        if (gl_ok) {
            for (int c = 0; c < 6; ++c) eps[c] = gl_eval.E_voigt[c];
        }
    }
    const double theta[3] = {0.5 * (gu[2][1] - gu[1][2]), 0.5 * (gu[0][2] - gu[2][0]),
        0.5 * (gu[1][0] - gu[0][1])};
    const double omega_lat[3] = {
        0.5 * (gv[2][1] - gv[1][2]),
        0.5 * (gv[0][2] - gv[2][0]),
        0.5 * (gv[1][0] - gv[0][1]),
    };

    double energy = 0.0, neg_dm[3]{}, stress[6]{}, srot[9]{}, sigma_edh3[3]{};
    double m_interp[3]{};
    bool have_m_interp = false;
    if (coupled) {
        interpolate_m(grid, e, q, mx, my, mz, m_interp);
        have_m_interp = true;
        dev_eval_sym_mel_energy_and_neg_dm(mat, m_interp, eps, energy, neg_dm);
        if (project_maps) dev_eval_sym_mel_stress_lab(mat, m_interp, stress);
        if (mat.include_rotation) {
            double e_rot, dm_rot[3], krot[3][3];
            const auto ani = quadrature_anisotropy(grid, q, mat);
            dev_eval_melcher_rot(mat, ani, m_interp, theta, e_rot, srot, dm_rot, krot);
            energy += e_rot;
            for (int c = 0; c < 3; ++c) neg_dm[c] += dm_rot[c];
        }
        if (mat.include_shape_rotation != 0u) {
            const double ms_q = interpolate_node_scalar(grid, e, q, grid.d_ms_node, mat.ms);
            double e_shp = 0.0, dm_shp[3]{}, sig_shp6[6]{}, srot_shp3[3]{}, k_ss_dummy[3][3]{};
            dev_eval_shape_rotation(ms_q, mat.shape_normal, m_interp, gu,
                                    e_shp, dm_shp, sig_shp6, srot_shp3, k_ss_dummy);
            energy += e_shp;
            for (int c = 0; c < 3; ++c) neg_dm[c] += dm_shp[c];
            if (project_maps) {
                for (int c = 0; c < 6; ++c) stress[c] += sig_shp6[c];
                srot[5] += srot_shp3[0];
                srot[2] += srot_shp3[1];
                srot[1] += srot_shp3[2];
            }
        }
    }
    if (project_maps && !stiffness_row && allow_barnett_edh &&
        mat.include_barnett != 0u && mat.gamma0 > 0.0 && mx != nullptr) {
        const double ms_q = interpolate_node_scalar(grid, e, q, grid.d_ms_node, mat.ms);
        const double alpha_q = interpolate_node_scalar(grid, e, q, grid.d_alpha_node, mat.alpha);
        if (ms_q > 0.0 && alpha_q > 0.0 && isfinite(alpha_q)) {
            if (!have_m_interp) {
                interpolate_m(grid, e, q, mx, my, mz, m_interp);
                have_m_interp = true;
            }
            double dm_dt[3]{};
            if (d_dm_dt_x != nullptr && d_dm_dt_y != nullptr && d_dm_dt_z != nullptr) {
                interpolate_m(grid, e, q, d_dm_dt_x, d_dm_dt_y, d_dm_dt_z, dm_dt);
            }
            double m_x_dmdt[3], om_x_m[3], m_x_om_x_m[3];
            dev_cross3(m_interp, dm_dt, m_x_dmdt);
            dev_cross3(omega_lat, m_interp, om_x_m);
            dev_cross3(m_interp, om_x_m, m_x_om_x_m);
            const double coeff = (alpha_q * kMu0Vacuum * ms_q) / mat.gamma0;
            const double t0 = coeff * (m_x_dmdt[0] - m_x_om_x_m[0]);
            const double t1 = coeff * (m_x_dmdt[1] - m_x_om_x_m[1]);
            const double t2 = coeff * (m_x_dmdt[2] - m_x_om_x_m[2]);
            // [yz, xz, xy] = [sigma_12, sigma_02, sigma_01] = [+0.5*t0, -0.5*t1, +0.5*t2]
            sigma_edh3[0] = +0.5 * t0;
            sigma_edh3[1] = -0.5 * t1;
            sigma_edh3[2] = +0.5 * t2;
        }
    }
    const double w = grid.d_q_weight[q];
    if (row_energy) row_energy[q] = w * energy;
    double e_el = 0.0;
    double gl_strain_out[6] = {eps[0], eps[1], eps[2], 0.5 * eps[3], 0.5 * eps[4], 0.5 * eps[5]};
    double pk2_out[6]{};
    double pk1_out[9]{};
    if (project_material) {
        double rate[6] = {gv[0][0], gv[1][1], gv[2][2],
            gv[1][2] + gv[2][1], gv[0][2] + gv[2][0], gv[0][1] + gv[1][0]};
        if (stiffness_row) {
            const double du = (mean_div_u - (eps[0] + eps[1] + eps[2])) / 3.0;
            const double dv = (mean_div_v - (rate[0] + rate[1] + rate[2])) / 3.0;
            for (int axis = 0; axis < 3; ++axis) { eps[axis] += du; rate[axis] += dv; }
        }
        if (is_gl && gl_ok) {
            if (mat.viscous_stress) {
                int upper = 0;
                for (int i = 0; i < 6; ++i) {
                    for (int j = i; j < 6; ++j, ++upper) {
                        const double eta = mat.eta21[upper];
                        stress[i] += eta * rate[j];
                        if (i != j) stress[j] += eta * rate[i];
                    }
                }
            }
            for (int i = 0; i < 6; ++i) {
                stress[i] += gl_eval.S_voigt[i];
                gl_strain_out[i] = gl_eval.E_ten[i];
                pk2_out[i] = gl_eval.S_voigt[i];
            }
            for (int i = 0; i < 9; ++i) pk1_out[i] = gl_eval.P_row9[i];
            e_el = gl_eval.psi;
        } else if (mat.use_taylor_hood != 0u && d_p != nullptr) {
            const int v0p = grid.d_elem_vert_offsets[e];
            const double *psip = grid.d_m_shape + grid.d_q_shape_offsets[q];
            double p_q = 0.0;
            for (int a = v0p; a < grid.d_elem_vert_offsets[e + 1]; ++a) {
                p_q += psip[a - v0p] * d_p[grid.d_mech_vertices[a]];
            }
            int upper = 0;
            double sig_red[6]{};
            for (int i = 0; i < 6; ++i) {
                for (int j = i; j < 6; ++j) {
                    if (mat.viscous_stress) {
                        const double eta = mat.eta21[upper];
                        stress[i] += eta * rate[j];
                        if (i != j) stress[j] += eta * rate[i];
                    }
                    const double cij = mat.C_red21[upper++];
                    sig_red[i] += cij * eps[j];
                    if (i != j) sig_red[j] += cij * eps[i];
                }
            }
            for (int i = 0; i < 6; ++i) {
                stress[i] += sig_red[i] - ((i < 3) ? p_q : 0.0);
                e_el += 0.5 * eps[i] * sig_red[i];
                pk2_out[i] = stress[i];
            }
            pk1_out[0] = pk2_out[0]; pk1_out[1] = pk2_out[5]; pk1_out[2] = pk2_out[4];
            pk1_out[3] = pk2_out[5]; pk1_out[4] = pk2_out[1]; pk1_out[5] = pk2_out[3];
            pk1_out[6] = pk2_out[4]; pk1_out[7] = pk2_out[3]; pk1_out[8] = pk2_out[2];
            if (mat.lambda_split > 0.0) {
                e_el += 0.5 * (p_q * p_q) / mat.lambda_split;
            }
        } else {
            int upper = 0;
            double sig_el[6]{};
            for (int i = 0; i < 6; ++i) {
                for (int j = i; j < 6; ++j) {
                    if (mat.viscous_stress) {
                        const double eta = mat.eta21[upper];
                        stress[i] += eta * rate[j];
                        if (i != j) stress[j] += eta * rate[i];
                    }
                    const double cij = mat.C21[upper++];
                    sig_el[i] += cij * eps[j];
                    if (i != j) sig_el[j] += cij * eps[i];
                }
            }
            for (int i = 0; i < 6; ++i) {
                stress[i] += sig_el[i];
                e_el += 0.5 * eps[i] * sig_el[i];
                pk2_out[i] = stress[i];
            }
            pk1_out[0] = pk2_out[0]; pk1_out[1] = pk2_out[5]; pk1_out[2] = pk2_out[4];
            pk1_out[3] = pk2_out[5]; pk1_out[4] = pk2_out[1]; pk1_out[5] = pk2_out[3];
            pk1_out[6] = pk2_out[4]; pk1_out[7] = pk2_out[3]; pk1_out[8] = pk2_out[2];
        }
    }

    const int v0 = grid.d_elem_vert_offsets[e];
    const double *psi = grid.d_m_shape + grid.d_q_shape_offsets[q];
    for (int a = v0; a < grid.d_elem_vert_offsets[e + 1]; ++a) {
        const double wa = w * psi[a - v0];
        if (project_maps) {
            const size_t mv = grid.d_mech_vertices[a];
            const double scale = wa * grid.d_vertex_inv_volume[mv];
            for (int c = 0; c < 6; ++c) atomicAdd(maps.d_out_sigma6 + 6 * mv + c, scale * stress[c]);
            if (project_material) {
                atomicAdd(maps.d_out_eden_el + mv, scale * e_el);
                if (maps.d_out_pk2_stress6 != nullptr) {
                    for (int c = 0; c < 6; ++c) atomicAdd(maps.d_out_pk2_stress6 + 6 * mv + c, scale * pk2_out[c]);
                }
                if (maps.d_out_pk1_stress9 != nullptr) {
                    for (int c = 0; c < 9; ++c) atomicAdd(maps.d_out_pk1_stress9 + 9 * mv + c, scale * pk1_out[c]);
                }
            }
            if (stiffness_row) continue;
            for (int c = 0; c < 6; ++c) {
                atomicAdd(maps.d_out_eps6 + 6 * mv + c, scale * (c < 3 ? eps[c] : 0.5 * eps[c]));
                if (maps.d_out_gl_strain6 != nullptr) {
                    atomicAdd(maps.d_out_gl_strain6 + 6 * mv + c, scale * gl_strain_out[c]);
                }
            }
            atomicAdd(maps.d_out_eden_mel + mv, scale * energy);
            atomicAdd(maps.d_out_eden_kin + mv, scale * 0.5 * mat.rho * dev_dot3(velocity, velocity));
            const double omega[3] = {-theta[0], theta[1], -theta[2]};
            const double antisym[3] = {srot[5], srot[2], srot[1]};
            for (int c = 0; c < 3; ++c) {
                atomicAdd(maps.d_out_omega3 + 3 * mv + c, scale * omega[c]);
                atomicAdd(maps.d_out_sigma_rot3 + 3 * mv + c, scale * antisym[c]);
                if (maps.d_out_omega_lat_dot3 != nullptr) {
                    atomicAdd(maps.d_out_omega_lat_dot3 + 3 * mv + c, scale * omega_lat[c]);
                }
                if (maps.d_out_sigma_edh3 != nullptr) {
                    atomicAdd(maps.d_out_sigma_edh3 + 3 * mv + c, scale * sigma_edh3[c]);
                }
            }
        } else {
            const int pv = grid.d_parent_vertices[a];
            const double scale = wa * grid.d_parent_inv_mu0_ms_w[pv];
            atomicAdd(hx + pv, scale * neg_dm[0]);
            atomicAdd(hy + pv, scale * neg_dm[1]);
            atomicAdd(hz + pv, scale * neg_dm[2]);
        }
    }
}

__global__ void sum_scalar_array_kernel(int n, const double *__restrict__ arr, double *__restrict__ out_sum)
{
    __shared__ double sh[kBlockSize];
    double acc = 0.0;
    for (int i = blockIdx.x * blockDim.x + threadIdx.x; i < n; i += blockDim.x * gridDim.x) {
        acc += arr[i];
    }
    sh[threadIdx.x] = acc;
    __syncthreads();
    for (int s = blockDim.x >> 1; s > 0; s >>= 1) {
        if (threadIdx.x < s) sh[threadIdx.x] += sh[threadIdx.x + s];
        __syncthreads();
    }
    if (threadIdx.x == 0) {
        atomicAdd(out_sum, sh[0]);
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 3. GPU K_rot(m) Assembly, Roller Transform & Acoustic Drives
// ─────────────────────────────────────────────────────────────────────────────

static_assert(krot_lower_pair(80, 80) + 1 == 3321);

__global__ void assemble_krot_csr_kernel(
    int n_fm_elems, const KrotScatterOffset *offsets, const int *rot_elems, MelQuadratureView grid,
    const double *__restrict__ roller_Q9_opt,
    const int *__restrict__ elem_lower_csr_idx,
    const int *__restrict__ elem_full_csr_idx,
    const double *__restrict__ d_mx,
    const double *__restrict__ d_my,
    const double *__restrict__ d_mz,
    double *__restrict__ d_lower_krot,
    double *__restrict__ d_full_krot)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_fm_elems) return;
    const int element = rot_elems[e];
    const auto &mat = grid.d_materials[grid.d_elem_mat[element]];
    const int d0 = grid.d_elem_dof_offsets[element];
    const int nd = grid.d_elem_dof_offsets[element + 1] - d0;
    const int *sdofs = grid.d_scalar_dofs + d0;
    const int stride3 = 3 * nd;
    const int *lower_map = elem_lower_csr_idx ? elem_lower_csr_idx + offsets[e].lower : nullptr;
    const int *full_map = elem_full_csr_idx ? elem_full_csr_idx + offsets[e].full : nullptr;

    const int end = grid.d_elem_coupling_end ? grid.d_elem_coupling_end[element] : grid.d_elem_q_offsets[element + 1];
    const bool has_melcher = (mat.include_rotation != 0u);
    const bool has_shape = (mat.include_shape_rotation != 0u);
    if (!has_melcher && !has_shape) return;
    const double *n0 = mat.shape_normal;

    for (int q = grid.d_elem_q_offsets[element]; q < end; ++q) {
        const double *dsh = grid.d_grad_xyz + size_t(3) * grid.d_q_grad_offsets[q];
        const double wJ = grid.d_q_weight[q];
        double m_q[3]{};
        interpolate_m(grid, element, q, d_mx, d_my, d_mz, m_q);

        double krot_th[3][3]{};
        if (has_melcher) {
            const auto ani = quadrature_anisotropy(grid, q, mat);
            const double zero_theta[3] = {0.0, 0.0, 0.0};
            double e_dummy = 0.0, s_dummy[9], dm_dummy[3];
            dev_eval_melcher_rot(mat, ani, m_q, zero_theta, e_dummy, s_dummy, dm_dummy, krot_th);
        }

        double k_ss[3][3]{};
        bool shape_q_active = false;
        if (has_shape) {
            const double ms_q = interpolate_node_scalar(grid, element, q, grid.d_ms_node, mat.ms);
            if (ms_q > 0.0) {
                shape_q_active = true;
                const double e_d = kMu0Vacuum * ms_q * ms_q;
                const double m_n = dev_dot3(m_q, n0);
                const double mn2 = m_n * m_n;
                const double m_perp[3] = {
                    m_q[0] - m_n * n0[0],
                    m_q[1] - m_n * n0[1],
                    m_q[2] - m_n * n0[2],
                };
                for (int i = 0; i < 3; ++i) {
                    for (int j = 0; j < 3; ++j) {
                        const double p_perp_ij = ((i == j) ? 1.0 : 0.0) - n0[i] * n0[j];
                        k_ss[i][j] = e_d * (m_perp[i] * m_perp[j] - mn2 * p_perp_ij);
                    }
                }
            }
        }

        // Curl matrix C_a (3x3) for Melcher + Nanson tilt matrix S_a for shape rotation.
        for (int a = 0; a < nd; ++a) {
            const double *Qa = roller_Q9_opt ? (roller_Q9_opt + static_cast<size_t>(sdofs[a]) * 9) : nullptr;
            double KCa[3][3]{};
            if (has_melcher) {
                const double gx = 0.5 * dsh[a * 3 + 0];
                const double gy = 0.5 * dsh[a * 3 + 1];
                const double gz = 0.5 * dsh[a * 3 + 2];
                const double Ca_lab[3][3] = {
                    {0.0, gz, -gy},
                    {-gz, 0.0, gx},
                    {gy, -gx, 0.0},
                };
                double Ca[3][3];
                if (Qa != nullptr) {
                    for (int r = 0; r < 3; ++r) {
                        for (int i = 0; i < 3; ++i) {
                            Ca[r][i] = Qa[r * 3 + 0] * Ca_lab[0][i] +
                                       Qa[r * 3 + 1] * Ca_lab[1][i] +
                                       Qa[r * 3 + 2] * Ca_lab[2][i];
                        }
                    }
                } else {
                    for (int r = 0; r < 3; ++r) {
                        for (int i = 0; i < 3; ++i) Ca[r][i] = Ca_lab[r][i];
                    }
                }
                for (int ca = 0; ca < 3; ++ca) {
                    for (int i = 0; i < 3; ++i) {
                        KCa[ca][i] = wJ * (krot_th[i][0] * Ca[ca][0] + krot_th[i][1] * Ca[ca][1] + krot_th[i][2] * Ca[ca][2]);
                    }
                }
            }

            double n0_a[3]{n0[0], n0[1], n0[2]};
            double Kg_a[3]{};
            if (shape_q_active) {
                if (Qa != nullptr) dev_mat3_vec(Qa, n0, n0_a);
                const double *ga = dsh + a * 3;
                const double ga_n = dev_dot3(ga, n0);
                const double gp_a[3] = {ga[0] - ga_n * n0[0], ga[1] - ga_n * n0[1], ga[2] - ga_n * n0[2]};
                for (int i = 0; i < 3; ++i) {
                    Kg_a[i] = wJ * (k_ss[i][0] * gp_a[0] + k_ss[i][1] * gp_a[1] + k_ss[i][2] * gp_a[2]);
                }
            }

            for (int b = 0; b < nd; ++b) {
                const double *Qb = roller_Q9_opt ? (roller_Q9_opt + static_cast<size_t>(sdofs[b]) * 9) : nullptr;
                double Cb[3][3]{};
                if (has_melcher) {
                    const double bx = 0.5 * dsh[b * 3 + 0];
                    const double by = 0.5 * dsh[b * 3 + 1];
                    const double bz = 0.5 * dsh[b * 3 + 2];
                    const double Cb_lab[3][3] = {
                        {0.0, bz, -by},
                        {-bz, 0.0, bx},
                        {by, -bx, 0.0},
                    };
                    if (Qb != nullptr) {
                        for (int r = 0; r < 3; ++r) {
                            for (int i = 0; i < 3; ++i) {
                                Cb[r][i] = Qb[r * 3 + 0] * Cb_lab[0][i] +
                                           Qb[r * 3 + 1] * Cb_lab[1][i] +
                                           Qb[r * 3 + 2] * Cb_lab[2][i];
                            }
                        }
                    } else {
                        for (int r = 0; r < 3; ++r) {
                            for (int i = 0; i < 3; ++i) Cb[r][i] = Cb_lab[r][i];
                        }
                    }
                }

                double n0_b[3]{n0[0], n0[1], n0[2]};
                double shape_s_ba = 0.0;
                if (shape_q_active) {
                    if (Qb != nullptr) dev_mat3_vec(Qb, n0, n0_b);
                    const double *gb = dsh + b * 3;
                    const double gb_n = dev_dot3(gb, n0);
                    const double gp_b[3] = {gb[0] - gb_n * n0[0], gb[1] - gb_n * n0[1], gb[2] - gb_n * n0[2]};
                    shape_s_ba = dev_dot3(gp_b, Kg_a);
                }

                for (int ca = 0; ca < 3; ++ca) {
                    for (int cb = 0; cb < 3; ++cb) {
                        double val = 0.0;
                        if (has_melcher) {
                            val += Cb[cb][0] * KCa[ca][0] + Cb[cb][1] * KCa[ca][1] + Cb[cb][2] * KCa[ca][2];
                        }
                        if (shape_q_active) {
                            val += shape_s_ba * n0_b[cb] * n0_a[ca];
                        }
                        const int row = 3 * b + cb, col = 3 * a + ca;
                        // Global H1 byVDIM numbers are interleaved by component.
                        const bool global_lower = sdofs[b] > sdofs[a] || (sdofs[b] == sdofs[a] && cb >= ca);
                        if (d_lower_krot != nullptr && lower_map != nullptr && global_lower) {
                            const int lidx = lower_map[krot_lower_pair(row, col)];
                            if (lidx >= 0) atomicAdd(&d_lower_krot[lidx], val);
                        }
                        if (d_full_krot != nullptr && full_map != nullptr) {
                            const int fidx = full_map[static_cast<size_t>(row) * stride3 + col];
                            if (fidx >= 0) atomicAdd(&d_full_krot[fidx], val);
                        }
                    }
                }
            }
        }
    }
}

__global__ void project_oblique_roller_vector_kernel(
    int n_sdofs,
    const double *__restrict__ Q9,
    const uint8_t *__restrict__ lock_count,
    double *__restrict__ vec_io)
{
    const int sd = blockIdx.x * blockDim.x + threadIdx.x;
    if (sd >= n_sdofs) return;
    const uint8_t nlock = lock_count[sd];
    if (nlock == 0u) return;
    const double *Q = Q9 + sd * 9;
    const double v[3] = {vec_io[3 * sd + 0], vec_io[3 * sd + 1], vec_io[3 * sd + 2]};
    double loc[3];
    dev_mat3_vec(Q, v, loc);
    if (nlock >= 1u) loc[0] = 0.0;
    if (nlock >= 2u) loc[1] = 0.0;
    if (nlock >= 3u) loc[2] = 0.0;
    double out[3];
    dev_mat3_t_vec(Q, loc, out);
    vec_io[3 * sd + 0] = out[0];
    vec_io[3 * sd + 1] = out[1];
    vec_io[3 * sd + 2] = out[2];
}

__global__ void apply_dirichlet_values_kernel(
    int n_vdofs,
    const uint8_t *__restrict__ dir_mask,
    const double *__restrict__ u_dir,
    double *__restrict__ u_io)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n_vdofs && dir_mask[i] != 0u) {
        u_io[i] = (u_dir != nullptr) ? u_dir[i] : 0.0;
    }
}

__global__ void lumped_mass_accel_kernel(
    int n_vdofs,
    const uint8_t *__restrict__ dir_mask,
    const double *__restrict__ m_l,
    const double *__restrict__ rhs,
    double *__restrict__ a_out)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n_vdofs) {
        if (dir_mask[i] != 0u || !(m_l[i] > 0.0)) {
            a_out[i] = 0.0;
        } else {
            a_out[i] = rhs[i] / m_l[i];
        }
    }
}

__global__ void elementwise_mul_kernel(
    int n,
    const double *__restrict__ a,
    const double *__restrict__ b,
    double *__restrict__ out)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        out[i] = a[i] * b[i];
    }
}

__global__ void apply_roller_transform_kernel(
    int n_nodes,
    const double *__restrict__ Q9,
    bool transpose,
    const double *__restrict__ in_v,
    double *__restrict__ out_v)
{
    const int node = blockIdx.x * blockDim.x + threadIdx.x;
    if (node >= n_nodes) return;
    const double *Q = Q9 + node * 9;
    const double v[3] = {in_v[3 * node + 0], in_v[3 * node + 1], in_v[3 * node + 2]};
    double r[3];
    if (transpose) {
        dev_mat3_t_vec(Q, v, r);
    } else {
        dev_mat3_vec(Q, v, r);
    }
    out_v[3 * node + 0] = r[0];
    out_v[3 * node + 1] = r[1];
    out_v[3 * node + 2] = r[2];
}

__global__ void evaluate_acoustic_drives_kernel(
    int n_vdofs,
    int n_drives,
    const double *__restrict__ drive_spatial_basis,
    const DeviceAcousticDriveSpec *__restrict__ specs,
    const double *__restrict__ tab_times,
    const double *__restrict__ tab_values,
    const double *__restrict__ static_load,
    bool has_static_load,
    double t_s,
    double *__restrict__ f_ext_out)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_vdofs) return;
    double val = (has_static_load && static_load != nullptr) ? static_load[i] : 0.0;
    for (int d = 0; d < n_drives; ++d) {
        const double amp = dev_eval_drive_amplitude(specs[d], tab_times, tab_values, t_s);
        val += amp * drive_spatial_basis[static_cast<size_t>(d) * static_cast<size_t>(n_vdofs) + i];
    }
    f_ext_out[i] = val;
}

// ─────────────────────────────────────────────────────────────────────────────
// 4. GPU ADE-CFS-PML Kernels (RHS correction & exponential memory update)
// ─────────────────────────────────────────────────────────────────────────────

__global__ void pml_rhs_stress_corr_kernel(
    int n_pml_elems,
    int max_elem_dofs,
    const int *__restrict__ elem_ndofs,
    const int *__restrict__ elem_vdofs,
    const int *__restrict__ elem_q_offset,
    const int *__restrict__ elem_nq,
    const double *__restrict__ elem_C21,
    const double *__restrict__ q_dshape,
    const double *__restrict__ q_w_detJ,
    const double *__restrict__ q_kappa,
    const double *__restrict__ q_shape,
    const double *__restrict__ q_inertia,
    const double *__restrict__ p_v,
    const double *__restrict__ psi_q,
    const double *__restrict__ d_u,
    double *__restrict__ d_rhs_io)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_pml_elems) return;
    const int nd = elem_ndofs[e];
    const int q0 = elem_q_offset[e];
    const int nq = elem_nq[e];
    const int *vd = elem_vdofs + static_cast<size_t>(e) * max_elem_dofs * 3;
    const double *C = elem_C21 + static_cast<size_t>(e) * 21;

    for (int q = 0; q < nq; ++q) {
        const size_t qi = static_cast<size_t>(q0) + q;
        const double *dsh = q_dshape + qi * max_elem_dofs * 3;
        const double wJ = q_w_detJ[qi];
        const double *kap = q_kappa + qi * 3;
        const double *psi = psi_q + qi * 9;

        double gu[3][3] = {{0, 0, 0}, {0, 0, 0}, {0, 0, 0}};
        for (int a = 0; a < nd; ++a) {
            const double ux = d_u[vd[3 * a + 0]];
            const double uy = d_u[vd[3 * a + 1]];
            const double uz = d_u[vd[3 * a + 2]];
            const double gx = dsh[a * 3 + 0];
            const double gy = dsh[a * 3 + 1];
            const double gz = dsh[a * 3 + 2];
            gu[0][0] += ux * gx; gu[0][1] += ux * gy; gu[0][2] += ux * gz;
            gu[1][0] += uy * gx; gu[1][1] += uy * gy; gu[1][2] += uy * gz;
            gu[2][0] += uz * gx; gu[2][1] += uz * gy; gu[2][2] += uz * gz;
        }
        // Difference between stretched gradient (1/kappa_j)*du_i/dx_j + psi_ij and unstretched du_i/dx_j
        double dg[3][3];
        for (int i = 0; i < 3; ++i) {
            for (int j = 0; j < 3; ++j) {
                dg[i][j] = (1.0 / kap[j] - 1.0) * gu[i][j] + psi[i * 3 + j];
            }
        }
        const double de[6] = {
            dg[0][0], dg[1][1], dg[2][2],
            dg[1][2] + dg[2][1], dg[0][2] + dg[2][0], dg[0][1] + dg[1][0],
        };
        const double ds[6] = {
            C[0]*de[0] + C[1]*de[1] + C[2]*de[2] + C[3]*de[3] + C[4]*de[4] + C[5]*de[5],
            C[1]*de[0] + C[6]*de[1] + C[7]*de[2] + C[8]*de[3] + C[9]*de[4] + C[10]*de[5],
            C[2]*de[0] + C[7]*de[1] + C[11]*de[2] + C[12]*de[3] + C[13]*de[4] + C[14]*de[5],
            C[3]*de[0] + C[8]*de[1] + C[12]*de[2] + C[15]*de[3] + C[16]*de[4] + C[17]*de[5],
            C[4]*de[0] + C[9]*de[1] + C[13]*de[2] + C[16]*de[3] + C[18]*de[4] + C[19]*de[5],
            C[5]*de[0] + C[10]*de[1] + C[14]*de[2] + C[17]*de[3] + C[19]*de[4] + C[20]*de[5],
        };
        const double S[3][3] = {
            {ds[0], ds[5], ds[4]},
            {ds[5], ds[1], ds[3]},
            {ds[4], ds[3], ds[2]},
        };
        // Subtract internal stretched-stress correction from RHS: rhs -= int B^T delta_sigma dV
        for (int a = 0; a < nd; ++a) {
            const double gx = dsh[a * 3 + 0];
            const double gy = dsh[a * 3 + 1];
            const double gz = dsh[a * 3 + 2];
            for (int i = 0; i < 3; ++i) {
                const double fi = -wJ * (S[i][0] * gx + S[i][1] * gy + S[i][2] * gz);
                const double memory = wJ * q_shape[qi*max_elem_dofs+a] * q_inertia[qi] * p_v[3*qi+i];
                atomicAdd(&d_rhs_io[vd[3 * a + i]], fi + memory);
            }
        }
    }
}

__global__ void pml_advance_psi_kernel(
    int n_pml_elems,
    int max_elem_dofs,
    const int *__restrict__ elem_ndofs,
    const int *__restrict__ elem_vdofs,
    const int *__restrict__ elem_q_offset,
    const int *__restrict__ elem_nq,
    const double *__restrict__ q_dshape,
    const double *__restrict__ q_d,
    const double *__restrict__ q_kappa,
    const double *__restrict__ q_alpha,
    const double *__restrict__ d_u_prev,
    const double *__restrict__ d_u_curr,
    const double *__restrict__ d_v_prev,
    const double *__restrict__ d_v_curr,
    const double *__restrict__ q_shape,
    double dt_s,
    double *__restrict__ d_psi_q,
    double *__restrict__ p_v)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_pml_elems) return;
    const int nd = elem_ndofs[e];
    const int q0 = elem_q_offset[e];
    const int nq = elem_nq[e];
    const int *vd = elem_vdofs + static_cast<size_t>(e) * max_elem_dofs * 3;

    for (int q = 0; q < nq; ++q) {
        const size_t qi = static_cast<size_t>(q0) + q;
        const double *dsh = q_dshape + qi * max_elem_dofs * 3;
        const double *dv = q_d + qi * 3;
        const double *kv = q_kappa + qi * 3;
        const double *av = q_alpha + qi * 3;
        double *psi = d_psi_q + qi * 9;

        double gu_mid[3][3] = {{0, 0, 0}, {0, 0, 0}, {0, 0, 0}};
        for (int a = 0; a < nd; ++a) {
            const double ux = 0.5 * (d_u_prev[vd[3 * a + 0]] + d_u_curr[vd[3 * a + 0]]);
            const double uy = 0.5 * (d_u_prev[vd[3 * a + 1]] + d_u_curr[vd[3 * a + 1]]);
            const double uz = 0.5 * (d_u_prev[vd[3 * a + 2]] + d_u_curr[vd[3 * a + 2]]);
            const double gx = dsh[a * 3 + 0];
            const double gy = dsh[a * 3 + 1];
            const double gz = dsh[a * 3 + 2];
            gu_mid[0][0] += ux * gx; gu_mid[0][1] += ux * gy; gu_mid[0][2] += ux * gz;
            gu_mid[1][0] += uy * gx; gu_mid[1][1] += uy * gy; gu_mid[1][2] += uy * gz;
            gu_mid[2][0] += uz * gx; gu_mid[2][1] += uz * gy; gu_mid[2][2] += uz * gz;
        }
        // The uniaxial inertia pole belongs to this material/quadrature point.
        const double alpha = fmax(av[0], fmax(av[1], av[2]));
        const double integration = alpha > 0 ? -expm1(-alpha * dt_s) / alpha : dt_s;
        if (dv[0] > 0 || dv[1] > 0 || dv[2] > 0) {
            for (int i = 0; i < 3; ++i) {
                double velocity = 0.0;
                for (int a = 0; a < nd; ++a) {
                    const int id = vd[3*a+i];
                    velocity += 0.5 * q_shape[qi*max_elem_dofs+a] * (d_v_prev[id] + d_v_curr[id]);
                }
                p_v[3*qi+i] = exp(-alpha * dt_s) * p_v[3*qi+i] + integration * velocity;
            }
        }
        // Exact exponential integrator for d(psi_ij)/dt + rate_j * psi_ij = -(d_j/kappa_j^2) * du_i/dx_j
        for (int j = 0; j < 3; ++j) {
            const double dj = dv[j];
            if (dj <= 0.0) continue;
            const double kj = kv[j];
            const double rate = av[j] + dj / kj;
            const double decay = exp(-rate * dt_s);
            const double factor = (dj / (kj * kj)) * expm1(-rate * dt_s) / rate;
            for (int i = 0; i < 3; ++i) {
                psi[i * 3 + j] = decay * psi[i * 3 + j] + factor * gu_mid[i][j];
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 5. GPU Philox cuRAND Quadrature FDT Langevin Noise Kernel
// ─────────────────────────────────────────────────────────────────────────────

__global__ void philox_fdt_noise_kernel(
    int n_elems,
    int max_elem_dofs,
    const int *__restrict__ elem_ndofs,
    const int *__restrict__ elem_vdofs,
    const int *__restrict__ elem_q_offset,
    const int *__restrict__ elem_nq,
    const double *__restrict__ elem_mass_coeff,
    const double *__restrict__ elem_L_kv,
    const uint8_t *__restrict__ elem_has_kv,
    const uint64_t *__restrict__ projected_offsets,
    const double *__restrict__ projected_strains,
    const double *__restrict__ q_shape,
    const double *__restrict__ q_dshape,
    const double *__restrict__ q_w_detJ,
    double temperature_k,
    double dt_s,
    uint64_t rng_seed,
    uint64_t step_counter,
    double *__restrict__ d_f_th_out)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_elems) return;
    if (!(temperature_k > 0.0) || !(dt_s > 0.0)) return;

    const double sqrt_2kbt_dt = sqrt(2.0 * kBoltzmannJPerK * temperature_k / dt_s);
    const int nd = elem_ndofs[e];
    const int q0 = elem_q_offset[e];
    const int nq = elem_nq[e];
    const int *vd = elem_vdofs + static_cast<size_t>(e) * max_elem_dofs * 3;
    const double m_coeff = elem_mass_coeff[e];
    const bool has_kv = (elem_has_kv[e] != 0u);
    const double *L = elem_L_kv + static_cast<size_t>(e) * 36;

    // Unique disjoint 2^64-length Philox subsequence per (step_counter, element):
    // mathematically ZERO stream overlap for ANY quadrature point count (Hex8, Tet10, Prism15, Hex27)!
    const unsigned long long seq =
        static_cast<unsigned long long>(step_counter) * static_cast<unsigned long long>(n_elems) +
        static_cast<unsigned long long>(e);
    curandStatePhilox4_32_10_t rng;
    curand_init(rng_seed, seq, 0ull, &rng);

    for (int q = 0; q < nq; ++q) {
        const size_t qi = static_cast<size_t>(q0) + q;
        const double wJ = q_w_detJ[qi];
        if (!(wJ > 0.0)) continue;
        const double sqrt_wJ = sqrt(wJ);

        // 1. Consistent-mass damping noise reproducing 2 k_B T (eta_m M_h) / dt (exact off-diagonals!)
        if (m_coeff > 0.0) {
            const double2 z01 = curand_normal2_double(&rng);
            const double2 z23 = curand_normal2_double(&rng);
            const double xi[3] = {z01.x, z01.y, z23.x};
            const double fac = sqrt_2kbt_dt * m_coeff * sqrt_wJ;
            const double *sh = q_shape + qi * max_elem_dofs;
            for (int a = 0; a < nd; ++a) {
                const double s = fac * sh[a];
                atomicAdd(&d_f_th_out[vd[3 * a + 0]], s * xi[0]);
                atomicAdd(&d_f_th_out[vd[3 * a + 1]], s * xi[1]);
                atomicAdd(&d_f_th_out[vd[3 * a + 2]], s * xi[2]);
            }
        }

        // 2. Kelvin-Voigt viscous stress noise reproducing 2 k_B T K_eta / dt (exact off-diagonals!)
        if (has_kv) {
            const double2 g01 = curand_normal2_double(&rng);
            const double2 g23 = curand_normal2_double(&rng);
            const double2 g45 = curand_normal2_double(&rng);
            const double g[6] = {g01.x, g01.y, g23.x, g23.y, g45.x, g45.y};
            double st[6];
            const double fac = sqrt_2kbt_dt * sqrt_wJ;
            for (int i = 0; i < 6; ++i) {
                double s = 0.0;
                for (int k = 0; k < 6; ++k) s += L[i * 6 + k] * g[k];
                st[i] = fac * s;
            }
            if (projected_offsets && projected_offsets[e + 1] > projected_offsets[e]) {
                const double *strain = projected_strains + projected_offsets[e] + static_cast<size_t>(q) * 3 * nd * 6;
                for (int i = 0; i < 3 * nd; ++i) {
                    double force = 0.0;
                    for (int j = 0; j < 6; ++j) force -= strain[6 * i + j] * st[j];
                    atomicAdd(&d_f_th_out[vd[i]], force);
                }
                continue;
            }
            const double S[3][3] = {
                {st[0], st[5], st[4]},
                {st[5], st[1], st[3]},
                {st[4], st[3], st[2]},
            };
            const double *dsh = q_dshape + qi * max_elem_dofs * 3;
            for (int a = 0; a < nd; ++a) {
                const double gx = dsh[a * 3 + 0];
                const double gy = dsh[a * 3 + 1];
                const double gz = dsh[a * 3 + 2];
                for (int i = 0; i < 3; ++i) {
                    const double fi = -(S[i][0] * gx + S[i][1] * gy + S[i][2] * gz);
                    atomicAdd(&d_f_th_out[vd[3 * a + i]], fi);
                }
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 6. GPU Central Difference, Generalized-alpha, Hermite & Field Reconstruction
// ─────────────────────────────────────────────────────────────────────────────

__global__ void central_diff_predict_kernel(
    int n_vdofs,
    const uint8_t *__restrict__ ess_mask,
    const double *__restrict__ u_dir,
    double dt_s,
    const double *__restrict__ u_n,
    const double *__restrict__ v_n,
    const double *__restrict__ a_n,
    double *__restrict__ v_half,
    double *__restrict__ u_next)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_vdofs) return;
    if (ess_mask[i] != 0u) {
        v_half[i] = 0.0;
        u_next[i] = (u_dir != nullptr) ? u_dir[i] : 0.0;
    } else {
        const double vh = v_n[i] + 0.5 * dt_s * a_n[i];
        v_half[i] = vh;
        u_next[i] = u_n[i] + dt_s * vh;
    }
}

__global__ void central_diff_correct_kernel(
    int n_vdofs,
    const uint8_t *__restrict__ ess_mask,
    double dt_s,
    const double *__restrict__ m_l,
    const double *__restrict__ d_l,
    const double *__restrict__ f_tot,
    const double *__restrict__ Ku_next,
    const double *__restrict__ v_half,
    const double *__restrict__ full_damping_velocity,
    double *__restrict__ a_next,
    double *__restrict__ v_next)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_vdofs) return;
    if (ess_mask[i] != 0u) {
        a_next[i] = 0.0;
        v_next[i] = 0.0;
    } else {
        // Exact 2nd-order velocity-Verlet with -D_L V^{n+1/2}:
        //   M_L A^{n+1} + D_L V^{n+1} = F^{n+1} - K U^{n+1}, V^{n+1} = V^{n+1/2} + 0.5 dt A^{n+1}
        const double denom = m_l[i] + 0.5 * dt_s * d_l[i];
        const double drag = full_damping_velocity ? full_damping_velocity[i] : d_l[i] * v_half[i];
        const double rhs = f_tot[i] - Ku_next[i] - drag;
        const double an = (denom > 0.0) ? (rhs / denom) : 0.0;
        a_next[i] = an;
        v_next[i] = v_half[i] + 0.5 * dt_s * an;
    }
}

__global__ void central_diff_remainder_kernel(
    int n, const uint8_t *mask, double dt, const double *mass, const double *diagonal,
    const double *provisional, const double *damping_force, const double *v_half,
    double *acceleration, double *velocity)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) return;
    const double s = 0.5 * dt;
    const double remainder = damping_force[i] - diagonal[i] * provisional[i];
    acceleration[i] = mask[i] ? 0.0 : provisional[i] - s * remainder / (mass[i] + s * diagonal[i]);
    velocity[i] = mask[i] ? 0.0 : v_half[i] + s * acceleration[i];
}

__global__ void gen_alpha_predict_kernel(
    int n_vdofs,
    const uint8_t *__restrict__ ess_mask,
    const double *__restrict__ u_dir,
    double dt_s,
    double beta,
    double gamma,
    const double *__restrict__ u_n,
    const double *__restrict__ v_n,
    const double *__restrict__ a_n,
    double *__restrict__ u_pred,
    double *__restrict__ v_pred,
    double *__restrict__ a_pred)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_vdofs) return;
    if (ess_mask[i] != 0u) {
        u_pred[i] = (u_dir != nullptr) ? u_dir[i] : 0.0;
        v_pred[i] = 0.0;
        a_pred[i] = 0.0;
    } else {
        // Standard Chung-Hulbert / Newmark zero-deltaU predictor:
        //   u_pred = u_n + dt * v_n + 0.5 * dt^2 * (1 - 2*beta) * a_n
        //   v_pred = v_n + dt * (1 - gamma) * a_n
        //   a_pred = 0
        u_pred[i] = u_n[i] + dt_s * v_n[i] + 0.5 * dt_s * dt_s * (1.0 - 2.0 * beta) * a_n[i];
        v_pred[i] = v_n[i] + dt_s * (1.0 - gamma) * a_n[i];
        a_pred[i] = 0.0;
    }
}

__global__ void gen_alpha_assemble_rhs_kernel(
    int n_vdofs,
    double one_minus_af,
    double af,
    double one_minus_am,
    double am,
    const double *__restrict__ f_next,
    const double *__restrict__ f_prev,
    const double *__restrict__ K_upred,
    const double *__restrict__ K_un,
    const double *__restrict__ D_vpred,
    const double *__restrict__ D_vn,
    const double *__restrict__ M_apred,
    const double *__restrict__ M_an,
    double *__restrict__ rhs_out)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n_vdofs) {
        rhs_out[i] =
            one_minus_af * (f_next[i] - K_upred[i] - D_vpred[i]) +
            af * (f_prev[i] - K_un[i] - D_vn[i]) -
            one_minus_am * M_apred[i] -
            am * M_an[i];
    }
}

__global__ void gen_alpha_correct_kernel(
    int n_vdofs,
    const uint8_t *__restrict__ ess_mask,
    const double *__restrict__ u_dir,
    double dt_s,
    double beta,
    double gamma,
    const double *__restrict__ u_pred,
    const double *__restrict__ v_pred,
    const double *__restrict__ a_pred,
    const double *__restrict__ du,
    double *__restrict__ u_next,
    double *__restrict__ v_next,
    double *__restrict__ a_next)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_vdofs) return;
    if (ess_mask[i] != 0u) {
        u_next[i] = (u_dir != nullptr) ? u_dir[i] : 0.0;
        v_next[i] = 0.0;
        a_next[i] = 0.0;
    } else {
        const double d = du[i];
        const double inv_b_dt2 = 1.0 / (beta * dt_s * dt_s);
        const double g_over_b_dt = gamma / (beta * dt_s);
        u_next[i] = u_pred[i] + d;
        v_next[i] = v_pred[i] + g_over_b_dt * d;
        a_next[i] = a_pred[i] + inv_b_dt2 * d;
    }
}

__global__ void hermite_interpolate_u_kernel(
    int n_vdofs,
    double s,
    double dt_s,
    const double *__restrict__ u0,
    const double *__restrict__ v0,
    const double *__restrict__ u1,
    const double *__restrict__ v1,
    double *__restrict__ u_out)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_vdofs) return;
    const double s2 = s * s;
    const double s3 = s2 * s;
    const double h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
    const double h10 = s3 - 2.0 * s2 + s;
    const double h01 = -2.0 * s3 + 3.0 * s2;
    const double h11 = s3 - s2;
    u_out[i] = h00 * u0[i] + h10 * dt_s * v0[i] + h01 * u1[i] + h11 * dt_s * v1[i];
}

__global__ void hermite_interpolate_v_kernel(
    int n_vdofs,
    double s,
    double dt_s,
    const double *__restrict__ u0,
    const double *__restrict__ v0,
    const double *__restrict__ u1,
    const double *__restrict__ v1,
    double *__restrict__ v_out)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_vdofs) return;
    const double s2 = s * s;
    const double dh00_dt = (dt_s > 0.0) ? ((6.0 * s2 - 6.0 * s) / dt_s) : 0.0;
    const double dh10 = 3.0 * s2 - 4.0 * s + 1.0;
    const double dh11 = 3.0 * s2 - 2.0 * s;
    v_out[i] = dh00_dt * (u0[i] - u1[i]) + dh10 * v0[i] + dh11 * v1[i];
}

// ─────────────────────────────────────────────────────────────────────────────
// 7. v2.1 Barnett / Einstein-de Haas & Taylor-Hood Kernels
// ─────────────────────────────────────────────────────────────────────────────

__global__ void barnett_omega_lat_accum_kernel(
    MelQuadratureView grid,
    const double *__restrict__ d_v,
    double *__restrict__ d_om_x,
    double *__restrict__ d_om_y,
    double *__restrict__ d_om_z,
    double *__restrict__ d_weight)
{
    const int q = blockIdx.x * blockDim.x + threadIdx.x;
    if (q >= grid.n_rows) return;
    const int e = grid.d_q_elem[q];
    if (grid.d_elem_coupling_end && q >= grid.d_elem_coupling_end[e]) return;
    const auto &mat = grid.d_materials[grid.d_elem_mat[e]];
    if (mat.include_barnett == 0u) return;

    const int j0 = grid.d_elem_dof_offsets[e];
    const double *grads = grid.d_grad_xyz + size_t(3) * grid.d_q_grad_offsets[q];
    double gv[3][3]{};
    for (int j = j0; j < grid.d_elem_dof_offsets[e + 1]; ++j) {
        const int dof = 3 * grid.d_scalar_dofs[j];
        const double *grad = grads + 3 * (j - j0);
        for (int c = 0; c < 3; ++c) {
            const double vc = d_v[dof + c];
            gv[c][0] += vc * grad[0];
            gv[c][1] += vc * grad[1];
            gv[c][2] += vc * grad[2];
        }
    }
    const double omega_q[3] = {
        0.5 * (gv[2][1] - gv[1][2]),
        0.5 * (gv[0][2] - gv[2][0]),
        0.5 * (gv[1][0] - gv[0][1]),
    };
    const double w = grid.d_q_weight[q];
    const int v0 = grid.d_elem_vert_offsets[e];
    const double *psi = grid.d_m_shape + grid.d_q_shape_offsets[q];
    for (int a = v0; a < grid.d_elem_vert_offsets[e + 1]; ++a) {
        const int pv = grid.d_parent_vertices[a];
        const double wa = w * psi[a - v0];
        atomicAdd(d_weight + pv, wa);
        atomicAdd(d_om_x + pv, wa * omega_q[0]);
        atomicAdd(d_om_y + pv, wa * omega_q[1]);
        atomicAdd(d_om_z + pv, wa * omega_q[2]);
    }
}

__global__ void barnett_omega_lat_normalize_kernel(
    int n_parent,
    double *__restrict__ d_om_x,
    double *__restrict__ d_om_y,
    double *__restrict__ d_om_z,
    const double *__restrict__ d_weight)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_parent) return;
    const double w = d_weight[i];
    if (w > 0.0) {
        const double inv = 1.0 / w;
        d_om_x[i] *= inv;
        d_om_y[i] *= inv;
        d_om_z[i] *= inv;
    }
}

__global__ void add_barnett_direct_torque_kernel(
    int n_nodes,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ om_x,
    const double *__restrict__ om_y,
    const double *__restrict__ om_z,
    const double *__restrict__ alpha_node,
    double uniform_alpha,
    const uint8_t *__restrict__ active_mask,
    const uint8_t *__restrict__ frozen_mask,
    double *__restrict__ rhs_x,
    double *__restrict__ rhs_y,
    double *__restrict__ rhs_z)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_nodes) return;
    if (active_mask != nullptr && active_mask[i] == 0u) return;
    if (frozen_mask != nullptr && frozen_mask[i] != 0u) return;
    const double alpha = (alpha_node != nullptr) ? alpha_node[i] : uniform_alpha;
    if (!(alpha > 0.0) || !isfinite(alpha)) return;

    const double m[3] = {mx[i], my[i], mz[i]};
    const double om[3] = {om_x[i], om_y[i], om_z[i]};
    double m_x_om[3], m_x_m_x_om[3];
    dev_cross3(m, om, m_x_om);
    dev_cross3(m, m_x_om, m_x_m_x_om);
    const double inv_denom = 1.0 / (1.0 + alpha * alpha);
    const double c1 = alpha * inv_denom;
    const double c2 = (alpha * alpha) * inv_denom;
    rhs_x[i] += c1 * m_x_m_x_om[0] - c2 * m_x_om[0];
    rhs_y[i] += c1 * m_x_m_x_om[1] - c2 * m_x_om[1];
    rhs_z[i] += c1 * m_x_m_x_om[2] - c2 * m_x_om[2];
}

__global__ void accumulate_barnett_edh_rhs_kernel(
    MelQuadratureView grid,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ dm_dt_x,
    const double *__restrict__ dm_dt_y,
    const double *__restrict__ dm_dt_z,
    const double *__restrict__ d_v_opt,
    bool full_drag_in_lhs_damping,
    double *__restrict__ d_force_io)
{
    const int q = blockIdx.x * blockDim.x + threadIdx.x;
    if (q >= grid.n_rows) return;
    const int e = grid.d_q_elem[q];
    if (grid.d_elem_coupling_end && q >= grid.d_elem_coupling_end[e]) return;
    const auto &mat = grid.d_materials[grid.d_elem_mat[e]];
    if (mat.include_barnett == 0u || !(mat.gamma0 > 0.0)) return;

    const double ms_q = interpolate_node_scalar(grid, e, q, grid.d_ms_node, mat.ms);
    const double alpha_q = interpolate_node_scalar(grid, e, q, grid.d_alpha_node, mat.alpha);
    if (!(ms_q > 0.0) || !(alpha_q > 0.0) || !isfinite(alpha_q)) return;

    double m_q[3]{}, dm_dt_q[3]{};
    interpolate_m(grid, e, q, mx, my, mz, m_q);
    if (dm_dt_x != nullptr && dm_dt_y != nullptr && dm_dt_z != nullptr) {
        interpolate_m(grid, e, q, dm_dt_x, dm_dt_y, dm_dt_z, dm_dt_q);
    }

    const int j0 = grid.d_elem_dof_offsets[e];
    const int j1 = grid.d_elem_dof_offsets[e + 1];
    const double *grads = grid.d_grad_xyz + size_t(3) * grid.d_q_grad_offsets[q];
    double omega_q[3]{};
    if (d_v_opt != nullptr) {
        double gv[3][3]{};
        for (int j = j0; j < j1; ++j) {
            const int dof = 3 * grid.d_scalar_dofs[j];
            const double *grad = grads + 3 * (j - j0);
            for (int c = 0; c < 3; ++c) {
                const double vc = d_v_opt[dof + c];
                gv[c][0] += vc * grad[0];
                gv[c][1] += vc * grad[1];
                gv[c][2] += vc * grad[2];
            }
        }
        omega_q[0] = 0.5 * (gv[2][1] - gv[1][2]);
        omega_q[1] = 0.5 * (gv[0][2] - gv[2][0]);
        omega_q[2] = 0.5 * (gv[1][0] - gv[0][1]);
    }

    double m_x_dmdt[3], om_x_m[3], m_x_om_x_m[3];
    dev_cross3(m_q, dm_dt_q, m_x_dmdt);
    dev_cross3(omega_q, m_q, om_x_m);
    dev_cross3(m_q, om_x_m, m_x_om_x_m);
    const double coeff = (alpha_q * kMu0Vacuum * ms_q) / mat.gamma0;
    const double add_om = (full_drag_in_lhs_damping && d_v_opt != nullptr) ? 1.0 : 0.0;
    const double tau[3] = {
        coeff * (m_x_dmdt[0] - m_x_om_x_m[0] + add_om * omega_q[0]),
        coeff * (m_x_dmdt[1] - m_x_om_x_m[1] + add_om * omega_q[1]),
        coeff * (m_x_dmdt[2] - m_x_om_x_m[2] + add_om * omega_q[2]),
    };

    const double w = grid.d_q_weight[q];
    for (int j = j0; j < j1; ++j) {
        const double *grad = grads + 3 * (j - j0);
        const double gx = 0.5 * grad[0];
        const double gy = 0.5 * grad[1];
        const double gz = 0.5 * grad[2];
        const int dof = 3 * grid.d_scalar_dofs[j];
        // +w * B_theta^T * tau_rhs (exact match to elastic_operators.cpp:2224)
        atomicAdd(d_force_io + dof + 0, w * (gz * tau[1] - gy * tau[2]));
        atomicAdd(d_force_io + dof + 1, w * (-gz * tau[0] + gx * tau[2]));
        atomicAdd(d_force_io + dof + 2, w * (gy * tau[0] - gx * tau[1]));
    }
}

__global__ void compute_dm_dt_fd_perp_kernel(
    int n_nodes,
    double inv_dt_s,
    const double *__restrict__ m_prev_x,
    const double *__restrict__ m_prev_y,
    const double *__restrict__ m_prev_z,
    const double *__restrict__ m_next_x,
    const double *__restrict__ m_next_y,
    const double *__restrict__ m_next_z,
    double *__restrict__ dm_dt_x,
    double *__restrict__ dm_dt_y,
    double *__restrict__ dm_dt_z)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_nodes) return;
    const double mn[3] = {m_next_x[i], m_next_y[i], m_next_z[i]};
    double d[3] = {
        (mn[0] - m_prev_x[i]) * inv_dt_s,
        (mn[1] - m_prev_y[i]) * inv_dt_s,
        (mn[2] - m_prev_z[i]) * inv_dt_s,
    };
    const double proj = dev_dot3(d, mn);
    dm_dt_x[i] = d[0] - proj * mn[0];
    dm_dt_y[i] = d[1] - proj * mn[1];
    dm_dt_z[i] = d[2] - proj * mn[2];
}

__global__ void update_max_pressure_residual_kernel(
    const double *__restrict__ d_num_norm,
    const double *__restrict__ d_bu_norm,
    const double *__restrict__ d_cp_norm,
    double *__restrict__ d_max_rel_io)
{
    if (threadIdx.x == 0 && blockIdx.x == 0) {
        const double num = *d_num_norm;
        const double scale = fmax(*d_bu_norm, *d_cp_norm) + 1.0e-30;
        const double rel = num / scale;
        if (isfinite(rel) && rel > *d_max_rel_io) {
            *d_max_rel_io = rel;
        }
    }
}

__global__ void axpy_combine3_kernel(
    int n,
    double a,
    const double *__restrict__ x,
    double b,
    const double *__restrict__ y,
    double c,
    const double *__restrict__ z,
    double *__restrict__ out)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        double v = (x != nullptr && a != 0.0) ? a * x[i] : 0.0;
        if (y != nullptr && b != 0.0) v += b * y[i];
        if (z != nullptr && c != 0.0) v += c * z[i];
        out[i] = v;
    }
}

} // namespace

// ─────────────────────────────────────────────────────────────────────────────
// Public C++ Kernel Launch Wrappers
// ─────────────────────────────────────────────────────────────────────────────

void launch_add_constrained_damping_and_rotation(int n, const int *offsets, const int *columns,
    const double *damping, const double *rotation, double damping_factor, double rotation_factor,
    const uint8_t *essential, const double *input, double *output, cudaStream_t stream)
{
    if (n <= 0 || (damping_factor == 0.0 && rotation_factor == 0.0)) return;
    add_constrained_damping_and_rotation<<<1 + (n-1)/kBlockSize, kBlockSize, 0, stream>>>(n,
        offsets, columns, damping, rotation, damping_factor, rotation_factor, essential, input, output);
}

void launch_assemble_effective_csr_kernel(
    int nnz,
    const double *d_M,
    const double *d_D,
    const double *d_K,
    const double *d_Krot,
    double cM,
    double cD,
    double cK,
    bool use_krot,
    double *d_Ktilde,
    cudaStream_t stream)
{
    if (nnz <= 0) return;
    assemble_effective_csr_kernel<<<(nnz + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        nnz, d_M, d_D, d_K, d_Krot, cM, cD, cK, use_krot, d_Ktilde);
}

void launch_physical_residual(const UnionFullCsrDevice &matrix, const uint8_t *essential,
    const double *b, const double *x, double cM, double cD, double cK, bool use_krot,
    double *rhs_free, double *residual, cudaStream_t stream)
{
    physical_residual_kernel<<<(matrix.n_dofs + kBlockSize-1)/kBlockSize, kBlockSize, 0, stream>>>(
        matrix.n_dofs, matrix.d_offsets, matrix.d_columns, matrix.d_M_val, matrix.d_D_val, matrix.d_K_val,
        use_krot ? matrix.d_Krot_val : nullptr, essential, b, x, cM, cD, cK, rhs_free, residual);
}

void launch_apply_pinned_dirichlet_csr_kernel(
    int n_dofs,
    const int *d_offsets,
    const int *d_columns,
    const uint8_t *d_pinned_mask,
    double *d_val,
    cudaStream_t stream,
    double diag_val)
{
    if (n_dofs <= 0) return;
    apply_pinned_dirichlet_csr_kernel<<<(n_dofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_dofs, d_offsets, d_columns, d_pinned_mask, diag_val, d_val);
}

void launch_mask_pinned_rhs_kernel(
    int n_dofs,
    const uint8_t *d_pinned_mask,
    const double *d_b_in,
    double *d_b_out,
    cudaStream_t stream)
{
    if (n_dofs <= 0) return;
    mask_pinned_rhs_kernel<<<(n_dofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_dofs, d_pinned_mask, d_b_in, d_b_out);
}

void launch_pcg_init_check_kernel(
    const double *d_bnorm2,
    const double *d_rnorm2,
    double rel_tol,
    double abs_tol,
    double *d_tol2,
    double *d_final_rnorm2,
    int *d_pcg_status,
    double *d_res_history,
    cudaStream_t stream)
{
    pcg_init_check_kernel<<<1, 1, 0, stream>>>(
        d_bnorm2, d_rnorm2, rel_tol, abs_tol, d_tol2, d_final_rnorm2, d_pcg_status, d_res_history);
}

void launch_pcg_alpha_update_kernel(
    int n_dofs,
    const int *d_pcg_status,
    const double *d_rz,
    const double *d_pAp,
    const double *d_p,
    const double *d_q,
    double *d_x,
    double *d_r_rec,
    cudaStream_t stream)
{
    if (n_dofs <= 0) return;
    pcg_alpha_update_kernel<<<(n_dofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_dofs, d_pcg_status, d_rz, d_pAp, d_p, d_q, d_x, d_r_rec);
}

void launch_pcg_subtract_residual_kernel(
    int n_dofs,
    const double *d_b,
    const double *d_Ax,
    double *d_r_true,
    cudaStream_t stream)
{
    if (n_dofs <= 0) return;
    pcg_subtract_residual_kernel<<<(n_dofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_dofs, d_b, d_Ax, d_r_true);
}

void launch_pcg_check_convergence_kernel(
    int iter,
    int max_hist,
    const double *d_true_rnorm2,
    const double *d_bnorm2,
    const double *d_tol2,
    double *d_final_rnorm2,
    int *d_pcg_status,
    double *d_res_history,
    cudaStream_t stream)
{
    pcg_check_convergence_kernel<<<1, 1, 0, stream>>>(
        iter, max_hist, d_true_rnorm2, d_bnorm2, d_tol2, d_final_rnorm2, d_pcg_status, d_res_history);
}

void launch_pcg_beta_update_kernel(
    int n_dofs,
    const int *d_pcg_status,
    const double *d_rz_new,
    double *d_rz,
    const double *d_z,
    double *d_p,
    cudaStream_t stream)
{
    if (n_dofs <= 0) return;
    pcg_beta_update_kernel<<<(n_dofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_dofs, d_pcg_status, d_rz_new, d_rz, d_z, d_p);
    pcg_commit_rz_kernel<<<1, 1, 0, stream>>>(d_pcg_status, d_rz_new, d_rz);
}

void launch_rbm_project_kernel(
    int n_dofs,
    int num_rbm,
    const double *d_rbm_basis,
    const double *d_coeffs,
    double *d_x,
    cudaStream_t stream)
{
    if (n_dofs <= 0 || num_rbm <= 0) return;
    rbm_project_kernel<<<(n_dofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_dofs, num_rbm, d_rbm_basis, d_coeffs, d_x);
}

void launch_device_csr_triple_f_mel_kernel(const MechDeviceCsrTriple &triple,
    const double *mx, const double *my, const double *mz, double *force, cudaStream_t stream)
{
    if (triple.n_mech_scalar_dofs > 0) {
        cudaMemsetAsync(force, 0, size_t(triple.n_mech_scalar_dofs) * 3 * sizeof(double), stream);
    }
    if (triple.n_rows == 0) return;
    const int blocks = 1 + (triple.n_rows - 1) / kBlockSize;
    quadrature_force_kernel<<<blocks, kBlockSize, 0, stream>>>(triple, mx, my, mz, force);
}

void launch_device_csr_triple_h_mel_kernel(const MechDeviceCsrTriple &triple,
    const double *mx, const double *my, const double *mz, const double *u,
    double *hx, double *hy, double *hz, double *energy, cudaStream_t stream)
{
    const size_t bytes = size_t(triple.n_parent_nodes) * sizeof(double);
    if (bytes > 0) {
        cudaMemsetAsync(hx, 0, bytes, stream);
        cudaMemsetAsync(hy, 0, bytes, stream);
        cudaMemsetAsync(hz, 0, bytes, stream);
    }
    if (energy) cudaMemsetAsync(energy, 0, sizeof(double), stream);
    if (triple.n_rows == 0) return;
    const int blocks = 1 + (triple.n_rows - 1) / kBlockSize;
    quadrature_response_kernel<false><<<blocks, kBlockSize, 0, stream>>>(triple, mx, my, mz, u, nullptr,
        hx, hy, hz, energy ? triple.d_row_energy : nullptr, MechanicalProjectionView{},
        nullptr, nullptr, nullptr, nullptr, false);
    if (energy) {
        sum_scalar_array_kernel<<<min(64, blocks), kBlockSize, 0, stream>>>(triple.n_rows, triple.d_row_energy, energy);
    }
}

void launch_assemble_krot_csr_kernel(
    const DeviceKrotTable &table,
    const MelQuadratureView &quadrature,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_roller_Q9_opt,
    const int *d_elem_lower_idx,
    int lower_nnz,
    double *d_lower_krot,
    const int *d_elem_full_idx,
    int full_nnz,
    double *d_full_krot,
    cudaStream_t stream)
{
    if (!table.enabled || table.n_fm_elems <= 0) return;
    if (d_lower_krot != nullptr && lower_nnz > 0) {
        cudaMemsetAsync(d_lower_krot, 0, static_cast<size_t>(lower_nnz) * sizeof(double), stream);
    }
    if (d_full_krot != nullptr && full_nnz > 0) {
        cudaMemsetAsync(d_full_krot, 0, static_cast<size_t>(full_nnz) * sizeof(double), stream);
    }
    assemble_krot_csr_kernel<<<1 + (table.n_fm_elems - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        table.n_fm_elems, table.d_scatter_offsets, table.d_rot_elems, quadrature,
        d_roller_Q9_opt, d_elem_lower_idx, d_elem_full_idx, d_mx, d_my, d_mz, d_lower_krot, d_full_krot);
}

void launch_apply_roller_transform_kernel(
    int n_nodes,
    const double *d_roller_Q9,
    bool transpose,
    const double *d_in,
    double *d_out,
    cudaStream_t stream)
{
    if (n_nodes <= 0 || d_roller_Q9 == nullptr) return;
    apply_roller_transform_kernel<<<(n_nodes + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_nodes, d_roller_Q9, transpose, d_in, d_out);
}

void launch_project_oblique_roller_vector_kernel(
    int n_sdofs,
    const double *d_roller_Q9,
    const uint8_t *d_lock_count,
    double *d_vec_io,
    cudaStream_t stream)
{
    if (n_sdofs <= 0 || d_roller_Q9 == nullptr || d_lock_count == nullptr) return;
    project_oblique_roller_vector_kernel<<<(n_sdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_sdofs, d_roller_Q9, d_lock_count, d_vec_io);
}

void launch_apply_dirichlet_values_kernel(
    int n_vdofs,
    const uint8_t *d_dir_mask,
    const double *d_u_dir,
    double *d_u_io,
    cudaStream_t stream)
{
    if (n_vdofs <= 0 || d_dir_mask == nullptr) return;
    apply_dirichlet_values_kernel<<<(n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_vdofs, d_dir_mask, d_u_dir, d_u_io);
}

void launch_lumped_mass_accel_kernel(
    int n_vdofs,
    const uint8_t *d_dir_mask,
    const double *d_lumped_mass,
    const double *d_rhs,
    double *d_a_out,
    cudaStream_t stream)
{
    if (n_vdofs <= 0) return;
    lumped_mass_accel_kernel<<<(n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_vdofs, d_dir_mask, d_lumped_mass, d_rhs, d_a_out);
}

void launch_elementwise_mul_kernel(
    int n,
    const double *d_a,
    const double *d_b,
    double *d_out,
    cudaStream_t stream)
{
    if (n <= 0) return;
    elementwise_mul_kernel<<<(n + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n, d_a, d_b, d_out);
}

void launch_evaluate_acoustic_drives_kernel(
    int n_vdofs,
    int n_drives,
    const double *d_drive_spatial_basis,
    const DeviceAcousticDriveSpec *d_specs,
    const double *d_tab_times,
    const double *d_tab_values,
    const double *d_static_load,
    bool has_static_load,
    double t_s,
    double *d_f_ext_out,
    cudaStream_t stream)
{
    if (n_vdofs <= 0) return;
    evaluate_acoustic_drives_kernel<<<(n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_vdofs, n_drives, d_drive_spatial_basis, d_specs, d_tab_times, d_tab_values,
        d_static_load, has_static_load, t_s, d_f_ext_out);
}

void launch_pml_rhs_correction_kernel(
    const DeviceAdeCfsPmlData &pml,
    const double *d_u,
    double *d_rhs_io,
    cudaStream_t stream)
{
    if (!pml.enabled || pml.n_pml_elems <= 0) return;
    pml_rhs_stress_corr_kernel<<<(pml.n_pml_elems + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        pml.n_pml_elems, pml.max_elem_dofs,
        pml.d_elem_ndofs, pml.d_elem_vdofs, pml.d_elem_q_offset, pml.d_elem_nq,
        pml.d_elem_C21, pml.d_q_dshape, pml.d_q_w_detJ, pml.d_q_kappa,
        pml.d_q_shape, pml.d_q_inertia, pml.d_p_v, pml.d_psi_q, d_u, d_rhs_io);
}

void launch_pml_advance_memory_kernel(
    const DeviceAdeCfsPmlData &pml,
    const double *d_u_prev,
    const double *d_u_curr,
    const double *d_v_prev,
    const double *d_v_curr,
    double dt_s,
    cudaStream_t stream)
{
    if (!pml.enabled || pml.n_pml_elems <= 0 || !(dt_s > 0.0)) return;
    pml_advance_psi_kernel<<<(pml.n_pml_elems + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        pml.n_pml_elems, pml.max_elem_dofs,
        pml.d_elem_ndofs, pml.d_elem_vdofs, pml.d_elem_q_offset, pml.d_elem_nq,
        pml.d_q_dshape, pml.d_q_d, pml.d_q_kappa, pml.d_q_alpha,
        d_u_prev, d_u_curr, d_v_prev, d_v_curr, pml.d_q_shape, dt_s, pml.d_psi_q, pml.d_p_v);
}

void launch_philox_fdt_noise_kernel(
    const DevicePhiloxFdtData &fdt,
    double dt_s,
    uint64_t step_counter,
    double *d_f_th_out,
    cudaStream_t stream)
{
    if (!fdt.enabled || fdt.n_elems <= 0) return;
    philox_fdt_noise_kernel<<<(fdt.n_elems + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        fdt.n_elems, fdt.max_elem_dofs,
        fdt.d_elem_ndofs, fdt.d_elem_vdofs, fdt.d_elem_q_offset, fdt.d_elem_nq,
        fdt.d_elem_mass_coeff, fdt.d_elem_L_kv, fdt.d_elem_has_kv,
        fdt.d_projected_offsets, fdt.d_projected_strains, fdt.d_q_shape, fdt.d_q_dshape, fdt.d_q_w_detJ,
        fdt.temperature_k, dt_s, fdt.rng_seed, step_counter, d_f_th_out);
}

void launch_central_diff_predict_kernel(
    int n_vdofs,
    const uint8_t *d_ess_mask,
    const double *d_u_dir,
    double dt_s,
    const double *d_u_n,
    const double *d_v_n,
    const double *d_a_n,
    double *d_v_half,
    double *d_u_next,
    cudaStream_t stream)
{
    if (n_vdofs <= 0) return;
    central_diff_predict_kernel<<<(n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_vdofs, d_ess_mask, d_u_dir, dt_s, d_u_n, d_v_n, d_a_n, d_v_half, d_u_next);
}

void launch_central_diff_correct_kernel(
    int n_vdofs,
    const uint8_t *d_ess_mask,
    double dt_s,
    const double *d_lumped_mass,
    const double *d_lumped_damp,
    const double *d_f_tot,
    const double *d_Ku_next,
    const double *d_v_half,
    double *d_a_next,
    double *d_v_next,
    cudaStream_t stream,
    const double *d_full_damping_velocity)
{
    if (n_vdofs <= 0) return;
    central_diff_correct_kernel<<<(n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_vdofs, d_ess_mask, dt_s, d_lumped_mass, d_lumped_damp, d_f_tot, d_Ku_next, d_v_half,
        d_full_damping_velocity, d_a_next, d_v_next);
}

void launch_central_diff_remainder_kernel(
    int n, const uint8_t *mask, double dt, const double *mass, const double *diagonal,
    const double *provisional, const double *damping_force, const double *v_half,
    double *acceleration, double *velocity, cudaStream_t stream)
{
    if (n <= 0) return;
    central_diff_remainder_kernel<<<(n + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n, mask, dt, mass, diagonal, provisional, damping_force, v_half, acceleration, velocity);
}

void launch_gen_alpha_predict_kernel(
    int n_vdofs,
    const uint8_t *d_ess_mask,
    const double *d_u_dir,
    double dt_s,
    double beta,
    double gamma,
    const double *d_u_n,
    const double *d_v_n,
    const double *d_a_n,
    double *d_u_pred,
    double *d_v_pred,
    double *d_a_pred,
    cudaStream_t stream)
{
    if (n_vdofs <= 0) return;
    gen_alpha_predict_kernel<<<(n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_vdofs, d_ess_mask, d_u_dir, dt_s, beta, gamma, d_u_n, d_v_n, d_a_n, d_u_pred, d_v_pred, d_a_pred);
}

void launch_gen_alpha_assemble_rhs_kernel(
    int n_vdofs,
    double one_minus_af,
    double af,
    double one_minus_am,
    double am,
    const double *d_f_next,
    const double *d_f_prev,
    const double *d_K_upred,
    const double *d_K_un,
    const double *d_D_vpred,
    const double *d_D_vn,
    const double *d_M_apred,
    const double *d_M_an,
    double *d_rhs_out,
    cudaStream_t stream)
{
    if (n_vdofs <= 0) return;
    gen_alpha_assemble_rhs_kernel<<<(n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_vdofs, one_minus_af, af, one_minus_am, am,
        d_f_next, d_f_prev, d_K_upred, d_K_un, d_D_vpred, d_D_vn, d_M_apred, d_M_an, d_rhs_out);
}

void launch_gen_alpha_correct_kernel(
    int n_vdofs,
    const uint8_t *d_ess_mask,
    const double *d_u_dir,
    double dt_s,
    double beta,
    double gamma,
    const double *d_u_pred,
    const double *d_v_pred,
    const double *d_a_pred,
    const double *d_du,
    double *d_u_next,
    double *d_v_next,
    double *d_a_next,
    cudaStream_t stream)
{
    if (n_vdofs <= 0) return;
    gen_alpha_correct_kernel<<<(n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_vdofs, d_ess_mask, d_u_dir, dt_s, beta, gamma, d_u_pred, d_v_pred, d_a_pred, d_du, d_u_next, d_v_next, d_a_next);
}

void launch_hermite_interpolate_u_kernel(
    int n_vdofs,
    double s,
    double dt_s,
    const double *d_u0,
    const double *d_v0,
    const double *d_u1,
    const double *d_v1,
    double *d_u_out,
    cudaStream_t stream)
{
    if (n_vdofs <= 0) return;
    hermite_interpolate_u_kernel<<<(n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_vdofs, s, dt_s, d_u0, d_v0, d_u1, d_v1, d_u_out);
}

void launch_hermite_interpolate_v_kernel(
    int n_vdofs,
    double s,
    double dt_s,
    const double *d_u0,
    const double *d_v0,
    const double *d_u1,
    const double *d_v1,
    double *d_v_out,
    cudaStream_t stream)
{
    if (n_vdofs <= 0) return;
    hermite_interpolate_v_kernel<<<(n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_vdofs, s, dt_s, d_u0, d_v0, d_u1, d_v1, d_v_out);
}

void launch_axpy_combine3_kernel(
    int n,
    double a,
    const double *d_x,
    double b,
    const double *d_y,
    double c,
    const double *d_z,
    double *d_out,
    cudaStream_t stream)
{
    if (n <= 0) return;
    axpy_combine3_kernel<<<(n + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n, a, d_x, b, d_y, c, d_z, d_out);
}

void launch_eval_barnett_omega_lat_kernel(
    const MelQuadratureView &quadrature,
    const double *d_v_mech,
    double *d_parent_omega_soa,
    double *d_parent_weight,
    cudaStream_t stream)
{
    const int np = quadrature.n_parent_nodes;
    if (np <= 0 || d_parent_omega_soa == nullptr || d_parent_weight == nullptr) return;
    cudaMemsetAsync(d_parent_omega_soa, 0, static_cast<size_t>(np) * 3u * sizeof(double), stream);
    cudaMemsetAsync(d_parent_weight, 0, static_cast<size_t>(np) * sizeof(double), stream);
    if (quadrature.n_rows <= 0 || d_v_mech == nullptr) return;
    double *om_x = d_parent_omega_soa;
    double *om_y = d_parent_omega_soa + np;
    double *om_z = d_parent_omega_soa + 2 * np;
    const int q_blocks = (quadrature.n_rows + kBlockSize - 1) / kBlockSize;
    barnett_omega_lat_accum_kernel<<<q_blocks, kBlockSize, 0, stream>>>(
        quadrature, d_v_mech, om_x, om_y, om_z, d_parent_weight);
    const int p_blocks = (np + kBlockSize - 1) / kBlockSize;
    barnett_omega_lat_normalize_kernel<<<p_blocks, kBlockSize, 0, stream>>>(
        np, om_x, om_y, om_z, d_parent_weight);
}

void launch_add_barnett_direct_torque_kernel(
    int n_nodes,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_parent_omega_soa,
    const double *d_alpha_node,
    double uniform_alpha,
    const uint8_t *d_active_mask,
    const uint8_t *d_frozen_mask,
    double *d_rhs_x,
    double *d_rhs_y,
    double *d_rhs_z,
    cudaStream_t stream)
{
    if (n_nodes <= 0 || d_parent_omega_soa == nullptr) return;
    const double *om_x = d_parent_omega_soa;
    const double *om_y = d_parent_omega_soa + n_nodes;
    const double *om_z = d_parent_omega_soa + 2 * n_nodes;
    add_barnett_direct_torque_kernel<<<(n_nodes + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_nodes, d_mx, d_my, d_mz, om_x, om_y, om_z,
        d_alpha_node, uniform_alpha, d_active_mask, d_frozen_mask,
        d_rhs_x, d_rhs_y, d_rhs_z);
}

void launch_accumulate_barnett_edh_rhs_kernel(
    const MelQuadratureView &quadrature,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_dm_dt_x,
    const double *d_dm_dt_y,
    const double *d_dm_dt_z,
    const double *d_v_opt,
    bool full_drag_in_lhs_damping,
    double *d_force_io,
    cudaStream_t stream)
{
    if (quadrature.n_rows <= 0 || d_force_io == nullptr || d_mx == nullptr) return;
    const int blocks = (quadrature.n_rows + kBlockSize - 1) / kBlockSize;
    accumulate_barnett_edh_rhs_kernel<<<blocks, kBlockSize, 0, stream>>>(
        quadrature, d_mx, d_my, d_mz, d_dm_dt_x, d_dm_dt_y, d_dm_dt_z,
        d_v_opt, full_drag_in_lhs_damping, d_force_io);
}

void launch_compute_dm_dt_fd_perp_kernel(
    int n_nodes,
    double inv_dt_s,
    const double *d_m_prev_x,
    const double *d_m_prev_y,
    const double *d_m_prev_z,
    const double *d_m_next_x,
    const double *d_m_next_y,
    const double *d_m_next_z,
    double *d_dm_dt_soa,
    cudaStream_t stream)
{
    if (n_nodes <= 0 || d_dm_dt_soa == nullptr) return;
    double *dx = d_dm_dt_soa;
    double *dy = d_dm_dt_soa + n_nodes;
    double *dz = d_dm_dt_soa + 2 * n_nodes;
    compute_dm_dt_fd_perp_kernel<<<(n_nodes + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_nodes, inv_dt_s, d_m_prev_x, d_m_prev_y, d_m_prev_z,
        d_m_next_x, d_m_next_y, d_m_next_z, dx, dy, dz);
}

void launch_update_max_pressure_residual_kernel(
    const double *d_num_norm,
    const double *d_bu_norm,
    const double *d_cp_norm,
    double *d_max_rel_io,
    cudaStream_t stream)
{
    if (d_num_norm == nullptr || d_bu_norm == nullptr || d_cp_norm == nullptr || d_max_rel_io == nullptr) return;
    update_max_pressure_residual_kernel<<<1, 1, 0, stream>>>(
        d_num_norm, d_bu_norm, d_cp_norm, d_max_rel_io);
}

void launch_reconstruct_mechanical_fields_kernel(
    const DeviceFieldReconData &recon,
    const MelQuadratureView &quadrature,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_u,
    const double *d_v,
    cudaStream_t stream,
    const double *d_p_opt,
    const double *d_dm_dt_x_opt,
    const double *d_dm_dt_y_opt,
    const double *d_dm_dt_z_opt,
    bool allow_barnett_edh)
{
    const int nv = recon.n_mech_vertices;
    if (nv <= 0) return;
    cudaMemsetAsync(recon.d_out_eps6, 0, static_cast<size_t>(nv) * 6u * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_sigma6, 0, static_cast<size_t>(nv) * 6u * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_eden_el, 0, static_cast<size_t>(nv) * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_eden_mel, 0, static_cast<size_t>(nv) * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_eden_kin, 0, static_cast<size_t>(nv) * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_omega3, 0, static_cast<size_t>(nv) * 3u * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_sigma_rot3, 0, static_cast<size_t>(nv) * 3u * sizeof(double), stream);
    if (recon.d_out_pressure != nullptr) {
        cudaMemsetAsync(recon.d_out_pressure, 0, static_cast<size_t>(nv) * sizeof(double), stream);
    }
    if (recon.d_out_omega_lat_dot3 != nullptr) {
        cudaMemsetAsync(recon.d_out_omega_lat_dot3, 0, static_cast<size_t>(nv) * 3u * sizeof(double), stream);
    }
    if (recon.d_out_sigma_edh3 != nullptr) {
        cudaMemsetAsync(recon.d_out_sigma_edh3, 0, static_cast<size_t>(nv) * 3u * sizeof(double), stream);
    }
    if (recon.d_out_gl_strain6 != nullptr) {
        cudaMemsetAsync(recon.d_out_gl_strain6, 0, static_cast<size_t>(nv) * 6u * sizeof(double), stream);
    }
    if (recon.d_out_pk2_stress6 != nullptr) {
        cudaMemsetAsync(recon.d_out_pk2_stress6, 0, static_cast<size_t>(nv) * 6u * sizeof(double), stream);
    }
    if (recon.d_out_pk1_stress9 != nullptr) {
        cudaMemsetAsync(recon.d_out_pk1_stress9, 0, static_cast<size_t>(nv) * 9u * sizeof(double), stream);
    }

    if (quadrature.n_rows == 0) return;
    const int blocks = 1 + (quadrature.n_rows - 1) / kBlockSize;
    quadrature_response_kernel<true><<<blocks, kBlockSize, 0, stream>>>(quadrature,
        d_mx, d_my, d_mz, d_u, d_v, nullptr, nullptr, nullptr, nullptr, recon,
        d_p_opt, d_dm_dt_x_opt, d_dm_dt_y_opt, d_dm_dt_z_opt, allow_barnett_edh);
}

namespace {

__global__ void eval_green_lagrange_elem_kernel(
    int n_elems,
    const KrotScatterOffset *__restrict__ offsets,
    MelQuadratureView grid,
    const double *__restrict__ d_u,
    const double *__restrict__ roller_Q9_opt,
    bool assemble_tangent,
    const int *__restrict__ elem_lower_csr_idx,
    const int *__restrict__ elem_full_csr_idx,
    double *__restrict__ d_r_int,
    double *__restrict__ d_diag_out4,
    double *__restrict__ d_lower_K,
    double *__restrict__ d_full_K)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_elems) return;

    const auto &mat = grid.d_materials[grid.d_elem_mat[e]];
    const int d0 = grid.d_elem_dof_offsets[e];
    const int nd = grid.d_elem_dof_offsets[e + 1] - d0;
    const int *sdofs = grid.d_scalar_dofs + d0;
    const int stride3 = 3 * nd;
    const int q_beg = grid.d_elem_q_offsets[e];
    const int q_end = grid.d_elem_coupling_end ? grid.d_elem_coupling_end[e] : grid.d_elem_q_offsets[e + 1];
    const int *lower_map = (assemble_tangent && elem_lower_csr_idx) ? (elem_lower_csr_idx + offsets[e].lower) : nullptr;
    const int *full_map = (assemble_tangent && elem_full_csr_idx) ? (elem_full_csr_idx + offsets[e].full) : nullptr;
    const bool is_gl = (mat.kinematics == FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE);

    double elem_psi = 0.0;
    double elem_min_j = 1.0e300;
    double elem_max_e = 0.0;

    for (int q = q_beg; q < q_end; ++q) {
        const double *dsh = grid.d_grad_xyz + static_cast<size_t>(3) * grid.d_q_grad_offsets[q];
        const double wJ = grid.d_q_weight[q];

        double gu[3][3]{{0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}};
        for (int a = 0; a < nd; ++a) {
            const int base = 3 * sdofs[a];
            const double ux = d_u[base + 0];
            const double uy = d_u[base + 1];
            const double uz = d_u[base + 2];
            const double gx = dsh[3 * a + 0];
            const double gy = dsh[3 * a + 1];
            const double gz = dsh[3 * a + 2];
            gu[0][0] += ux * gx; gu[0][1] += ux * gy; gu[0][2] += ux * gz;
            gu[1][0] += uy * gx; gu[1][1] += uy * gy; gu[1][2] += uy * gz;
            gu[2][0] += uz * gx; gu[2][1] += uz * gy; gu[2][2] += uz * gz;
        }

        DevGreenLagrangeEval gl{};
        if (is_gl) {
            if (!dev_eval_green_lagrange_point(gu, mat, assemble_tangent, gl)) {
                dev_atomic_min_double(d_diag_out4 + 1, gl.J);
                d_diag_out4[3] = 1.0;
                return;
            }
            if (gl.J < elem_min_j) elem_min_j = gl.J;
            if (gl.max_abs_e > elem_max_e) elem_max_e = gl.max_abs_e;
        } else {
            // Hybrid mesh linear small-strain element
            for (int i = 0; i < 3; ++i) {
                for (int j = 0; j < 3; ++j) gl.F[i][j] = (i == j) ? 1.0 : 0.0;
            }
            gl.J = 1.0;
            gl.E_voigt[0] = gu[0][0]; gl.E_voigt[1] = gu[1][1]; gl.E_voigt[2] = gu[2][2];
            gl.E_voigt[3] = gu[1][2] + gu[2][1];
            gl.E_voigt[4] = gu[0][2] + gu[2][0];
            gl.E_voigt[5] = gu[0][1] + gu[1][0];
            for (int r = 0; r < 6; ++r) gl.S_voigt[r] = 0.0;
            int upper = 0;
            for (int r = 0; r < 6; ++r) {
                for (int c = r; c < 6; ++c, ++upper) {
                    const double crc = mat.C21[upper];
                    gl.S_voigt[r] += crc * gl.E_voigt[c];
                    if (r != c) gl.S_voigt[c] += crc * gl.E_voigt[r];
                    if (assemble_tangent) {
                        gl.D_voigt[r][c] = crc;
                        gl.D_voigt[c][r] = crc;
                    }
                }
            }
            for (int i = 0; i < 3; ++i)
                for (int j = 0; j < 3; ++j) gl.S_mat[i][j] = 0.0; // No geometric stiffness for small strain
            gl.P_row9[0] = gl.S_voigt[0]; gl.P_row9[1] = gl.S_voigt[5]; gl.P_row9[2] = gl.S_voigt[4];
            gl.P_row9[3] = gl.S_voigt[5]; gl.P_row9[4] = gl.S_voigt[1]; gl.P_row9[5] = gl.S_voigt[3];
            gl.P_row9[6] = gl.S_voigt[4]; gl.P_row9[7] = gl.S_voigt[3]; gl.P_row9[8] = gl.S_voigt[2];
            double psi2 = 0.0;
            for (int r = 0; r < 6; ++r) psi2 += gl.E_voigt[r] * gl.S_voigt[r];
            gl.psi = 0.5 * psi2;
            if (1.0 < elem_min_j) elem_min_j = 1.0;
        }
        elem_psi += wJ * gl.psi;

        // Scatter internal force R_int[3*sdofs[a] + i] += wJ * sum_K P_{iK} * dN_a/dX_K
        if (d_r_int != nullptr) {
            for (int a = 0; a < nd; ++a) {
                const int base = 3 * sdofs[a];
                const double gx = dsh[3 * a + 0];
                const double gy = dsh[3 * a + 1];
                const double gz = dsh[3 * a + 2];
                for (int i = 0; i < 3; ++i) {
                    const double fi = wJ * (
                        gl.P_row9[3 * i + 0] * gx +
                        gl.P_row9[3 * i + 1] * gy +
                        gl.P_row9[3 * i + 2] * gz);
                    atomicAdd(d_r_int + base + i, fi);
                }
            }
        }

        if (assemble_tangent && (d_lower_K != nullptr || d_full_K != nullptr)) {
            for (int a = 0; a < nd; ++a) {
                const double *Qa = roller_Q9_opt ? (roller_Q9_opt + static_cast<size_t>(sdofs[a]) * 9) : nullptr;
                const double gax = dsh[3 * a + 0];
                const double gay = dsh[3 * a + 1];
                const double gaz = dsh[3 * a + 2];

                double BLa_lab[6][3];
                for (int i = 0; i < 3; ++i) {
                    BLa_lab[0][i] = gl.F[i][0] * gax;
                    BLa_lab[1][i] = gl.F[i][1] * gay;
                    BLa_lab[2][i] = gl.F[i][2] * gaz;
                    BLa_lab[3][i] = gl.F[i][1] * gaz + gl.F[i][2] * gay;
                    BLa_lab[4][i] = gl.F[i][0] * gaz + gl.F[i][2] * gax;
                    BLa_lab[5][i] = gl.F[i][0] * gay + gl.F[i][1] * gax;
                }
                double BLa[6][3];
                if (Qa != nullptr) {
                    for (int r = 0; r < 6; ++r) {
                        for (int ca = 0; ca < 3; ++ca) {
                            BLa[r][ca] =
                                BLa_lab[r][0] * Qa[ca * 3 + 0] +
                                BLa_lab[r][1] * Qa[ca * 3 + 1] +
                                BLa_lab[r][2] * Qa[ca * 3 + 2];
                        }
                    }
                } else {
                    for (int r = 0; r < 6; ++r)
                        for (int ca = 0; ca < 3; ++ca) BLa[r][ca] = BLa_lab[r][ca];
                }

                double DBLa[6][3];
                for (int r = 0; r < 6; ++r) {
                    for (int ca = 0; ca < 3; ++ca) {
                        double s = 0.0;
                        for (int k = 0; k < 6; ++k) s += gl.D_voigt[r][k] * BLa[k][ca];
                        DBLa[r][ca] = wJ * s;
                    }
                }
                const double sga0 = wJ * (gl.S_mat[0][0] * gax + gl.S_mat[0][1] * gay + gl.S_mat[0][2] * gaz);
                const double sga1 = wJ * (gl.S_mat[1][0] * gax + gl.S_mat[1][1] * gay + gl.S_mat[1][2] * gaz);
                const double sga2 = wJ * (gl.S_mat[2][0] * gax + gl.S_mat[2][1] * gay + gl.S_mat[2][2] * gaz);

                for (int b = 0; b < nd; ++b) {
                    const double *Qb = roller_Q9_opt ? (roller_Q9_opt + static_cast<size_t>(sdofs[b]) * 9) : nullptr;
                    const double gbx = dsh[3 * b + 0];
                    const double gby = dsh[3 * b + 1];
                    const double gbz = dsh[3 * b + 2];

                    double BLb_lab[6][3];
                    for (int i = 0; i < 3; ++i) {
                        BLb_lab[0][i] = gl.F[i][0] * gbx;
                        BLb_lab[1][i] = gl.F[i][1] * gby;
                        BLb_lab[2][i] = gl.F[i][2] * gbz;
                        BLb_lab[3][i] = gl.F[i][1] * gbz + gl.F[i][2] * gby;
                        BLb_lab[4][i] = gl.F[i][0] * gbz + gl.F[i][2] * gbx;
                        BLb_lab[5][i] = gl.F[i][0] * gby + gl.F[i][1] * gbx;
                    }
                    double BLb[6][3];
                    if (Qb != nullptr) {
                        for (int r = 0; r < 6; ++r) {
                            for (int cb = 0; cb < 3; ++cb) {
                                BLb[r][cb] =
                                    BLb_lab[r][0] * Qb[cb * 3 + 0] +
                                    BLb_lab[r][1] * Qb[cb * 3 + 1] +
                                    BLb_lab[r][2] * Qb[cb * 3 + 2];
                            }
                        }
                    } else {
                        for (int r = 0; r < 6; ++r)
                            for (int cb = 0; cb < 3; ++cb) BLb[r][cb] = BLb_lab[r][cb];
                    }

                    const double kg_ba = sga0 * gbx + sga1 * gby + sga2 * gbz;

                    for (int ca = 0; ca < 3; ++ca) {
                        for (int cb = 0; cb < 3; ++cb) {
                            double val = 0.0;
                            for (int r = 0; r < 6; ++r) val += BLb[r][cb] * DBLa[r][ca];
                            if (is_gl) {
                                double qba = (cb == ca) ? 1.0 : 0.0;
                                if (Qa != nullptr && Qb != nullptr) {
                                    qba = Qb[cb * 3 + 0] * Qa[ca * 3 + 0] +
                                          Qb[cb * 3 + 1] * Qa[ca * 3 + 1] +
                                          Qb[cb * 3 + 2] * Qa[ca * 3 + 2];
                                } else if (Qb != nullptr) {
                                    qba = Qb[cb * 3 + ca];
                                } else if (Qa != nullptr) {
                                    qba = Qa[ca * 3 + cb];
                                }
                                val += kg_ba * qba;
                            }
                            const int row = 3 * b + cb;
                            const int col = 3 * a + ca;
                            const bool global_lower = sdofs[b] > sdofs[a] || (sdofs[b] == sdofs[a] && cb >= ca);
                            if (d_lower_K != nullptr && lower_map != nullptr && global_lower) {
                                const int lidx = lower_map[krot_lower_pair(row, col)];
                                if (lidx >= 0) atomicAdd(&d_lower_K[lidx], val);
                            }
                            if (d_full_K != nullptr && full_map != nullptr) {
                                const int fidx = full_map[static_cast<size_t>(row) * stride3 + col];
                                if (fidx >= 0) atomicAdd(&d_full_K[fidx], val);
                            }
                        }
                    }
                }
            }
        }
    }

    if (d_diag_out4 != nullptr) {
        atomicAdd(d_diag_out4 + 0, elem_psi);
        if (elem_min_j < 1.0e299) dev_atomic_min_double(d_diag_out4 + 1, elem_min_j);
        dev_atomic_max_double(d_diag_out4 + 2, elem_max_e);
    }
}

__global__ void compute_dirichlet_increment_kernel(
    int n_vdofs,
    const uint8_t *__restrict__ d_dir_mask,
    const double *__restrict__ d_u_dir,
    double alpha,
    const double *__restrict__ d_u_curr,
    double *__restrict__ d_du_ess_out,
    double *__restrict__ d_bc_err_max_out)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_vdofs) return;
    if (d_dir_mask[i] != 0u) {
        const double diff = alpha * d_u_dir[i] - d_u_curr[i];
        d_du_ess_out[i] = diff;
        if (d_bc_err_max_out != nullptr) {
            dev_atomic_max_double(d_bc_err_max_out, fabs(diff));
        }
    } else {
        d_du_ess_out[i] = 0.0;
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 7. Track B1 Piezoelectric GPU Kernels (Dirichlet V(t), Combine, Field Recon)
// ─────────────────────────────────────────────────────────────────────────────

__device__ __forceinline__ double dev_eval_piezo_envelope(
    const DevicePiezoElectricBcSpec &spec,
    const double *tab_times,
    const double *tab_values,
    double t_s)
{
    switch (spec.env_kind) {
        case 0u: return 1.0;
        case 1u: return spec.env_params[0];
        case 2u:
            return spec.env_params[0] * sin(2.0 * kPi * spec.env_params[1] * t_s + spec.env_params[2]) +
                   spec.env_params[3];
        case 3u:
            return (t_s >= spec.env_params[1] && t_s <= spec.env_params[2]) ? spec.env_params[0] : 0.0;
        case 5u: {
            const double x = 2.0 * spec.env_params[2] * (t_s - spec.env_params[1]);
            const double s = (fabs(x) < 1.0e-12) ? 1.0 : (sin(kPi * x) / (kPi * x));
            return spec.env_params[0] * s + spec.env_params[3];
        }
        case 4u:
        case 6u: {
            if (spec.tab_count <= 0 || tab_times == nullptr || tab_values == nullptr) return 0.0;
            const double *ts = tab_times + spec.tab_offset;
            const double *vs = tab_values + spec.tab_offset;
            const int n = spec.tab_count;
            if (t_s < ts[0]) return (spec.extrap_mode == 1u) ? vs[0] : 0.0;
            if (t_s > ts[n - 1]) return (spec.extrap_mode == 1u) ? vs[n - 1] : 0.0;
            if (t_s == ts[n - 1]) return vs[n - 1];
            int lo = 0, hi = n - 1;
            while (hi - lo > 1) {
                const int mid = (lo + hi) >> 1;
                if (ts[mid] <= t_s) lo = mid; else hi = mid;
            }
            if (spec.interp_mode == 1u) return vs[lo];
            const double dt = ts[hi] - ts[lo];
            const double a = (dt > 0.0) ? ((t_s - ts[lo]) / dt) : 0.0;
            return (1.0 - a) * vs[lo] + a * vs[hi];
        }
        default:
            return 1.0;
    }
}

__global__ void evaluate_piezo_dirichlet_kernel(
    int n_phi_cond,
    const uint8_t *__restrict__ phi_ess_mask,
    const int *__restrict__ phi_ess_bc_owner,
    const double *__restrict__ phi_ess_weight,
    int n_elec_bcs,
    const DevicePiezoElectricBcSpec *__restrict__ specs,
    const double *__restrict__ tab_times,
    const double *__restrict__ tab_values,
    double t_s,
    double *__restrict__ phi_dir_out)
{
    const int a = blockIdx.x * blockDim.x + threadIdx.x;
    if (a >= n_phi_cond) return;
    if (phi_ess_mask[a] == 0u) {
        phi_dir_out[a] = 0.0;
        return;
    }
    const int owner = phi_ess_bc_owner[a];
    if (owner < 0 || owner >= n_elec_bcs || specs == nullptr) {
        phi_dir_out[a] = 0.0;
        return;
    }
    const DevicePiezoElectricBcSpec &spec = specs[owner];
    if (spec.kind == FULLMAG_FEM_ELECTRIC_BC_GROUNDED ||
        spec.kind == FULLMAG_FEM_ELECTRIC_BC_OPEN_CIRCUIT ||
        spec.kind == FULLMAG_FEM_ELECTRIC_BC_FLOATING_ELECTRODE) {
        phi_dir_out[a] = 0.0;
        return;
    }
    const double env = dev_eval_piezo_envelope(spec, tab_times, tab_values, t_s);
    double v = 0.0;
    if (spec.kind == FULLMAG_FEM_ELECTRIC_BC_DIRICHLET_POTENTIAL) {
        if (spec.freq_hz != 0.0 || spec.phase_rad != 0.0) {
            v = spec.voltage_v * env * cos(2.0 * kPi * spec.freq_hz * t_s + spec.phase_rad);
        } else {
            v = spec.voltage_v * env;
        }
    } else if (spec.kind == FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE) {
        v = spec.voltage_v * env * cos(2.0 * kPi * spec.freq_hz * t_s + spec.phase_rad);
    }
    phi_dir_out[a] = v * phi_ess_weight[a];
}

__global__ void combine_piezo_potential_kernel(
    int n_phi_cond,
    const uint8_t *__restrict__ phi_ess_mask,
    double s_phi_scale,
    const double *__restrict__ phi_tilde_free,
    const double *__restrict__ phi_dir,
    double *__restrict__ phi_out)
{
    const int a = blockIdx.x * blockDim.x + threadIdx.x;
    if (a >= n_phi_cond) return;
    phi_out[a] = (phi_ess_mask[a] != 0u)
        ? ((phi_dir != nullptr) ? phi_dir[a] : 0.0)
        : (s_phi_scale * phi_tilde_free[a]);
}

__global__ void reconstruct_piezo_vertex_phi_kernel(
    int n_mech_vertices,
    const int *__restrict__ vertex_to_cond,
    const double *__restrict__ phi_cond,
    double *__restrict__ out_phi_e)
{
    const int mv = blockIdx.x * blockDim.x + threadIdx.x;
    if (mv >= n_mech_vertices) return;
    const int c = vertex_to_cond[mv];
    out_phi_e[mv] = (c >= 0 && phi_cond != nullptr) ? phi_cond[c] : 0.0;
}

__global__ void reconstruct_piezo_quadrature_kernel(
    int n_piezo_rows,
    const DevicePiezoMaterial *__restrict__ materials,
    const int *__restrict__ q_elem,
    const int *__restrict__ elem_mat,
    const int *__restrict__ elem_vert_offsets,
    const int *__restrict__ elem_verts,
    const int *__restrict__ elem_u_dof_offsets,
    const int *__restrict__ elem_u_sdofs,
    const int *__restrict__ elem_phi_dof_offsets,
    const int *__restrict__ elem_phi_cond_dofs,
    const int *__restrict__ q_shape_offsets,
    const int *__restrict__ q_u_grad_offsets,
    const int *__restrict__ q_phi_grad_offsets,
    const double *__restrict__ q_vert_shape,
    const double *__restrict__ q_u_grad,
    const double *__restrict__ q_phi_grad,
    const double *__restrict__ q_weight,
    const double *__restrict__ vertex_inv_piezo_vol,
    const double *__restrict__ vertex_inv_mech_vol,
    const double *__restrict__ d_u,
    const double *__restrict__ d_phi_cond,
    double *__restrict__ out_e_field3,
    double *__restrict__ out_d_field3,
    double *__restrict__ out_sigma6_accum)
{
    const int q = blockIdx.x * blockDim.x + threadIdx.x;
    if (q >= n_piezo_rows) return;
    const int pe = q_elem[q];
    const DevicePiezoMaterial &pm = materials[elem_mat[pe]];
    const double w = q_weight[q];

    // 1. Evaluate grad(phi_e) and E = -grad(phi_e)
    const int p0 = elem_phi_dof_offsets[pe];
    const int p1 = elem_phi_dof_offsets[pe + 1];
    const double *pgrad = q_phi_grad + static_cast<size_t>(3) * q_phi_grad_offsets[q];
    double gphi[3] = {0.0, 0.0, 0.0};
    for (int j = p0; j < p1; ++j) {
        const int cd = elem_phi_cond_dofs[j];
        if (cd < 0) continue;
        const double pv = d_phi_cond[cd];
        const double *g = pgrad + 3 * (j - p0);
        gphi[0] += pv * g[0];
        gphi[1] += pv * g[1];
        gphi[2] += pv * g[2];
    }
    const double E_vec[3] = {-gphi[0], -gphi[1], -gphi[2]};

    // 2. Evaluate engineering strain eps_voigt = [e11, e22, e33, 2*e23, 2*e13, 2*e12]
    const int u0 = elem_u_dof_offsets[pe];
    const int u1 = elem_u_dof_offsets[pe + 1];
    const double *ugrad = q_u_grad + static_cast<size_t>(3) * q_u_grad_offsets[q];
    double gu[3][3] = {{0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}};
    for (int j = u0; j < u1; ++j) {
        const int dof = 3 * elem_u_sdofs[j];
        const double *g = ugrad + 3 * (j - u0);
        for (int c = 0; c < 3; ++c) {
            const double uc = d_u[dof + c];
            gu[c][0] += uc * g[0];
            gu[c][1] += uc * g[1];
            gu[c][2] += uc * g[2];
        }
    }
    const double eps_voigt[6] = {
        gu[0][0], gu[1][1], gu[2][2],
        gu[1][2] + gu[2][1],
        gu[0][2] + gu[2][0],
        gu[0][1] + gu[1][0],
    };

    // 3. Electric displacement D_i = e_{iM} eps_M + eps^S_{ij} E_j
    double D_vec[3] = {0.0, 0.0, 0.0};
    for (int i = 0; i < 3; ++i) {
        double s = 0.0;
        for (int m = 0; m < 6; ++m) s += pm.e_voigt[i * 6 + m] * eps_voigt[m];
        for (int j = 0; j < 3; ++j) s += pm.eps_s[i * 3 + j] * E_vec[j];
        D_vec[i] = s;
    }

    // 4. Piezoelectric stress contribution sigma_piezo_M = +e_{kM} grad_k(phi_e) = -e_{kM} E_k
    double sig_piezo[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    for (int m = 0; m < 6; ++m) {
        sig_piezo[m] =
            pm.e_voigt[0 * 6 + m] * gphi[0] +
            pm.e_voigt[1 * 6 + m] * gphi[1] +
            pm.e_voigt[2 * 6 + m] * gphi[2];
    }

    // 5. Volume-weighted nodal projection onto mechanical vertices
    const int v0 = elem_vert_offsets[pe];
    const int v1 = elem_vert_offsets[pe + 1];
    const double *psi = q_vert_shape + q_shape_offsets[q];
    for (int a = v0; a < v1; ++a) {
        const double wa = w * psi[a - v0];
        const size_t mv = static_cast<size_t>(elem_verts[a]);
        const double inv_pv = vertex_inv_piezo_vol[mv];
        if (inv_pv > 0.0) {
            const double sp = wa * inv_pv;
            if (out_e_field3 != nullptr) {
                atomicAdd(out_e_field3 + 3 * mv + 0, sp * E_vec[0]);
                atomicAdd(out_e_field3 + 3 * mv + 1, sp * E_vec[1]);
                atomicAdd(out_e_field3 + 3 * mv + 2, sp * E_vec[2]);
            }
            if (out_d_field3 != nullptr) {
                atomicAdd(out_d_field3 + 3 * mv + 0, sp * D_vec[0]);
                atomicAdd(out_d_field3 + 3 * mv + 1, sp * D_vec[1]);
                atomicAdd(out_d_field3 + 3 * mv + 2, sp * D_vec[2]);
            }
        }
        if (out_sigma6_accum != nullptr) {
            const double inv_mv = vertex_inv_mech_vol[mv];
            if (inv_mv > 0.0) {
                const double sm = wa * inv_mv;
                for (int m = 0; m < 6; ++m) {
                    atomicAdd(out_sigma6_accum + 6 * mv + m, sm * sig_piezo[m]);
                }
            }
        }
    }
}

} // namespace

void launch_eval_green_lagrange_residual_and_tangent_kernel(
    const DeviceNonlinearTable &table,
    const MelQuadratureView &quadrature,
    const double *d_u,
    const double *d_roller_Q9_opt,
    bool assemble_tangent,
    double *d_r_int_io,
    double *d_diag_out4,
    const int *d_elem_lower_idx,
    double *d_lower_K_io,
    const int *d_elem_full_idx,
    double *d_full_K_io,
    cudaStream_t stream)
{
    if (!table.enabled || table.n_elems <= 0) return;
    const int blocks = (table.n_elems + kBlockSize - 1) / kBlockSize;
    eval_green_lagrange_elem_kernel<<<blocks, kBlockSize, 0, stream>>>(
        table.n_elems, table.d_scatter_offsets, quadrature, d_u, d_roller_Q9_opt,
        assemble_tangent, d_elem_lower_idx, d_elem_full_idx,
        d_r_int_io, d_diag_out4, d_lower_K_io, d_full_K_io);
}

void launch_compute_dirichlet_increment_kernel(
    int n_vdofs,
    const uint8_t *d_dir_mask,
    const double *d_u_dir,
    double alpha,
    const double *d_u_curr,
    double *d_du_ess_out,
    double *d_bc_err_max_out,
    cudaStream_t stream)
{
    if (n_vdofs <= 0) return;
    const int blocks = (n_vdofs + kBlockSize - 1) / kBlockSize;
    compute_dirichlet_increment_kernel<<<blocks, kBlockSize, 0, stream>>>(
        n_vdofs, d_dir_mask, d_u_dir, alpha, d_u_curr, d_du_ess_out, d_bc_err_max_out);
}

void launch_evaluate_piezo_dirichlet_kernel(
    int n_phi_cond,
    const uint8_t *d_phi_ess_mask,
    const int *d_phi_ess_bc_owner,
    const double *d_phi_ess_weight,
    int n_elec_bcs,
    const DevicePiezoElectricBcSpec *d_specs,
    const double *d_tab_times,
    const double *d_tab_values,
    double t_s,
    double *d_phi_dir_out,
    cudaStream_t stream)
{
    if (n_phi_cond <= 0 || d_phi_dir_out == nullptr) return;
    evaluate_piezo_dirichlet_kernel<<<(n_phi_cond + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_phi_cond, d_phi_ess_mask, d_phi_ess_bc_owner, d_phi_ess_weight,
        n_elec_bcs, d_specs, d_tab_times, d_tab_values, t_s, d_phi_dir_out);
}

void launch_combine_piezo_potential_kernel(
    int n_phi_cond,
    const uint8_t *d_phi_ess_mask,
    double s_phi_scale,
    const double *d_phi_tilde_free,
    const double *d_phi_dir,
    double *d_phi_out,
    cudaStream_t stream)
{
    if (n_phi_cond <= 0 || d_phi_out == nullptr) return;
    combine_piezo_potential_kernel<<<(n_phi_cond + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_phi_cond, d_phi_ess_mask, s_phi_scale, d_phi_tilde_free, d_phi_dir, d_phi_out);
}

void launch_reconstruct_piezo_fields_kernel(
    const DevicePiezoReconTable &table,
    const double *d_u,
    const double *d_phi_cond,
    double *d_out_phi_e,
    double *d_out_e_field3,
    double *d_out_d_field3,
    double *d_out_sigma6_accum,
    cudaStream_t stream)
{
    const int nv = table.n_mech_vertices;
    if (nv <= 0) return;
    if (d_out_phi_e != nullptr) {
        reconstruct_piezo_vertex_phi_kernel<<<(nv + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
            nv, table.d_vertex_to_cond, d_phi_cond, d_out_phi_e);
    }
    if (d_out_e_field3 != nullptr) {
        cudaMemsetAsync(d_out_e_field3, 0, static_cast<size_t>(nv) * 3u * sizeof(double), stream);
    }
    if (d_out_d_field3 != nullptr) {
        cudaMemsetAsync(d_out_d_field3, 0, static_cast<size_t>(nv) * 3u * sizeof(double), stream);
    }
    if (table.n_piezo_rows <= 0 || d_u == nullptr || d_phi_cond == nullptr) return;
    const int blocks = (table.n_piezo_rows + kBlockSize - 1) / kBlockSize;
    reconstruct_piezo_quadrature_kernel<<<blocks, kBlockSize, 0, stream>>>(
        table.n_piezo_rows,
        table.d_materials,
        table.d_q_elem,
        table.d_elem_mat,
        table.d_elem_vert_offsets,
        table.d_elem_verts,
        table.d_elem_u_dof_offsets,
        table.d_elem_u_sdofs,
        table.d_elem_phi_dof_offsets,
        table.d_elem_phi_cond_dofs,
        table.d_q_shape_offsets,
        table.d_q_u_grad_offsets,
        table.d_q_phi_grad_offsets,
        table.d_q_vert_shape,
        table.d_q_u_grad,
        table.d_q_phi_grad,
        table.d_q_weight,
        table.d_vertex_inv_piezo_vol,
        table.d_vertex_inv_mech_vol,
        d_u,
        d_phi_cond,
        d_out_e_field3,
        d_out_d_field3,
        d_out_sigma6_accum);
}

} // namespace fullmag::fem
