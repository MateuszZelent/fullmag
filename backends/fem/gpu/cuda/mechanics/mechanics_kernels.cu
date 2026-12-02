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
    const double m_lab[3],
    double g[3],
    double H[3][3])
{
    g[0] = g[1] = g[2] = 0.0;
    for (int i = 0; i < 3; ++i) for (int j = 0; j < 3; ++j) H[i][j] = 0.0;

    if (mat.ku1 != 0.0 || mat.ku2 != 0.0) {
        const double s = dev_dot3(m_lab, mat.easy_axis);
        const double de_ds = -2.0 * mat.ku1 * s - 4.0 * mat.ku2 * s * (1.0 - s * s);
        const double d2e_ds2 = -2.0 * mat.ku1 - 4.0 * mat.ku2 * (1.0 - 3.0 * s * s);
        for (int i = 0; i < 3; ++i) {
            g[i] += de_ds * mat.easy_axis[i];
            for (int j = 0; j < 3; ++j) {
                H[i][j] += d2e_ds2 * mat.easy_axis[i] * mat.easy_axis[j];
            }
        }
    }
    if (mat.kc1 != 0.0) {
        double mc[3];
        dev_mat3_t_vec(mat.R_cryst_to_lab, m_lab, mc);
        const double x2 = mc[0] * mc[0], y2 = mc[1] * mc[1], z2 = mc[2] * mc[2];
        const double gc[3] = {
            2.0 * mat.kc1 * mc[0] * (y2 + z2),
            2.0 * mat.kc1 * mc[1] * (z2 + x2),
            2.0 * mat.kc1 * mc[2] * (x2 + y2),
        };
        double hc[3][3] = {
            {2.0 * mat.kc1 * (y2 + z2), 4.0 * mat.kc1 * mc[0] * mc[1], 4.0 * mat.kc1 * mc[0] * mc[2]},
            {4.0 * mat.kc1 * mc[0] * mc[1], 2.0 * mat.kc1 * (z2 + x2), 4.0 * mat.kc1 * mc[1] * mc[2]},
            {4.0 * mat.kc1 * mc[0] * mc[2], 4.0 * mat.kc1 * mc[1] * mc[2], 2.0 * mat.kc1 * (x2 + y2)},
        };
        double gl[3];
        dev_mat3_vec(mat.R_cryst_to_lab, gc, gl);
        for (int i = 0; i < 3; ++i) g[i] += gl[i];
        double tmp[3][3];
        for (int i = 0; i < 3; ++i) {
            for (int j = 0; j < 3; ++j) {
                tmp[i][j] = mat.R_cryst_to_lab[i * 3 + 0] * hc[0][j] +
                            mat.R_cryst_to_lab[i * 3 + 1] * hc[1][j] +
                            mat.R_cryst_to_lab[i * 3 + 2] * hc[2][j];
            }
        }
        for (int i = 0; i < 3; ++i) {
            for (int j = 0; j < 3; ++j) {
                H[i][j] += tmp[i][0] * mat.R_cryst_to_lab[j * 3 + 0] +
                           tmp[i][1] * mat.R_cryst_to_lab[j * 3 + 1] +
                           tmp[i][2] * mat.R_cryst_to_lab[j * 3 + 2];
            }
        }
    }
}

__device__ __forceinline__ void dev_eval_melcher_rot(
    const DeviceMelMaterial &mat,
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

    if (mat.include_rotation == 0u || (mat.ku1 == 0.0 && mat.ku2 == 0.0 && mat.kc1 == 0.0)) {
        return;
    }
    double g[3], H[3][3];
    dev_eval_anisotropy_derivs(mat, m_lab, g, H);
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
    if (mat.ku2 != 0.0) {
        const double s = dev_dot3(m_lab, mat.easy_axis);
        const double ve = dev_dot3(d1m, mat.easy_axis);
        const double c = 12.0 * mat.ku2 * s * ve * ve;
        for (int p = 0; p < 3; ++p) d3[p] += c * mat.easy_axis[p];
    }
    if (mat.kc1 != 0.0) {
        double mc[3], vc[3];
        dev_mat3_t_vec(mat.R_cryst_to_lab, m_lab, mc);
        dev_mat3_t_vec(mat.R_cryst_to_lab, d1m, vc);
        const double gc3[3] = {
            2.0 * mat.kc1 * (mc[0] * (vc[1] * vc[1] + vc[2] * vc[2]) + 2.0 * vc[0] * (vc[1] * mc[1] + vc[2] * mc[2])),
            2.0 * mat.kc1 * (mc[1] * (vc[2] * vc[2] + vc[0] * vc[0]) + 2.0 * vc[1] * (vc[2] * mc[2] + vc[0] * mc[0])),
            2.0 * mat.kc1 * (mc[2] * (vc[0] * vc[0] + vc[1] * vc[1]) + 2.0 * vc[2] * (vc[0] * mc[0] + vc[1] * mc[1])),
        };
        double gl3[3];
        dev_mat3_vec(mat.R_cryst_to_lab, gc3, gl3);
        for (int p = 0; p < 3; ++p) d3[p] += gl3[p];
    }
    for (int p = 0; p < 3; ++p) {
        out_neg_de_dm[p] = -(h_d1m[p] + t_x_g[p] + 0.5 * h_d2m[p] + 0.5 * t_x_t_x_g[p] + t_x_hd1m[p] + d3[p]);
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
    if (spec.drive_kind == 1u) {
        // IdtSurfaceTraction: .cos(2*pi*f*t + phi) * env(t) (Audit #2 §6 mandatory .cos()!)
        const double env = dev_eval_envelope(spec, tab_times, tab_values, t_s);
        return cos(2.0 * kPi * spec.freq_hz * t_s + spec.phase_rad) * env;
    }
    if (spec.drive_kind == 2u) {
        // PicosecondLaserStrain with tau_rise_s AND tau_cool_s!
        const double dt = t_s - spec.t0_s;
        if (dt <= 0.0) return 0.0;
        const double rise = (spec.tau_rise_s > 0.0) ? (1.0 - exp(-dt / spec.tau_rise_s)) : 1.0;
        const double cool = (spec.tau_cool_s > 0.0) ? exp(-dt / spec.tau_cool_s) : 1.0;
        return rise * cool;
    }
    if (spec.drive_kind == 3u) {
        // HarmonicSurfaceTraction: real-phasor time-domain harmonic
        return (spec.freq_hz > 0.0) ? cos(2.0 * kPi * spec.freq_hz * t_s + spec.phase_rad) : 1.0;
    }
    return 1.0;
}

// ─────────────────────────────────────────────────────────────────────────────
// 1. CSR Assembly, Dirichlet Masking & Sync-Free PCG Kernels
// ─────────────────────────────────────────────────────────────────────────────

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

__global__ void apply_pinned_dirichlet_csr_kernel(
    int n_dofs,
    const int *__restrict__ offsets,
    const int *__restrict__ columns,
    const uint8_t *__restrict__ pinned_mask,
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
            val[p] = (row == col) ? 1.0 : 0.0;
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
// 2. DeviceCsrTriple Kernels (STRICTLY WITHOUT w_a nodal volume factor in f_mel!)
// ─────────────────────────────────────────────────────────────────────────────

__global__ void csr_triple_eval_sigma_kernel(
    int n_rows,
    const int *__restrict__ row_parent_node,
    const int *__restrict__ row_mat_idx,
    const DeviceMelMaterial *__restrict__ materials,
    const double *__restrict__ d_mx,
    const double *__restrict__ d_my,
    const double *__restrict__ d_mz,
    bool skip_rotation,
    double *__restrict__ d_row_sigma9)
{
    const int r = blockIdx.x * blockDim.x + threadIdx.x;
    if (r >= n_rows) return;
    const int p = row_parent_node[r];
    const DeviceMelMaterial &mat = materials[row_mat_idx[r]];
    const double m[3] = {d_mx[p], d_my[p], d_mz[p]};

    double sig_v[6];
    dev_eval_sym_mel_stress_lab(mat, m, sig_v);

    // Symmetric part Sigma_sym_{alpha, beta}
    double S9[9] = {
        sig_v[0], sig_v[5], sig_v[4],
        sig_v[5], sig_v[1], sig_v[3],
        sig_v[4], sig_v[3], sig_v[2],
    };

    // First-order Melcher antisymmetric rotational stress (theta = 0 part -> RHS load!):
    // tau_1 = g(m) x m, sigma_rot^(1)_ij = -0.5 * eps_ijk * tau_1_k
    if (!skip_rotation && mat.include_rotation != 0u && (mat.ku1 != 0.0 || mat.ku2 != 0.0 || mat.kc1 != 0.0)) {
        const double zero_theta[3] = {0.0, 0.0, 0.0};
        double e_dummy = 0.0;
        double srot[9], dm_dummy[3], krot_dummy[3][3];
        dev_eval_melcher_rot(mat, m, zero_theta, e_dummy, srot, dm_dummy, krot_dummy);
        for (int k = 0; k < 9; ++k) S9[k] += srot[k];
    }

    for (int k = 0; k < 9; ++k) {
        d_row_sigma9[r * 9 + k] = S9[k];
    }
}

// f_mel,(j, alpha) = - sum_{r, beta} (G_beta^T)_{j, r} * Sigma^mag_{alpha, beta}(r)
// STRICTLY NO w_a factor! (w_a and 1/w_a cancel algebraically in the variational gradient!)
__global__ void csr_triple_gt_spmv_f_mel_kernel(
    int n_mech_scalar_dofs,
    const int *__restrict__ GT_offsets,
    const int *__restrict__ GT_cols,
    const double *__restrict__ GTx_val,
    const double *__restrict__ GTy_val,
    const double *__restrict__ GTz_val,
    const double *__restrict__ d_row_sigma9,
    double *__restrict__ d_f_mel_out)
{
    const int j = blockIdx.x * blockDim.x + threadIdx.x;
    if (j >= n_mech_scalar_dofs) return;
    double fx = 0.0, fy = 0.0, fz = 0.0;
    const int start = GT_offsets[j];
    const int end = GT_offsets[j + 1];
    for (int p = start; p < end; ++p) {
        const int r = GT_cols[p];
        const double gx = GTx_val[p];
        const double gy = GTy_val[p];
        const double gz = GTz_val[p];
        const double *S = d_row_sigma9 + r * 9;
        fx -= gx * S[0] + gy * S[1] + gz * S[2];
        fy -= gx * S[3] + gy * S[4] + gz * S[5];
        fz -= gx * S[6] + gy * S[7] + gz * S[8];
    }
    d_f_mel_out[3 * j + 0] = fx;
    d_f_mel_out[3 * j + 1] = fy;
    d_f_mel_out[3 * j + 2] = fz;
}

__global__ void csr_triple_adjoint_h_mel_kernel(
    int n_rows,
    const int *__restrict__ G_offsets,
    const int *__restrict__ G_cols,
    const double *__restrict__ Gx_val,
    const double *__restrict__ Gy_val,
    const double *__restrict__ Gz_val,
    const int *__restrict__ row_parent_node,
    const int *__restrict__ row_mat_idx,
    const double *__restrict__ row_w,
    const double *__restrict__ row_inv_w,
    const double *__restrict__ parent_inv_mu0_ms_w,
    const DeviceMelMaterial *__restrict__ materials,
    const double *__restrict__ d_mx,
    const double *__restrict__ d_my,
    const double *__restrict__ d_mz,
    const double *__restrict__ d_u_mech,
    bool skip_rotation,
    double *__restrict__ d_h_mel_x,
    double *__restrict__ d_h_mel_y,
    double *__restrict__ d_h_mel_z,
    double *__restrict__ d_row_energy)
{
    const int r = blockIdx.x * blockDim.x + threadIdx.x;
    if (r >= n_rows) return;
    const double inv_w = row_inv_w[r];
    const double w = row_w[r];

    // Nodal-averaged displacement gradient G_ab = (1/w) * sum_j G_beta[r, j] * u_{alpha, j}
    double gu[3][3] = {{0, 0, 0}, {0, 0, 0}, {0, 0, 0}};
    const int start = G_offsets[r];
    const int end = G_offsets[r + 1];
    for (int k = start; k < end; ++k) {
        const int j = G_cols[k];
        const double gx = Gx_val[k];
        const double gy = Gy_val[k];
        const double gz = Gz_val[k];
        const double ux = d_u_mech[3 * j + 0];
        const double uy = d_u_mech[3 * j + 1];
        const double uz = d_u_mech[3 * j + 2];
        gu[0][0] += ux * gx; gu[0][1] += ux * gy; gu[0][2] += ux * gz;
        gu[1][0] += uy * gx; gu[1][1] += uy * gy; gu[1][2] += uy * gz;
        gu[2][0] += uz * gx; gu[2][1] += uz * gy; gu[2][2] += uz * gz;
    }
    for (int a = 0; a < 3; ++a) {
        for (int b = 0; b < 3; ++b) {
            gu[a][b] *= inv_w;
        }
    }

    const double eps_v[6] = {
        gu[0][0],
        gu[1][1],
        gu[2][2],
        gu[1][2] + gu[2][1],
        gu[0][2] + gu[2][0],
        gu[0][1] + gu[1][0],
    };
    // Axial rotation vector theta = 0.5 * curl(u) = (omega_32, omega_13, omega_21)
    const double theta[3] = {
        0.5 * (gu[2][1] - gu[1][2]),
        0.5 * (gu[0][2] - gu[2][0]),
        0.5 * (gu[1][0] - gu[0][1]),
    };

    const int p = row_parent_node[r];
    const DeviceMelMaterial &mat = materials[row_mat_idx[r]];
    const double m[3] = {d_mx[p], d_my[p], d_mz[p]};

    double e_sym = 0.0;
    double neg_dm_sym[3];
    dev_eval_sym_mel_energy_and_neg_dm(mat, m, eps_v, e_sym, neg_dm_sym);

    double e_rot = 0.0;
    double neg_dm_rot[3] = {0.0, 0.0, 0.0};
    if (!skip_rotation) {
        double srot_dummy[9], krot_dummy[3][3];
        dev_eval_melcher_rot(mat, m, theta, e_rot, srot_dummy, neg_dm_rot, krot_dummy);
    }

    d_row_energy[r] = w * (e_sym + e_rot);

    const double scale = w * parent_inv_mu0_ms_w[p];
    if (scale != 0.0) {
        atomicAdd(&d_h_mel_x[p], scale * (neg_dm_sym[0] + neg_dm_rot[0]));
        atomicAdd(&d_h_mel_y[p], scale * (neg_dm_sym[1] + neg_dm_rot[1]));
        atomicAdd(&d_h_mel_z[p], scale * (neg_dm_sym[2] + neg_dm_rot[2]));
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

__global__ void assemble_krot_csr_kernel(
    int n_fm_elems,
    int max_elem_verts,
    int max_elem_dofs,
    const int *__restrict__ elem_nverts,
    const int *__restrict__ elem_ndofs,
    const int *__restrict__ elem_mat_idx,
    const int *__restrict__ elem_parent_verts,
    const int *__restrict__ elem_sdofs,
    const int *__restrict__ elem_q_offset,
    const int *__restrict__ elem_nq,
    const double *__restrict__ q_mshape,
    const double *__restrict__ q_dshape,
    const double *__restrict__ q_w_detJ,
    const double *__restrict__ roller_Q9_opt,
    const int *__restrict__ elem_lower_csr_idx,
    const int *__restrict__ elem_full_csr_idx,
    const DeviceMelMaterial *__restrict__ materials,
    const double *__restrict__ d_mx,
    const double *__restrict__ d_my,
    const double *__restrict__ d_mz,
    double *__restrict__ d_lower_krot,
    double *__restrict__ d_full_krot)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_fm_elems) return;
    const DeviceMelMaterial &mat = materials[elem_mat_idx[e]];
    if (mat.include_rotation == 0u) return;

    const int nv = elem_nverts[e];
    const int nd = elem_ndofs[e];
    const int q0 = elem_q_offset[e];
    const int nq = elem_nq[e];
    const int *pverts = elem_parent_verts + e * max_elem_verts;
    const int *sdofs = elem_sdofs + e * max_elem_dofs;
    const int stride3 = 3 * max_elem_dofs;
    const int *lower_map = (elem_lower_csr_idx != nullptr) ? (elem_lower_csr_idx + e * stride3 * stride3) : nullptr;
    const int *full_map = (elem_full_csr_idx != nullptr) ? (elem_full_csr_idx + e * stride3 * stride3) : nullptr;

    for (int q = 0; q < nq; ++q) {
        const int qi = q0 + q;
        const double *msh = q_mshape + qi * max_elem_verts;
        const double *dsh = q_dshape + qi * max_elem_dofs * 3;
        const double wJ = q_w_detJ[qi];

        double m_q[3] = {0.0, 0.0, 0.0};
        for (int a = 0; a < nv; ++a) {
            const int pn = pverts[a];
            const double sa = msh[a];
            m_q[0] += sa * d_mx[pn];
            m_q[1] += sa * d_my[pn];
            m_q[2] += sa * d_mz[pn];
        }
        const double zero_theta[3] = {0.0, 0.0, 0.0};
        double e_dummy = 0.0, s_dummy[9], dm_dummy[3], krot_th[3][3];
        dev_eval_melcher_rot(mat, m_q, zero_theta, e_dummy, s_dummy, dm_dummy, krot_th);

        // Curl matrix C_a (3x3): theta = sum_a C_a u_a (or C_a Q_a^T u_rot_a when roller_Q9_opt != nullptr!)
        for (int a = 0; a < nd; ++a) {
            const double gx = 0.5 * dsh[a * 3 + 0];
            const double gy = 0.5 * dsh[a * 3 + 1];
            const double gz = 0.5 * dsh[a * 3 + 2];
            const double Ca_lab[3][3] = {
                {0.0, gz, -gy},
                {-gz, 0.0, gx},
                {gy, -gx, 0.0},
            };
            double Ca[3][3];
            if (roller_Q9_opt != nullptr) {
                const double *Qa = roller_Q9_opt + sdofs[a] * 9;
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
            double KCa[3][3];
            for (int ca = 0; ca < 3; ++ca) {
                for (int i = 0; i < 3; ++i) {
                    KCa[ca][i] = wJ * (krot_th[i][0] * Ca[ca][0] + krot_th[i][1] * Ca[ca][1] + krot_th[i][2] * Ca[ca][2]);
                }
            }
            for (int b = 0; b < nd; ++b) {
                const double bx = 0.5 * dsh[b * 3 + 0];
                const double by = 0.5 * dsh[b * 3 + 1];
                const double bz = 0.5 * dsh[b * 3 + 2];
                const double Cb_lab[3][3] = {
                    {0.0, bz, -by},
                    {-bz, 0.0, bx},
                    {by, -bx, 0.0},
                };
                double Cb[3][3];
                if (roller_Q9_opt != nullptr) {
                    const double *Qb = roller_Q9_opt + sdofs[b] * 9;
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
                for (int ca = 0; ca < 3; ++ca) {
                    for (int cb = 0; cb < 3; ++cb) {
                        const double val = Cb[cb][0] * KCa[ca][0] + Cb[cb][1] * KCa[ca][1] + Cb[cb][2] * KCa[ca][2];
                        const int li = (3 * b + cb) * stride3 + (3 * a + ca);
                        if (d_lower_krot != nullptr && lower_map != nullptr) {
                            const int lidx = lower_map[li];
                            if (lidx >= 0) atomicAdd(&d_lower_krot[lidx], val);
                        }
                        if (d_full_krot != nullptr && full_map != nullptr) {
                            const int fidx = full_map[li];
                            if (fidx >= 0) atomicAdd(&d_full_krot[fidx], val);
                        }
                    }
                }
            }
        }
    }
}

__global__ void krot_quadrature_f_mel_kernel(
    int n_fm_elems,
    int max_elem_verts,
    int max_elem_dofs,
    const int *__restrict__ elem_nverts,
    const int *__restrict__ elem_ndofs,
    const int *__restrict__ elem_mat_idx,
    const int *__restrict__ elem_parent_verts,
    const int *__restrict__ elem_vdofs,
    const int *__restrict__ elem_q_offset,
    const int *__restrict__ elem_nq,
    const double *__restrict__ q_mshape,
    const double *__restrict__ q_dshape,
    const double *__restrict__ q_w_detJ,
    const DeviceMelMaterial *__restrict__ materials,
    const double *__restrict__ d_mx,
    const double *__restrict__ d_my,
    const double *__restrict__ d_mz,
    double *__restrict__ d_f_mel_io)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_fm_elems) return;
    const DeviceMelMaterial &mat = materials[elem_mat_idx[e]];
    if (mat.include_rotation == 0u || (mat.ku1 == 0.0 && mat.ku2 == 0.0 && mat.kc1 == 0.0)) return;

    const int nv = elem_nverts[e];
    const int nd = elem_ndofs[e];
    const int q0 = elem_q_offset[e];
    const int nq = elem_nq[e];
    const int *pverts = elem_parent_verts + e * max_elem_verts;
    const int *vd = elem_vdofs + e * max_elem_dofs * 3;

    for (int q = 0; q < nq; ++q) {
        const int qi = q0 + q;
        const double *msh = q_mshape + qi * max_elem_verts;
        const double *dsh = q_dshape + qi * max_elem_dofs * 3;
        const double wJ = q_w_detJ[qi];

        double m_q[3] = {0.0, 0.0, 0.0};
        for (int a = 0; a < nv; ++a) {
            const int pn = pverts[a];
            const double sa = msh[a];
            m_q[0] += sa * d_mx[pn];
            m_q[1] += sa * d_my[pn];
            m_q[2] += sa * d_mz[pn];
        }
        const double zero_theta[3] = {0.0, 0.0, 0.0};
        double e_dummy = 0.0, srot[9], dm_dummy[3], krot_dummy[3][3];
        dev_eval_melcher_rot(mat, m_q, zero_theta, e_dummy, srot, dm_dummy, krot_dummy);
        const double tau1[3] = {-2.0 * srot[5], +2.0 * srot[2], -2.0 * srot[1]};

        for (int a = 0; a < nd; ++a) {
            const double gx = 0.5 * dsh[a * 3 + 0];
            const double gy = 0.5 * dsh[a * 3 + 1];
            const double gz = 0.5 * dsh[a * 3 + 2];
            const double fx = -wJ * (gz * tau1[1] - gy * tau1[2]);
            const double fy = -wJ * (-gz * tau1[0] + gx * tau1[2]);
            const double fz = -wJ * (gy * tau1[0] - gx * tau1[1]);
            atomicAdd(&d_f_mel_io[vd[3 * a + 0]], fx);
            atomicAdd(&d_f_mel_io[vd[3 * a + 1]], fy);
            atomicAdd(&d_f_mel_io[vd[3 * a + 2]], fz);
        }
    }
}

__global__ void krot_quadrature_h_mel_kernel(
    int n_fm_elems,
    int max_elem_verts,
    int max_elem_dofs,
    const int *__restrict__ elem_nverts,
    const int *__restrict__ elem_ndofs,
    const int *__restrict__ elem_mat_idx,
    const int *__restrict__ elem_parent_verts,
    const int *__restrict__ elem_vdofs,
    const int *__restrict__ elem_q_offset,
    const int *__restrict__ elem_nq,
    const double *__restrict__ q_mshape,
    const double *__restrict__ q_dshape,
    const double *__restrict__ q_w_detJ,
    const DeviceMelMaterial *__restrict__ materials,
    const double *__restrict__ parent_inv_mu0_ms_w,
    const double *__restrict__ d_mx,
    const double *__restrict__ d_my,
    const double *__restrict__ d_mz,
    const double *__restrict__ d_u_mech,
    double *__restrict__ d_h_mel_x,
    double *__restrict__ d_h_mel_y,
    double *__restrict__ d_h_mel_z,
    double *__restrict__ d_e_mel_scalar_out)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_fm_elems) return;
    const DeviceMelMaterial &mat = materials[elem_mat_idx[e]];
    if (mat.include_rotation == 0u || (mat.ku1 == 0.0 && mat.ku2 == 0.0 && mat.kc1 == 0.0)) return;

    const int nv = elem_nverts[e];
    const int nd = elem_ndofs[e];
    const int q0 = elem_q_offset[e];
    const int nq = elem_nq[e];
    const int *pverts = elem_parent_verts + e * max_elem_verts;
    const int *vd = elem_vdofs + e * max_elem_dofs * 3;

    double e_elem = 0.0;
    for (int q = 0; q < nq; ++q) {
        const int qi = q0 + q;
        const double *msh = q_mshape + qi * max_elem_verts;
        const double *dsh = q_dshape + qi * max_elem_dofs * 3;
        const double wJ = q_w_detJ[qi];

        double m_q[3] = {0.0, 0.0, 0.0};
        for (int a = 0; a < nv; ++a) {
            const int pn = pverts[a];
            const double sa = msh[a];
            m_q[0] += sa * d_mx[pn];
            m_q[1] += sa * d_my[pn];
            m_q[2] += sa * d_mz[pn];
        }
        double theta_q[3] = {0.0, 0.0, 0.0};
        for (int a = 0; a < nd; ++a) {
            const double ux = d_u_mech[vd[3 * a + 0]];
            const double uy = d_u_mech[vd[3 * a + 1]];
            const double uz = d_u_mech[vd[3 * a + 2]];
            const double gx = 0.5 * dsh[a * 3 + 0];
            const double gy = 0.5 * dsh[a * 3 + 1];
            const double gz = 0.5 * dsh[a * 3 + 2];
            theta_q[0] += gy * uz - gz * uy;
            theta_q[1] += gz * ux - gx * uz;
            theta_q[2] += gx * uy - gy * ux;
        }
        double e_rot = 0.0, srot_dummy[9], neg_dm_rot[3], krot_dummy[3][3];
        dev_eval_melcher_rot(mat, m_q, theta_q, e_rot, srot_dummy, neg_dm_rot, krot_dummy);
        e_elem += wJ * e_rot;

        for (int a = 0; a < nv; ++a) {
            const int pn = pverts[a];
            const double scale = wJ * msh[a] * parent_inv_mu0_ms_w[pn];
            if (scale != 0.0) {
                atomicAdd(&d_h_mel_x[pn], scale * neg_dm_rot[0]);
                atomicAdd(&d_h_mel_y[pn], scale * neg_dm_rot[1]);
                atomicAdd(&d_h_mel_z[pn], scale * neg_dm_rot[2]);
            }
        }
    }
    if (d_e_mel_scalar_out != nullptr && e_elem != 0.0) {
        atomicAdd(d_e_mel_scalar_out, e_elem);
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
    const double *__restrict__ psi_q,
    const double *__restrict__ d_u,
    double *__restrict__ d_rhs_io)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_pml_elems) return;
    const int nd = elem_ndofs[e];
    const int q0 = elem_q_offset[e];
    const int nq = elem_nq[e];
    const int *vd = elem_vdofs + e * max_elem_dofs * 3;
    const double *C = elem_C21 + e * 21;

    for (int q = 0; q < nq; ++q) {
        const int qi = q0 + q;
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
                atomicAdd(&d_rhs_io[vd[3 * a + i]], fi);
            }
        }
    }
}

__global__ void pml_rhs_inertia_corr_kernel(
    int n_vdofs,
    const double *__restrict__ dof_d_alpha_m,
    const double *__restrict__ p_v,
    double *__restrict__ d_rhs_io)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n_vdofs) {
        d_rhs_io[i] += dof_d_alpha_m[i] * p_v[i];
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
    double dt_s,
    double *__restrict__ d_psi_q)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_pml_elems) return;
    const int nd = elem_ndofs[e];
    const int q0 = elem_q_offset[e];
    const int nq = elem_nq[e];
    const int *vd = elem_vdofs + e * max_elem_dofs * 3;

    for (int q = 0; q < nq; ++q) {
        const int qi = q0 + q;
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
        // Exact exponential integrator for d(psi_ij)/dt + rate_j * psi_ij = -(d_j/kappa_j^2) * du_i/dx_j
        for (int j = 0; j < 3; ++j) {
            const double dj = dv[j];
            if (dj <= 0.0) continue;
            const double kj = kv[j];
            const double rate = av[j] + dj / kj;
            const double decay = exp(-rate * dt_s);
            const double factor = (rate > 1.0e-30) ? (-(dj / (kj * kj)) * (1.0 - decay) / rate) : 0.0;
            for (int i = 0; i < 3; ++i) {
                psi[i * 3 + j] = decay * psi[i * 3 + j] + factor * gu_mid[i][j];
            }
        }
    }
}

__global__ void pml_advance_pv_kernel(
    int n_vdofs,
    const double *__restrict__ dof_alpha,
    const double *__restrict__ d_v_prev,
    const double *__restrict__ d_v_curr,
    double dt_s,
    double *__restrict__ d_p_v)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_vdofs) return;
    const double a = dof_alpha[i];
    if (a <= 0.0) return;
    const double decay = exp(-a * dt_s);
    const double v_mid = 0.5 * (d_v_prev[i] + d_v_curr[i]);
    d_p_v[i] = decay * d_p_v[i] + ((1.0 - decay) / a) * v_mid;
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
    const int *vd = elem_vdofs + e * max_elem_dofs * 3;
    const double m_coeff = elem_mass_coeff[e];
    const bool has_kv = (elem_has_kv[e] != 0u);
    const double *L = elem_L_kv + e * 36;

    // Unique disjoint 2^64-length Philox subsequence per (step_counter, element):
    // mathematically ZERO stream overlap for ANY quadrature point count (Hex8, Tet10, Prism15, Hex27)!
    const unsigned long long seq =
        static_cast<unsigned long long>(step_counter) * static_cast<unsigned long long>(n_elems) +
        static_cast<unsigned long long>(e);
    curandStatePhilox4_32_10_t rng;
    curand_init(rng_seed, seq, 0ull, &rng);

    for (int q = 0; q < nq; ++q) {
        const int qi = q0 + q;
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

__global__ void reconstruct_elem_scatter_kernel(
    int n_elems,
    int max_elem_verts,
    int max_elem_dofs,
    const int *__restrict__ elem_nverts,
    const int *__restrict__ elem_verts,
    const int *__restrict__ elem_ndofs,
    const int *__restrict__ elem_vdofs,
    const double *__restrict__ elem_dshape_c,
    const double *__restrict__ elem_vol,
    const int *__restrict__ elem_mat_idx,
    const int *__restrict__ vert_parent,
    const uint8_t *__restrict__ vert_is_fm,
    const DeviceMelMaterial *__restrict__ materials,
    const double *__restrict__ d_mx,
    const double *__restrict__ d_my,
    const double *__restrict__ d_mz,
    const double *__restrict__ d_u,
    const double *__restrict__ d_v,
    double *__restrict__ out_eps6,
    double *__restrict__ out_sigma6,
    double *__restrict__ out_eden_el,
    double *__restrict__ out_eden_mel,
    double *__restrict__ out_eden_kin,
    double *__restrict__ out_omega3,
    double *__restrict__ out_sigma_rot3)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_elems) return;

    const int nd = elem_ndofs[e];
    const int nv = elem_nverts[e];
    const int *vd = elem_vdofs + e * max_elem_dofs * 3;
    const int *verts = elem_verts + e * max_elem_verts;
    const double *dsh = elem_dshape_c + e * max_elem_dofs * 3;
    const double vol = elem_vol[e];
    const DeviceMelMaterial &mat = materials[elem_mat_idx[e]];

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
    const double eps_v[6] = {
        gu[0][0], gu[1][1], gu[2][2],
        gu[1][2] + gu[2][1], gu[0][2] + gu[2][0], gu[0][1] + gu[1][0],
    };
    const double eps_ten[6] = {
        eps_v[0], eps_v[1], eps_v[2],
        0.5 * eps_v[3], 0.5 * eps_v[4], 0.5 * eps_v[5],
    };
    const double omega3[3] = {
        0.5 * (gu[1][2] - gu[2][1]),
        0.5 * (gu[0][2] - gu[2][0]),
        0.5 * (gu[0][1] - gu[1][0]),
    };
    const double theta[3] = {-omega3[0], omega3[1], -omega3[2]};

    const double *C = mat.C21;
    const double sig_el[6] = {
        C[0]*eps_v[0] + C[1]*eps_v[1] + C[2]*eps_v[2] + C[3]*eps_v[3] + C[4]*eps_v[4] + C[5]*eps_v[5],
        C[1]*eps_v[0] + C[6]*eps_v[1] + C[7]*eps_v[2] + C[8]*eps_v[3] + C[9]*eps_v[4] + C[10]*eps_v[5],
        C[2]*eps_v[0] + C[7]*eps_v[1] + C[11]*eps_v[2] + C[12]*eps_v[3] + C[13]*eps_v[4] + C[14]*eps_v[5],
        C[3]*eps_v[0] + C[8]*eps_v[1] + C[12]*eps_v[2] + C[15]*eps_v[3] + C[16]*eps_v[4] + C[17]*eps_v[5],
        C[4]*eps_v[0] + C[9]*eps_v[1] + C[13]*eps_v[2] + C[16]*eps_v[3] + C[18]*eps_v[4] + C[19]*eps_v[5],
        C[5]*eps_v[0] + C[10]*eps_v[1] + C[14]*eps_v[2] + C[17]*eps_v[3] + C[19]*eps_v[4] + C[20]*eps_v[5],
    };
    double eden_el = 0.0;
    for (int i = 0; i < 6; ++i) eden_el += 0.5 * eps_v[i] * sig_el[i];

    // Average m over element vertices if FM
    double m_avg[3] = {0.0, 0.0, 0.0};
    bool is_fm = (mat.mel_kind != 0u);
    if (is_fm) {
        int cnt = 0;
        for (int a = 0; a < nv; ++a) {
            const int v = verts[a];
            if (vert_is_fm[v] != 0u) {
                const int pn = vert_parent[v];
                m_avg[0] += d_mx[pn];
                m_avg[1] += d_my[pn];
                m_avg[2] += d_mz[pn];
                cnt += 1;
            }
        }
        if (cnt > 0) {
            const double inv_c = 1.0 / static_cast<double>(cnt);
            m_avg[0] *= inv_c; m_avg[1] *= inv_c; m_avg[2] *= inv_c;
        }
    }

    double sig_mel[6] = {0, 0, 0, 0, 0, 0};
    double eden_mel = 0.0;
    double sig_rot3[3] = {0, 0, 0};
    if (is_fm) {
        dev_eval_sym_mel_stress_lab(mat, m_avg, sig_mel);
        double dm_dummy[3];
        dev_eval_sym_mel_energy_and_neg_dm(mat, m_avg, eps_v, eden_mel, dm_dummy);
        double e_rot = 0.0, srot9[9], krot_d[3][3];
        dev_eval_melcher_rot(mat, m_avg, theta, e_rot, srot9, dm_dummy, krot_d);
        eden_mel += e_rot;
        sig_rot3[0] = srot9[5]; // yz
        sig_rot3[1] = srot9[2]; // xz
        sig_rot3[2] = srot9[1]; // xy
    }

    for (int a = 0; a < nv; ++a) {
        const int v = verts[a];
        const double vx = d_v[3 * v + 0], vy = d_v[3 * v + 1], vz = d_v[3 * v + 2];
        const double e_kin = 0.5 * mat.rho * (vx * vx + vy * vy + vz * vz);
        for (int c = 0; c < 6; ++c) {
            atomicAdd(&out_eps6[v * 6 + c], vol * eps_ten[c]);
            atomicAdd(&out_sigma6[v * 6 + c], vol * (sig_el[c] + sig_mel[c]));
        }
        atomicAdd(&out_eden_el[v], vol * eden_el);
        atomicAdd(&out_eden_mel[v], vol * eden_mel);
        atomicAdd(&out_eden_kin[v], vol * e_kin);
        for (int c = 0; c < 3; ++c) {
            atomicAdd(&out_omega3[v * 3 + c], vol * omega3[c]);
            atomicAdd(&out_sigma_rot3[v * 3 + c], vol * sig_rot3[c]);
        }
    }
}

__global__ void reconstruct_vert_normalize_kernel(
    int n_verts,
    const double *__restrict__ vert_vol_inv,
    double *__restrict__ out_eps6,
    double *__restrict__ out_sigma6,
    double *__restrict__ out_eden_el,
    double *__restrict__ out_eden_mel,
    double *__restrict__ out_eden_kin,
    double *__restrict__ out_omega3,
    double *__restrict__ out_sigma_rot3)
{
    const int v = blockIdx.x * blockDim.x + threadIdx.x;
    if (v >= n_verts) return;
    const double inv_v = vert_vol_inv[v];
    for (int c = 0; c < 6; ++c) {
        out_eps6[v * 6 + c] *= inv_v;
        out_sigma6[v * 6 + c] *= inv_v;
    }
    out_eden_el[v] *= inv_v;
    out_eden_mel[v] *= inv_v;
    out_eden_kin[v] *= inv_v;
    for (int c = 0; c < 3; ++c) {
        out_omega3[v * 3 + c] *= inv_v;
        out_sigma_rot3[v * 3 + c] *= inv_v;
    }
}

} // namespace

// ─────────────────────────────────────────────────────────────────────────────
// Public C++ Kernel Launch Wrappers
// ─────────────────────────────────────────────────────────────────────────────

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

void launch_apply_pinned_dirichlet_csr_kernel(
    int n_dofs,
    const int *d_offsets,
    const int *d_columns,
    const uint8_t *d_pinned_mask,
    double *d_val,
    cudaStream_t stream)
{
    if (n_dofs <= 0) return;
    apply_pinned_dirichlet_csr_kernel<<<(n_dofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        n_dofs, d_offsets, d_columns, d_pinned_mask, d_val);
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

void launch_device_csr_triple_f_mel_kernel(
    const MechDeviceCsrTriple &triple,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    double *d_f_mel_out,
    cudaStream_t stream,
    bool skip_rotation)
{
    if (triple.n_rows <= 0 || triple.n_mech_scalar_dofs <= 0) {
        if (triple.n_mech_scalar_dofs > 0 && d_f_mel_out != nullptr) {
            cudaMemsetAsync(d_f_mel_out, 0, static_cast<size_t>(triple.n_mech_scalar_dofs) * 3u * sizeof(double), stream);
        }
        return;
    }
    csr_triple_eval_sigma_kernel<<<(triple.n_rows + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        triple.n_rows, triple.d_row_parent_node, triple.d_row_mat_idx, triple.d_materials,
        d_mx, d_my, d_mz, skip_rotation, triple.d_row_sigma9);
    csr_triple_gt_spmv_f_mel_kernel<<<(triple.n_mech_scalar_dofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        triple.n_mech_scalar_dofs,
        triple.d_GT_offsets, triple.d_GT_cols,
        triple.d_GTx_val, triple.d_GTy_val, triple.d_GTz_val,
        triple.d_row_sigma9, d_f_mel_out);
}

void launch_device_csr_triple_h_mel_kernel(
    const MechDeviceCsrTriple &triple,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_u_mech,
    double *d_h_mel_x,
    double *d_h_mel_y,
    double *d_h_mel_z,
    double *d_e_mel_scalar_out,
    cudaStream_t stream,
    bool skip_rotation)
{
    const size_t parent_bytes = static_cast<size_t>(triple.n_parent_nodes) * sizeof(double);
    if (parent_bytes > 0) {
        cudaMemsetAsync(d_h_mel_x, 0, parent_bytes, stream);
        cudaMemsetAsync(d_h_mel_y, 0, parent_bytes, stream);
        cudaMemsetAsync(d_h_mel_z, 0, parent_bytes, stream);
    }
    if (d_e_mel_scalar_out != nullptr) {
        cudaMemsetAsync(d_e_mel_scalar_out, 0, sizeof(double), stream);
    }
    if (triple.n_rows <= 0) return;

    csr_triple_adjoint_h_mel_kernel<<<(triple.n_rows + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        triple.n_rows,
        triple.d_G_offsets, triple.d_G_cols,
        triple.d_Gx_val, triple.d_Gy_val, triple.d_Gz_val,
        triple.d_row_parent_node, triple.d_row_mat_idx,
        triple.d_row_w, triple.d_row_inv_w,
        triple.d_parent_inv_mu0_ms_w, triple.d_materials,
        d_mx, d_my, d_mz, d_u_mech, skip_rotation,
        d_h_mel_x, d_h_mel_y, d_h_mel_z,
        triple.d_row_energy);

    if (d_e_mel_scalar_out != nullptr) {
        const int blocks = min(64, (triple.n_rows + kBlockSize - 1) / kBlockSize);
        sum_scalar_array_kernel<<<blocks, kBlockSize, 0, stream>>>(
            triple.n_rows, triple.d_row_energy, d_e_mel_scalar_out);
    }
}

void launch_assemble_krot_csr_kernel(
    const DeviceKrotTable &table,
    const DeviceMelMaterial *d_materials,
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
    assemble_krot_csr_kernel<<<(table.n_fm_elems + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        table.n_fm_elems, table.max_elem_verts, table.max_elem_dofs,
        table.d_elem_nverts, table.d_elem_ndofs, table.d_elem_mat_idx,
        table.d_elem_parent_verts, table.d_elem_sdofs,
        table.d_elem_q_offset, table.d_elem_nq,
        table.d_q_mshape, table.d_q_dshape, table.d_q_w_detJ,
        d_roller_Q9_opt, d_elem_lower_idx, d_elem_full_idx,
        d_materials, d_mx, d_my, d_mz, d_lower_krot, d_full_krot);
}

void launch_krot_quadrature_f_mel_kernel(
    const DeviceKrotTable &table,
    const DeviceMelMaterial *d_materials,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    double *d_f_mel_io,
    cudaStream_t stream)
{
    if (!table.enabled || table.n_fm_elems <= 0) return;
    krot_quadrature_f_mel_kernel<<<(table.n_fm_elems + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        table.n_fm_elems, table.max_elem_verts, table.max_elem_dofs,
        table.d_elem_nverts, table.d_elem_ndofs, table.d_elem_mat_idx,
        table.d_elem_parent_verts, table.d_elem_vdofs,
        table.d_elem_q_offset, table.d_elem_nq,
        table.d_q_mshape, table.d_q_dshape, table.d_q_w_detJ,
        d_materials, d_mx, d_my, d_mz, d_f_mel_io);
}

void launch_krot_quadrature_h_mel_kernel(
    const DeviceKrotTable &table,
    const DeviceMelMaterial *d_materials,
    const double *d_parent_inv_mu0_ms_w,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_u_mech,
    double *d_h_mel_x,
    double *d_h_mel_y,
    double *d_h_mel_z,
    double *d_e_mel_scalar_out,
    cudaStream_t stream)
{
    if (!table.enabled || table.n_fm_elems <= 0) return;
    krot_quadrature_h_mel_kernel<<<(table.n_fm_elems + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        table.n_fm_elems, table.max_elem_verts, table.max_elem_dofs,
        table.d_elem_nverts, table.d_elem_ndofs, table.d_elem_mat_idx,
        table.d_elem_parent_verts, table.d_elem_vdofs,
        table.d_elem_q_offset, table.d_elem_nq,
        table.d_q_mshape, table.d_q_dshape, table.d_q_w_detJ,
        d_materials, d_parent_inv_mu0_ms_w,
        d_mx, d_my, d_mz, d_u_mech,
        d_h_mel_x, d_h_mel_y, d_h_mel_z, d_e_mel_scalar_out);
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
        pml.d_psi_q, d_u, d_rhs_io);
    if (pml.n_vdofs > 0) {
        pml_rhs_inertia_corr_kernel<<<(pml.n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
            pml.n_vdofs, pml.d_dof_d_alpha_m, pml.d_p_v, d_rhs_io);
    }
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
        d_u_prev, d_u_curr, dt_s, pml.d_psi_q);
    if (pml.n_vdofs > 0) {
        pml_advance_pv_kernel<<<(pml.n_vdofs + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
            pml.n_vdofs, pml.d_dof_alpha, d_v_prev, d_v_curr, dt_s, pml.d_p_v);
    }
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
        fdt.d_q_shape, fdt.d_q_dshape, fdt.d_q_w_detJ,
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

void launch_reconstruct_mechanical_fields_kernel(
    const DeviceFieldReconData &recon,
    const DeviceMelMaterial *d_materials,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_u,
    const double *d_v,
    cudaStream_t stream)
{
    const int nv = recon.n_mech_vertices;
    if (nv <= 0 || recon.n_elems <= 0) return;
    cudaMemsetAsync(recon.d_out_eps6, 0, static_cast<size_t>(nv) * 6u * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_sigma6, 0, static_cast<size_t>(nv) * 6u * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_eden_el, 0, static_cast<size_t>(nv) * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_eden_mel, 0, static_cast<size_t>(nv) * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_eden_kin, 0, static_cast<size_t>(nv) * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_omega3, 0, static_cast<size_t>(nv) * 3u * sizeof(double), stream);
    cudaMemsetAsync(recon.d_out_sigma_rot3, 0, static_cast<size_t>(nv) * 3u * sizeof(double), stream);

    reconstruct_elem_scatter_kernel<<<(recon.n_elems + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        recon.n_elems, recon.max_elem_verts, recon.max_elem_dofs,
        recon.d_elem_nverts, recon.d_elem_verts, recon.d_elem_ndofs, recon.d_elem_vdofs,
        recon.d_elem_dshape_c, recon.d_elem_vol, recon.d_elem_mat_idx,
        recon.d_vert_parent, recon.d_vert_is_fm, d_materials,
        d_mx, d_my, d_mz, d_u, d_v,
        recon.d_out_eps6, recon.d_out_sigma6,
        recon.d_out_eden_el, recon.d_out_eden_mel, recon.d_out_eden_kin,
        recon.d_out_omega3, recon.d_out_sigma_rot3);

    reconstruct_vert_normalize_kernel<<<(nv + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        nv, recon.d_vert_vol_inv,
        recon.d_out_eps6, recon.d_out_sigma6,
        recon.d_out_eden_el, recon.d_out_eden_mel, recon.d_out_eden_kin,
        recon.d_out_omega3, recon.d_out_sigma_rot3);
}

} // namespace fullmag::fem
