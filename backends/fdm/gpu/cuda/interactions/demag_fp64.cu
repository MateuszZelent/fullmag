#include "prescribed_mel.cuh"
/*
 * demag_fp64.cu — GPU double-precision demag field and effective-field helpers.
 *
 * Current implementation:
 *   - zero-padded tensor FFT using precomputed Newell spectra
 *   - optional thin-film fast path for nz=1 via 2D FFT
 *   - device-side masked-domain semantics
 */

#include "context.hpp"
#include "../demag/distributed_fft.hpp"
#include "../elastodynamics/elastodynamics_gpu.hpp"
#include "../integrators/prescribed_spin_torques_fp64.cuh"
#include "dmi_boundary.cuh"
#include "dmi_bond_moriya.cuh"
#include "kernels.hpp"
#include "regional_field_drive.cuh"
#include "../runtime/thermal_stream.cuh"

#include <cuda_runtime.h>
#include <cufft.h>
#include <curand_kernel.h>
#include <algorithm>
#include <cmath>
#include <cstdio>
#include <vector>

namespace fullmag {
namespace fdm {

extern double reduce_demag_energy_fp64(Context &ctx);
extern double reduce_external_energy_fp64(Context &ctx);

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);
extern void set_cufft_error(Context &ctx, const char *operation, cufftResult err);
extern "C" __global__ void demag_boundary_correction_fp64_kernel(
    double *, double *, double *,
    const double *, const double *, const double *,
    const double *, const int32_t *, const int32_t *,
    const double *, double, uint32_t, uint32_t);

namespace {

constexpr int BLOCK_SIZE = 256;

__device__ inline int frequency_index(int i, int n) {
    return (i <= n / 2) ? i : (i - n);
}

__device__ __forceinline__ int pbc_neighbor_index(
    int coord, int dim, int stride, int idx, int delta, int periodic)
{
    int nc = coord + delta;
    if (periodic && dim > 1) {
        if (nc < 0) nc = dim - 1;
        if (nc >= dim) nc = 0;
        return idx + (nc - coord) * stride;
    }
    if (nc < 0 || nc >= dim) return idx;
    return idx + delta * stride;
}

__device__ inline cufftDoubleComplex cadd(cufftDoubleComplex a, cufftDoubleComplex b) {
    return make_cuDoubleComplex(a.x + b.x, a.y + b.y);
}

__device__ inline cufftDoubleComplex cmul(cufftDoubleComplex a, cufftDoubleComplex b) {
    return make_cuDoubleComplex(
        a.x * b.x - a.y * b.y,
        a.x * b.y + a.y * b.x);
}

__device__ inline cufftDoubleComplex cneg(cufftDoubleComplex a) {
    return make_cuDoubleComplex(-a.x, -a.y);
}

__global__ void pack_magnetization_fft_fp64_kernel(
    const double * __restrict__ mx,
    const double * __restrict__ my,
    const double * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    const double * __restrict__ volume_fraction,
    double * __restrict__ fx,
    double * __restrict__ fy,
    double * __restrict__ fz,
    int nx, int ny, int nz,
    int real_pitch_x, int py, int pz,
    int has_active_mask,
    int has_volume_fraction,
    double ms_scalar,
    const double * __restrict__ ms_field)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    int total = real_pitch_x * py * pz;
    if (idx >= total) return;

    int z = (pz == 1) ? 0 : (idx / (py * real_pitch_x));
    int rem = idx - z * py * real_pitch_x;
    int y = rem / real_pitch_x;
    int x = rem - y * real_pitch_x;

    if (x < nx && y < ny && z < nz) {
        int src = z * ny * nx + y * nx + x;
        const double ms = ms_field ? ms_field[src] : ms_scalar;
        if (has_volume_fraction) {
            // T0/T1: φ-weighted packing — M_i = φ_i × Ms × m_i
            double phi = volume_fraction[src];
            fx[idx] = phi * ms * mx[src];
            fy[idx] = phi * ms * my[src];
            fz[idx] = phi * ms * mz[src];
        } else if (!has_active_mask || active_mask[src] != 0) {
            fx[idx] = ms * mx[src];
            fy[idx] = ms * my[src];
            fz[idx] = ms * mz[src];
        } else {
            fx[idx] = 0.0;
            fy[idx] = 0.0;
            fz[idx] = 0.0;
        }
    } else {
        fx[idx] = 0.0;
        fy[idx] = 0.0;
        fz[idx] = 0.0;
    }
}

__global__ void spectral_projection_fp64_kernel(
    cufftDoubleComplex * __restrict__ fx,
    cufftDoubleComplex * __restrict__ fy,
    cufftDoubleComplex * __restrict__ fz,
    int px, int py, int pz,
    int sx,
    double dx, double dy, double dz)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    int total = sx * py * pz;
    if (idx >= total) return;

    int z = (pz == 1) ? 0 : (idx / (py * sx));
    int rem = idx - z * py * sx;
    int y = rem / sx;
    int x = rem - y * sx;

    double lx = px * dx;
    double ly = py * dy;
    double lz = pz * dz;
    double kx = 2.0 * kFullmagPi * static_cast<double>(frequency_index(x, px)) / lx;
    double ky = 2.0 * kFullmagPi * static_cast<double>(frequency_index(y, py)) / ly;
    double kz = 2.0 * kFullmagPi * static_cast<double>(frequency_index(z, pz)) / lz;
    double k2 = kx * kx + ky * ky + kz * kz;

    if (k2 == 0.0) {
        fx[idx] = make_cuDoubleComplex(0.0, 0.0);
        fy[idx] = make_cuDoubleComplex(0.0, 0.0);
        fz[idx] = make_cuDoubleComplex(0.0, 0.0);
        return;
    }

    cufftDoubleComplex mx = fx[idx];
    cufftDoubleComplex my = fy[idx];
    cufftDoubleComplex mz = fz[idx];

    cufftDoubleComplex kdotm = make_cuDoubleComplex(
        kx * mx.x + ky * my.x + kz * mz.x,
        kx * mx.y + ky * my.y + kz * mz.y);

    double sx_f = -kx / k2;
    double sy_f = -ky / k2;
    double sz_f = -kz / k2;

    fx[idx] = make_cuDoubleComplex(kdotm.x * sx_f, kdotm.y * sx_f);
    fy[idx] = make_cuDoubleComplex(kdotm.x * sy_f, kdotm.y * sy_f);
    fz[idx] = make_cuDoubleComplex(kdotm.x * sz_f, kdotm.y * sz_f);
}

__global__ void tensor_convolution_fp64_kernel(
    cufftDoubleComplex * __restrict__ fx,
    cufftDoubleComplex * __restrict__ fy,
    cufftDoubleComplex * __restrict__ fz,
    const cufftDoubleComplex * __restrict__ kxx,
    const cufftDoubleComplex * __restrict__ kyy,
    const cufftDoubleComplex * __restrict__ kzz,
    const cufftDoubleComplex * __restrict__ kxy,
    const cufftDoubleComplex * __restrict__ kxz,
    const cufftDoubleComplex * __restrict__ kyz,
    int total)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= total) return;

    cufftDoubleComplex mx = fx[idx];
    cufftDoubleComplex my = fy[idx];
    cufftDoubleComplex mz = fz[idx];

    cufftDoubleComplex hx = cneg(cadd(cadd(cmul(kxx[idx], mx), cmul(kxy[idx], my)), cmul(kxz[idx], mz)));
    cufftDoubleComplex hy = cneg(cadd(cadd(cmul(kxy[idx], mx), cmul(kyy[idx], my)), cmul(kyz[idx], mz)));
    cufftDoubleComplex hz = cneg(cadd(cadd(cmul(kxz[idx], mx), cmul(kyz[idx], my)), cmul(kzz[idx], mz)));

    fx[idx] = hx;
    fy[idx] = hy;
    fz[idx] = hz;
}

__global__ void unpack_demag_fft_fp64_kernel(
    const double * __restrict__ fx,
    const double * __restrict__ fy,
    const double * __restrict__ fz,
    const uint8_t * __restrict__ active_mask,
    const double * __restrict__ ms_field,
    double * __restrict__ hx,
    double * __restrict__ hy,
    double * __restrict__ hz,
    double * __restrict__ hx_visual,
    double * __restrict__ hy_visual,
    double * __restrict__ hz_visual,
    int nx, int ny, int nz,
    int real_pitch_x, int py,
    int has_active_mask,
    double normalisation)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    int total = nx * ny * nz;
    if (idx >= total) return;

    int z = (nz == 1) ? 0 : (idx / (ny * nx));
    int rem = idx - z * ny * nx;
    int y = rem / nx;
    int x = rem - y * nx;
    int src = z * py * real_pitch_x + y * real_pitch_x + x;

    const double hx_value = fx[src] * normalisation;
    const double hy_value = fy[src] * normalisation;
    const double hz_value = fz[src] * normalisation;
    hx_visual[idx] = hx_value;
    hy_visual[idx] = hy_value;
    hz_visual[idx] = hz_value;

    if ((has_active_mask && active_mask[idx] == 0) ||
        (ms_field != nullptr && ms_field[idx] <= 0.0)) {
        hx[idx] = 0.0;
        hy[idx] = 0.0;
        hz[idx] = 0.0;
        return;
    }

    hx[idx] = hx_value;
    hy[idx] = hy_value;
    hz[idx] = hz_value;
}

__global__ void pack_magnetization_slab_fft_fp64_kernel(
    const double * __restrict__ mx,
    const double * __restrict__ my,
    const double * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    double * __restrict__ fx,
    double * __restrict__ fy,
    double * __restrict__ fz,
    int nx, int ny, int z_min, int z_span,
    int real_pitch_x, int py, int pz,
    int has_active_mask,
    double ms_scalar,
    const double * __restrict__ ms_field)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    int total = real_pitch_x * py * pz;
    if (idx >= total) return;

    int z_local = (pz == 1) ? 0 : (idx / (py * real_pitch_x));
    int rem = idx - z_local * py * real_pitch_x;
    int y = rem / real_pitch_x;
    int x = rem - y * real_pitch_x;

    if (x < nx && y < ny && z_local < z_span) {
        int src = (z_min + z_local) * ny * nx + y * nx + x;
        const double ms = ms_field ? ms_field[src] : ms_scalar;
        if (!has_active_mask || active_mask[src] != 0) {
            fx[idx] = ms * mx[src];
            fy[idx] = ms * my[src];
            fz[idx] = ms * mz[src];
        } else {
            fx[idx] = 0.0;
            fy[idx] = 0.0;
            fz[idx] = 0.0;
        }
    } else {
        fx[idx] = 0.0;
        fy[idx] = 0.0;
        fz[idx] = 0.0;
    }
}

__global__ void unpack_demag_slab_fft_fp64_kernel(
    const double * __restrict__ fx,
    const double * __restrict__ fy,
    const double * __restrict__ fz,
    const uint8_t * __restrict__ active_mask,
    const double * __restrict__ ms_field,
    double * __restrict__ hx,
    double * __restrict__ hy,
    double * __restrict__ hz,
    double * __restrict__ hx_visual,
    double * __restrict__ hy_visual,
    double * __restrict__ hz_visual,
    int nx, int ny, int z_min, int z_span,
    int real_pitch_x, int py,
    int has_active_mask,
    double normalisation)
{
    int slab_idx = blockIdx.x * blockDim.x + threadIdx.x;
    int total = nx * ny * z_span;
    if (slab_idx >= total) return;

    int z_local = (z_span == 1) ? 0 : (slab_idx / (ny * nx));
    int rem = slab_idx - z_local * ny * nx;
    int y = rem / nx;
    int x = rem - y * nx;
    int dst = (z_min + z_local) * ny * nx + y * nx + x;
    int src = z_local * py * real_pitch_x + y * real_pitch_x + x;

    const double hx_value = fx[src] * normalisation;
    const double hy_value = fy[src] * normalisation;
    const double hz_value = fz[src] * normalisation;
    hx_visual[dst] = hx_value;
    hy_visual[dst] = hy_value;
    hz_visual[dst] = hz_value;

    if ((has_active_mask && active_mask[dst] == 0) ||
        (ms_field != nullptr && ms_field[dst] <= 0.0)) {
        hx[dst] = 0.0;
        hy[dst] = 0.0;
        hz[dst] = 0.0;
        return;
    }

    hx[dst] = hx_value;
    hy[dst] = hy_value;
    hz[dst] = hz_value;
}

__global__ void generate_thermal_noise_fp64_kernel(
    double * __restrict__ th_x,
    double * __restrict__ th_y,
    double * __restrict__ th_z,
    const uint8_t * __restrict__ active_mask,
    int n,
    int has_active_mask,
    double thermal_sigma,
    double thermal_base_prefactor,
    double alpha_scalar,
    const double * __restrict__ alpha_field,
    double ms_scalar,
    const double * __restrict__ ms_field,
    uint64_t interval_key)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    if (has_active_mask && active_mask[idx] == 0) {
        th_x[idx] = 0.0;
        th_y[idx] = 0.0;
        th_z[idx] = 0.0;
        return;
    }
    double sigma = thermal_sigma;
    if (alpha_field != nullptr || ms_field != nullptr) {
        const double alpha_i = alpha_field != nullptr ? alpha_field[idx] : alpha_scalar;
        const double ms_i = ms_field != nullptr ? ms_field[idx] : ms_scalar;
        sigma = (thermal_base_prefactor > 0.0 && alpha_i > 0.0 && ms_i > 0.0)
            ? sqrt(thermal_base_prefactor * alpha_i / ms_i)
            : 0.0;
    }
    if (sigma <= 0.0) {
        th_x[idx] = 0.0;
        th_y[idx] = 0.0;
        th_z[idx] = 0.0;
        return;
    }
    curandStatePhilox4_32_10_t state;
    curand_init(interval_key, idx, 0ULL, &state);
    th_x[idx] = sigma * curand_normal_double(&state);
    th_y[idx] = sigma * curand_normal_double(&state);
    th_z[idx] = sigma * curand_normal_double(&state);
}

template<bool with_local_spin_torques>
__global__ void combine_effective_field_fp64_kernel(
    const double * __restrict__ m_x,
    const double * __restrict__ m_y,
    const double * __restrict__ m_z,
    const double * __restrict__ h_ex_x,
    const double * __restrict__ h_ex_y,
    const double * __restrict__ h_ex_z,
    const double * __restrict__ h_demag_x,
    const double * __restrict__ h_demag_y,
    const double * __restrict__ h_demag_z,
    const uint8_t * __restrict__ active_mask,
    double * __restrict__ h_eff_x,
    double * __restrict__ h_eff_y,
    double * __restrict__ h_eff_z,
    int n,
    int enable_exchange,
    int enable_demag,
    int has_active_mask,
    double hx_ext,
    double hy_ext,
    double hz_ext,
    int has_uniaxial_anisotropy,
    double Ku1,
    double Ku2,
    double ux,
    double uy,
    double uz,
    const double * __restrict__ ku1_field,
    const double * __restrict__ ku2_field,
    const double * __restrict__ anis_ux,
    const double * __restrict__ anis_uy,
    const double * __restrict__ anis_uz,
    double ms_scalar,
    const double * __restrict__ ms_field,
    double exchange_stiffness,
    int has_cubic_anisotropy,
    double Kc1,
    double Kc2,
    double Kc3,
    double c1x, double c1y, double c1z,
    double c2x, double c2y, double c2z,
    const double * __restrict__ kc1_field,
    const double * __restrict__ kc2_field,
    const double * __restrict__ kc3_field,
    int has_interfacial_dmi,
    int has_rotated_interfacial_dmi,
    int has_bulk_dmi,
    double D_int,
    double D_rotated,
    double D_bulk,
    CurvilinearDmiDeviceParams curvilinear_dmi,
    int nx, int ny, int nz,
    int periodic_x, int periodic_y, int periodic_z,
    double inv_2dx, double inv_2dy, double inv_2dz,
    const double * __restrict__ thermal_noise_x,
    const double * __restrict__ thermal_noise_y,
    const double * __restrict__ thermal_noise_z,
    int has_thermal_noise,
    // Magnetoelastic (prescribed strain B1/B2)
    int has_magnetoelastic, DevicePrescribedMagneticEnergy prescribed,
    double mel_b1,
    double mel_b2,
    double mel_e11, double mel_e22, double mel_e33,
    double mel_e23, double mel_e13, double mel_e12,
    const double * __restrict__ profile_x,
    const double * __restrict__ profile_y,
    const double * __restrict__ profile_z,
    int has_profile,
    double profile_scale,
    const double * __restrict__ regional_drive_x,
    const double * __restrict__ regional_drive_y,
    const double * __restrict__ regional_drive_z,
    const RegionalFieldDriveParams * __restrict__ regional_drive_params,
    const double * __restrict__ regional_drive_points,
    RegionalFieldDriveHostMultipliers regional_drive_host,
    uint32_t regional_drive_count,
    uint64_t regional_drive_cell_count,
    double evaluation_time_s,
    const uint8_t * __restrict__ frozen_mask,
    int has_frozen_mask,
    double * __restrict__ rhs_x,
    double * __restrict__ rhs_y,
    double * __restrict__ rhs_z,
    double gamma_bar_scalar,
    double alpha_scalar,
    double gamma,
    const double * __restrict__ alpha_field,
    int disable_precession,
    int write_rhs,
    SttParams stt,
    SotParams sot,
    const double * __restrict__ h_mel_coupled_x,
    const double * __restrict__ h_mel_coupled_y,
    const double * __restrict__ h_mel_coupled_z)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    if (has_active_mask && active_mask[idx] == 0) {
        h_eff_x[idx] = 0.0;
        h_eff_y[idx] = 0.0;
        h_eff_z[idx] = 0.0;
        if (write_rhs) {
            rhs_x[idx] = 0.0;
            rhs_y[idx] = 0.0;
            rhs_z[idx] = 0.0;
        }
        return;
    }

    double mx = m_x[idx];
    double my = m_y[idx];
    double mz = m_z[idx];
    // Cellwise material (null pointer keeps the scalar arithmetic unchanged).
    const double ms = ms_field ? ms_field[idx] : ms_scalar;
    if (ms <= 0.0) {
        // Paramagnetic masked cell (Ms_i == 0): exact H_eff = 0, dm/dt = 0, zero NaN/Inf.
        h_eff_x[idx] = 0.0;
        h_eff_y[idx] = 0.0;
        h_eff_z[idx] = 0.0;
        if (write_rhs) {
            rhs_x[idx] = 0.0;
            rhs_y[idx] = 0.0;
            rhs_z[idx] = 0.0;
        }
        return;
    }
    const double alpha = alpha_field ? alpha_field[idx] : alpha_scalar;
    const double gamma_bar =
        alpha_field ? gamma / (1.0 + alpha * alpha) : gamma_bar_scalar;

    double hx = hx_ext;
    double hy = hy_ext;
    double hz = hz_ext;

    if (has_uniaxial_anisotropy && ms > 0.0) {
        double mu0 = 4.0 * kFullmagPi * 1e-7;
        double ku1_val = ku1_field ? ku1_field[idx] : Ku1;
        double ku2_val = ku2_field ? ku2_field[idx] : Ku2;
        const double u_x = anis_ux ? anis_ux[idx] : ux;
        const double u_y = anis_uy ? anis_uy[idx] : uy;
        const double u_z = anis_uz ? anis_uz[idx] : uz;

        double m_dot_u = mx * u_x + my * u_y + mz * u_z;
        double prefactor = 2.0 / (mu0 * ms);

        double term = prefactor * (ku1_val * m_dot_u + 2.0 * ku2_val * m_dot_u * m_dot_u * m_dot_u);

        hx += term * u_x;
        hy += term * u_y;
        hz += term * u_z;
    }

    if (has_cubic_anisotropy && ms > 0.0) {
        double mu0 = 4.0 * kFullmagPi * 1e-7;
        double kc1_val = kc1_field ? kc1_field[idx] : Kc1;
        double kc2_val = kc2_field ? kc2_field[idx] : Kc2;
        double kc3_val = kc3_field ? kc3_field[idx] : Kc3;
        double inv_mu0Ms = 1.0 / (mu0 * ms);
        
        double c3x = c1y * c2z - c1z * c2y;
        double c3y = c1z * c2x - c1x * c2z;
        double c3z = c1x * c2y - c1y * c2x;
        
        double m1 = mx * c1x + my * c1y + mz * c1z;
        double m2 = mx * c2x + my * c2y + mz * c2z;
        double m3 = mx * c3x + my * c3y + mz * c3z;
        
        double m1sq = m1 * m1, m2sq = m2 * m2, m3sq = m3 * m3;
        double sigma = m1sq * m2sq + m2sq * m3sq + m1sq * m3sq;
        
        double pf1 = -2.0 * kc1_val * inv_mu0Ms;
        double pf2 = -2.0 * kc2_val * inv_mu0Ms;
        double pf3 = -4.0 * kc3_val * inv_mu0Ms;
        
        double g1 = pf1 * m1 * (m2sq + m3sq) + pf2 * m1 * m2sq * m3sq + pf3 * sigma * m1 * (m2sq + m3sq);
        double g2 = pf1 * m2 * (m1sq + m3sq) + pf2 * m1sq * m2 * m3sq + pf3 * sigma * m2 * (m1sq + m3sq);
        double g3 = pf1 * m3 * (m1sq + m2sq) + pf2 * m1sq * m2sq * m3 + pf3 * sigma * m3 * (m1sq + m2sq);
        
        hx += g1 * c1x + g2 * c2x + g3 * c3x;
        hy += g1 * c1y + g2 * c2y + g3 * c3y;
        hz += g1 * c1z + g2 * c2z + g3 * c3z;
    }

    // --- DMI (MuMax-compatible natural free-surface boundary conditions) ---
    if ((has_interfacial_dmi || has_rotated_interfacial_dmi || has_bulk_dmi) && ms > 0.0) {
        int iz = idx / (ny * nx);
        int rem = idx - iz * ny * nx;
        int iy = rem / nx;
        int ix = rem - iy * nx;

        int xm = pbc_neighbor_index(ix, nx, 1, idx, -1, periodic_x);
        int xp = pbc_neighbor_index(ix, nx, 1, idx, 1, periodic_x);
        int ym = pbc_neighbor_index(iy, ny, nx, idx, -1, periodic_y);
        int yp = pbc_neighbor_index(iy, ny, nx, idx, 1, periodic_y);
        int zm = pbc_neighbor_index(iz, nz, nx * ny, idx, -1, periodic_z);
        int zp = pbc_neighbor_index(iz, nz, nx * ny, idx, 1, periodic_z);

        bool missing_xm = !periodic_x && ix == 0;
        bool missing_xp = !periodic_x && ix == nx - 1;
        bool missing_ym = !periodic_y && iy == 0;
        bool missing_yp = !periodic_y && iy == ny - 1;
        bool missing_zm = !periodic_z && iz == 0;
        bool missing_zp = !periodic_z && iz == nz - 1;
        if (has_active_mask) {
            missing_xm = missing_xm || active_mask[xm] == 0;
            missing_xp = missing_xp || active_mask[xp] == 0;
            missing_ym = missing_ym || active_mask[ym] == 0;
            missing_yp = missing_yp || active_mask[yp] == 0;
            missing_zm = missing_zm || active_mask[zm] == 0;
            missing_zp = missing_zp || active_mask[zp] == 0;
            if (missing_xm) xm = idx;
            if (missing_xp) xp = idx;
            if (missing_ym) ym = idx;
            if (missing_yp) yp = idx;
            if (missing_zm) zm = idx;
            if (missing_zp) zp = idx;
        }

        double mu0 = 4.0 * kFullmagPi * 1e-7;
        double dmi_pf = 2.0 / (mu0 * ms);

        const DmiMissingFaces missing{
            missing_xp, missing_xm, missing_yp, missing_ym, missing_zp, missing_zm};
        if (has_interfacial_dmi) {
            if (curvilinear_dmi.enabled) {
                double rx = 0.0, ry = 0.0, rz = 0.0, phi_i = 1.0;
                bond_moriya_dmi_residual_fp64(
                    curvilinear_dmi,
                    static_cast<uint64_t>(idx),
                    static_cast<uint32_t>(ix),
                    static_cast<uint32_t>(iy),
                    static_cast<uint32_t>(iz),
                    static_cast<uint32_t>(nx),
                    static_cast<uint32_t>(ny),
                    static_cast<uint32_t>(nz),
                    periodic_x, periodic_y, periodic_z,
                    2.0 * inv_2dx, 2.0 * inv_2dy, 2.0 * inv_2dz,
                    m_x, m_y, m_z,
                    active_mask, has_active_mask,
                    nullptr, 0u,
                    rx, ry, rz, phi_i);
                if (phi_i > 0.0) {
                    const double inv_bm = -1.0 / (mu0 * ms * phi_i);
                    hx += inv_bm * rx;
                    hy += inv_bm * ry;
                    hz += inv_bm * rz;
                }
            } else {
                const double mxm = m_x[xm], mzm = m_z[xm];
                const double mxp = m_x[xp], mzp = m_z[xp];
                const double myym = m_y[ym], mzym = m_z[ym];
                const double myyP = m_y[yp], mzyP = m_z[yp];
                // Interfacial DMI: H_x = D*(dmz/dx), H_y = D*(dmz/dy), H_z = -D*(dmx/dx + dmy/dy)
                double dmz_dx = (mzp - mzm) * inv_2dx;
                double dmz_dy = (mzyP - mzym) * inv_2dy;
                double dmx_dx = (mxp - mxm) * inv_2dx;
                double dmy_dy = (myyP - myym) * inv_2dy;

                hx += dmi_pf * D_int * dmz_dx;
                hy += dmi_pf * D_int * dmz_dy;
                hz -= dmi_pf * D_int * (dmx_dx + dmy_dy);
                add_interfacial_dmi_boundary_correction(
                    mx, my, mz, dmi_pf, D_int, inv_2dx, inv_2dy, missing, hx, hy, hz);
            }
        }

        if (has_rotated_interfacial_dmi) {
            const double dmz_dx = (m_z[xp] - m_z[xm]) * inv_2dx;
            const double dmy_dy = (m_y[yp] - m_y[ym]) * inv_2dy;
            const double dmx_dy = (m_x[yp] - m_x[ym]) * inv_2dy;
            const double dmx_dx = (m_x[xp] - m_x[xm]) * inv_2dx;
            hx += dmi_pf * D_rotated * (dmz_dx - dmy_dy);
            hy += dmi_pf * D_rotated * dmx_dy;
            hz -= dmi_pf * D_rotated * dmx_dx;
            add_rotated_interfacial_dmi_boundary_correction(
                mx, my, mz, dmi_pf, D_rotated, inv_2dx, inv_2dy, missing, hx, hy, hz);
        }

        if (has_bulk_dmi) {
            // Bulk DMI: H = -2D * curl(m) / (mu0 Ms)
            double dmz_dy = (m_z[yp] - m_z[ym]) * inv_2dy;
            double dmy_dz = (m_y[zp] - m_y[zm]) * inv_2dz;
            double dmx_dz = (m_x[zp] - m_x[zm]) * inv_2dz;
            double dmz_dx = (m_z[xp] - m_z[xm]) * inv_2dx;
            double dmy_dx = (m_y[xp] - m_y[xm]) * inv_2dx;
            double dmx_dy = (m_x[yp] - m_x[ym]) * inv_2dy;

            hx -= dmi_pf * D_bulk * (dmz_dy - dmy_dz);
            hy -= dmi_pf * D_bulk * (dmx_dz - dmz_dx);
            hz -= dmi_pf * D_bulk * (dmy_dx - dmx_dy);
            add_bulk_dmi_boundary_correction(
                mx, my, mz, dmi_pf, D_bulk, inv_2dx, inv_2dy, inv_2dz,
                missing, hx, hy, hz);
        }
    }

    // --- Magnetoelastic field (prescribed strain B1/B2) ---
    // Tensor shear strain ε_jk (half the Voigt engineering value), note 0700:
    // H_mel,x = −(2 B1 mx ε11 + 2 B2 (my ε12 + mz ε13)) / (μ0 Ms_i)
    // H_mel,y = −(2 B1 my ε22 + 2 B2 (mx ε12 + mz ε23)) / (μ0 Ms_i)
    // H_mel,z = −(2 B1 mz ε33 + 2 B2 (mx ε13 + my ε23)) / (μ0 Ms_i)
    if (h_mel_coupled_x != nullptr) {
        hx += h_mel_coupled_x[idx];
        hy += h_mel_coupled_y[idx];
        hz += h_mel_coupled_z[idx];
    } else if (prescribed.coefficients) {
        add_prescribed_mel_field(prescribed, idx, mx, my, mz, ms, hx, hy, hz);
    } else if (has_magnetoelastic && ms > 0.0) {
        double mu0 = 4.0 * kFullmagPi * 1e-7;
        double inv_mu0_ms = -1.0 / (mu0 * ms);
        hx += inv_mu0_ms * (2.0 * mel_b1 * mx * mel_e11 + 2.0 * mel_b2 * (my * mel_e12 + mz * mel_e13));
        hy += inv_mu0_ms * (2.0 * mel_b1 * my * mel_e22 + 2.0 * mel_b2 * (mx * mel_e12 + mz * mel_e23));
        hz += inv_mu0_ms * (2.0 * mel_b1 * mz * mel_e33 + 2.0 * mel_b2 * (mx * mel_e13 + my * mel_e23));
    }

    if (enable_exchange) {
        hx += h_ex_x[idx];
        hy += h_ex_y[idx];
        hz += h_ex_z[idx];
    }
    if (enable_demag) {
        hx += h_demag_x[idx];
        hy += h_demag_y[idx];
        hz += h_demag_z[idx];
    }

    // --- Thermal noise (cached per accepted step interval) ---
    if (has_thermal_noise) {
        hx += thermal_noise_x[idx];
        hy += thermal_noise_y[idx];
        hz += thermal_noise_z[idx];
    }

    if (has_profile) {
        hx += profile_scale * profile_x[idx];
        hy += profile_scale * profile_y[idx];
        hz += profile_scale * profile_z[idx];
    }

    hx += regional_field_drive_component(
        regional_drive_x, regional_drive_params, regional_drive_points, regional_drive_host,
        regional_drive_count, regional_drive_cell_count, idx, evaluation_time_s);
    hy += regional_field_drive_component(
        regional_drive_y, regional_drive_params, regional_drive_points, regional_drive_host,
        regional_drive_count, regional_drive_cell_count, idx, evaluation_time_s);
    hz += regional_field_drive_component(
        regional_drive_z, regional_drive_params, regional_drive_points, regional_drive_host,
        regional_drive_count, regional_drive_cell_count, idx, evaluation_time_s);

    h_eff_x[idx] = hx;
    h_eff_y[idx] = hy;
    h_eff_z[idx] = hz;

    if (write_rhs) {
        const double px = my * hz - mz * hy;
        const double py = mz * hx - mx * hz;
        const double pz = mx * hy - my * hx;
        const double dx = my * pz - mz * py;
        const double dy = mz * px - mx * pz;
        const double dz = mx * py - my * px;
        const double precession_scale = disable_precession ? 0.0 : 1.0;
        if (has_frozen_mask && frozen_mask[idx] != 0) {
            rhs_x[idx] = 0.0;
            rhs_y[idx] = 0.0;
            rhs_z[idx] = 0.0;
        } else {
            double local_rhs_x = -gamma_bar * (precession_scale * px + alpha * dx);
            double local_rhs_y = -gamma_bar * (precession_scale * py + alpha * dy);
            double local_rhs_z = -gamma_bar * (precession_scale * pz + alpha * dz);
            if constexpr (with_local_spin_torques) {
                add_prescribed_spin_torques_fp64(
                    idx, mx, my, mz, alpha, stt, sot, local_rhs_x, local_rhs_y, local_rhs_z);
            }
            rhs_x[idx] = local_rhs_x;
            rhs_y[idx] = local_rhs_y;
            rhs_z[idx] = local_rhs_z;
        }
    }
}

__global__ void anisotropy_field_fp64_kernel(
    const double * __restrict__ m_x,
    const double * __restrict__ m_y,
    const double * __restrict__ m_z,
    const uint8_t * __restrict__ active_mask,
    double * __restrict__ h_ani_x,
    double * __restrict__ h_ani_y,
    double * __restrict__ h_ani_z,
    int n,
    int has_active_mask,
    int has_uniaxial_anisotropy,
    double Ku1,
    double Ku2,
    double ux,
    double uy,
    double uz,
    const double * __restrict__ ku1_field,
    const double * __restrict__ ku2_field,
    const double * __restrict__ anis_ux,
    const double * __restrict__ anis_uy,
    const double * __restrict__ anis_uz,
    double ms_scalar,
    const double * __restrict__ ms_field,
    int has_cubic_anisotropy,
    double Kc1,
    double Kc2,
    double Kc3,
    double c1x, double c1y, double c1z,
    double c2x, double c2y, double c2z,
    const double * __restrict__ kc1_field,
    const double * __restrict__ kc2_field,
    const double * __restrict__ kc3_field)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    double hx = 0.0;
    double hy = 0.0;
    double hz = 0.0;

    if (!has_active_mask || active_mask[idx] != 0) {
        double mx = m_x[idx];
        double my = m_y[idx];
        double mz = m_z[idx];
        const double ms = ms_field ? ms_field[idx] : ms_scalar;

        if (has_uniaxial_anisotropy && ms > 0.0) {
            double mu0 = 4.0 * kFullmagPi * 1e-7;
            double ku1_val = ku1_field ? ku1_field[idx] : Ku1;
            double ku2_val = ku2_field ? ku2_field[idx] : Ku2;
            const double u_x = anis_ux ? anis_ux[idx] : ux;
            const double u_y = anis_uy ? anis_uy[idx] : uy;
            const double u_z = anis_uz ? anis_uz[idx] : uz;
            double m_dot_u = mx * u_x + my * u_y + mz * u_z;
            double prefactor = 2.0 / (mu0 * ms);
            double term = prefactor * (ku1_val * m_dot_u + 2.0 * ku2_val * m_dot_u * m_dot_u * m_dot_u);
            hx += term * u_x;
            hy += term * u_y;
            hz += term * u_z;
        }

        if (has_cubic_anisotropy && ms > 0.0) {
            double mu0 = 4.0 * kFullmagPi * 1e-7;
            double kc1_val = kc1_field ? kc1_field[idx] : Kc1;
            double kc2_val = kc2_field ? kc2_field[idx] : Kc2;
            double kc3_val = kc3_field ? kc3_field[idx] : Kc3;
            double inv_mu0Ms = 1.0 / (mu0 * ms);

            double c3x = c1y * c2z - c1z * c2y;
            double c3y = c1z * c2x - c1x * c2z;
            double c3z = c1x * c2y - c1y * c2x;

            double m1 = mx * c1x + my * c1y + mz * c1z;
            double m2 = mx * c2x + my * c2y + mz * c2z;
            double m3 = mx * c3x + my * c3y + mz * c3z;

            double m1sq = m1 * m1;
            double m2sq = m2 * m2;
            double m3sq = m3 * m3;
            double sigma = m1sq * m2sq + m2sq * m3sq + m1sq * m3sq;

            double pf1 = -2.0 * kc1_val * inv_mu0Ms;
            double pf2 = -2.0 * kc2_val * inv_mu0Ms;
            double pf3 = -4.0 * kc3_val * inv_mu0Ms;

            double g1 = pf1 * m1 * (m2sq + m3sq) + pf2 * m1 * m2sq * m3sq + pf3 * sigma * m1 * (m2sq + m3sq);
            double g2 = pf1 * m2 * (m1sq + m3sq) + pf2 * m1sq * m2 * m3sq + pf3 * sigma * m2 * (m1sq + m3sq);
            double g3 = pf1 * m3 * (m1sq + m2sq) + pf2 * m1sq * m2sq * m3 + pf3 * sigma * m3 * (m1sq + m2sq);

            hx += g1 * c1x + g2 * c2x + g3 * c3x;
            hy += g1 * c1y + g2 * c2y + g3 * c3y;
            hz += g1 * c1z + g2 * c2z + g3 * c3z;
        }
    }

    h_ani_x[idx] = hx;
    h_ani_y[idx] = hy;
    h_ani_z[idx] = hz;
}

} // namespace

void launch_partition_tensor_fp64(
    cufftDoubleComplex *field, const cufftDoubleComplex *kernel,
    int count, cudaStream_t stream)
{
    const size_t n = count;
    const int blocks = (count + BLOCK_SIZE - 1) / BLOCK_SIZE;
    tensor_convolution_fp64_kernel<<<blocks, BLOCK_SIZE, 0, stream>>>(
        field, field + n, field + 2 * n, kernel, kernel + n, kernel + 2 * n,
        kernel + 3 * n, kernel + 4 * n, kernel + 5 * n, count);
}

void launch_demag_field_fp64(Context &ctx) {
    launch_demag_field_fp64_with_plan(ctx, ctx.distributed_fft_2d);
}

void launch_demag_field_fp64_with_plan(Context &ctx, DistributedFFT2D *distributed) {
    if (!ctx.enable_demag) {
        return;
    }

    if (!ctx.has_demag_tensor_kernel) {
        static bool warned = false;
        if (!warned) {
            fprintf(stderr, "[fullmag] WARNING: demag enabled but no Newell tensor kernel "
                "loaded — using spectral projection fallback (inaccurate for finite cells)\n");
            warned = true;
        }
    }

    if (!ctx.fft_plan_valid || !ctx.fft_plan_inv_valid || !ctx.fft_x || ctx.fft_half_nx == 0) {
        ctx.last_error = "launch_demag_field_fp64: demag FFT workspace is not initialized";
        return;
    }

    int real_pitch_x = static_cast<int>(ctx.fft_half_nx * 2u);
    int total_real = static_cast<int>(ctx.fft_real_stride);
    int grid_real = (total_real + BLOCK_SIZE - 1) / BLOCK_SIZE;
    int total_half = static_cast<int>(ctx.fft_half_cell_count);
    int grid_half = (total_half + BLOCK_SIZE - 1) / BLOCK_SIZE;
    int total_physical = static_cast<int>(ctx.cell_count);
    int grid_physical = (total_physical + BLOCK_SIZE - 1) / BLOCK_SIZE;
    cudaStream_t stream = context_compute_stream(ctx);
    if (!context_begin_compute_stream_work(ctx, "launch_demag_field_fp64")) {
        return;
    }

    if (ctx.demag_z_slab_active) {
        pack_magnetization_slab_fft_fp64_kernel<<<grid_real, BLOCK_SIZE, 0, stream>>>(
            static_cast<const double*>(ctx.m.x),
            static_cast<const double*>(ctx.m.y),
            static_cast<const double*>(ctx.m.z),
            ctx.active_mask,
            static_cast<double*>(ctx.fft_x),
            static_cast<double*>(ctx.fft_y),
            static_cast<double*>(ctx.fft_z),
            static_cast<int>(ctx.nx),
            static_cast<int>(ctx.ny),
            static_cast<int>(ctx.demag_z_min),
            static_cast<int>(ctx.demag_z_span),
            real_pitch_x,
            static_cast<int>(ctx.fft_ny),
            static_cast<int>(ctx.fft_nz),
            ctx.has_active_mask ? 1 : 0,
            ctx.Ms,
            ctx.ms_field);
    } else {
        pack_magnetization_fft_fp64_kernel<<<grid_real, BLOCK_SIZE, 0, stream>>>(
            static_cast<const double*>(ctx.m.x),
            static_cast<const double*>(ctx.m.y),
            static_cast<const double*>(ctx.m.z),
            ctx.active_mask,
            ctx.volume_fraction,
            static_cast<double*>(ctx.fft_x),
            static_cast<double*>(ctx.fft_y),
            static_cast<double*>(ctx.fft_z),
            static_cast<int>(ctx.nx),
            static_cast<int>(ctx.ny),
            static_cast<int>(ctx.nz),
            real_pitch_x,
            static_cast<int>(ctx.fft_ny),
            static_cast<int>(ctx.fft_nz),
            ctx.has_active_mask ? 1 : 0,
            (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0,
            ctx.Ms,
            ctx.ms_field);
    }

    if (distributed) {
        if (!execute_distributed_fft_2d(ctx, *distributed)) {
            context_end_compute_stream_work(ctx, "launch_demag_field_fp64");
            return;
        }
        ++ctx.endpoint_field_cache.demag_forward_fft_count;
    } else {
        cufftResult err = cufftExecD2Z(
            ctx.fft_plan,
            static_cast<cufftDoubleReal*>(ctx.fft_x),
            static_cast<cufftDoubleComplex*>(ctx.fft_x));
        if (err != CUFFT_SUCCESS) {
            set_cufft_error(ctx, "cufftExecD2Z(batch, forward)", err);
            context_end_compute_stream_work(ctx, "launch_demag_field_fp64");
            return;
        }
        ++ctx.endpoint_field_cache.demag_forward_fft_count;

        if (ctx.has_demag_tensor_kernel) {
            tensor_convolution_fp64_kernel<<<grid_half, BLOCK_SIZE, 0, stream>>>(
                static_cast<cufftDoubleComplex*>(ctx.fft_x),
                static_cast<cufftDoubleComplex*>(ctx.fft_y),
                static_cast<cufftDoubleComplex*>(ctx.fft_z),
                static_cast<const cufftDoubleComplex*>(ctx.demag_kernel.xx),
                static_cast<const cufftDoubleComplex*>(ctx.demag_kernel.yy),
                static_cast<const cufftDoubleComplex*>(ctx.demag_kernel.zz),
                static_cast<const cufftDoubleComplex*>(ctx.demag_kernel.xy),
                static_cast<const cufftDoubleComplex*>(ctx.demag_kernel.xz),
                static_cast<const cufftDoubleComplex*>(ctx.demag_kernel.yz),
                total_half);
        } else {
            spectral_projection_fp64_kernel<<<grid_half, BLOCK_SIZE, 0, stream>>>(
                static_cast<cufftDoubleComplex*>(ctx.fft_x),
                static_cast<cufftDoubleComplex*>(ctx.fft_y),
                static_cast<cufftDoubleComplex*>(ctx.fft_z),
                static_cast<int>(ctx.fft_nx),
                static_cast<int>(ctx.fft_ny),
                static_cast<int>(ctx.fft_nz),
                static_cast<int>(ctx.fft_half_nx),
                ctx.dx,
                ctx.dy,
                ctx.dz);
        }

        err = cufftExecZ2D(
            ctx.fft_plan_inv,
            static_cast<cufftDoubleComplex*>(ctx.fft_x),
            static_cast<cufftDoubleReal*>(ctx.fft_x));
        if (err != CUFFT_SUCCESS) {
            set_cufft_error(ctx, "cufftExecZ2D(batch, inverse)", err);
            context_end_compute_stream_work(ctx, "launch_demag_field_fp64");
            return;
        }
    }
    ++ctx.endpoint_field_cache.demag_inverse_fft_count;

    if (ctx.demag_z_slab_active) {
        const int total_slab = static_cast<int>(
            static_cast<uint64_t>(ctx.nx) * ctx.ny * ctx.demag_z_span);
        const int grid_slab = (total_slab + BLOCK_SIZE - 1) / BLOCK_SIZE;
        unpack_demag_slab_fft_fp64_kernel<<<grid_slab, BLOCK_SIZE, 0, stream>>>(
            static_cast<const double*>(ctx.fft_x),
            static_cast<const double*>(ctx.fft_y),
            static_cast<const double*>(ctx.fft_z),
            ctx.active_mask,
            ctx.ms_field,
            static_cast<double*>(ctx.h_demag.x),
            static_cast<double*>(ctx.h_demag.y),
            static_cast<double*>(ctx.h_demag.z),
            static_cast<double*>(ctx.h_demag_visual.x),
            static_cast<double*>(ctx.h_demag_visual.y),
            static_cast<double*>(ctx.h_demag_visual.z),
            static_cast<int>(ctx.nx),
            static_cast<int>(ctx.ny),
            static_cast<int>(ctx.demag_z_min),
            static_cast<int>(ctx.demag_z_span),
            real_pitch_x,
            static_cast<int>(ctx.fft_ny),
            ctx.has_active_mask ? 1 : 0,
            1.0 / static_cast<double>(ctx.fft_cell_count));
    } else {
        unpack_demag_fft_fp64_kernel<<<grid_physical, BLOCK_SIZE, 0, stream>>>(
            static_cast<const double*>(ctx.fft_x),
            static_cast<const double*>(ctx.fft_y),
            static_cast<const double*>(ctx.fft_z),
            ctx.active_mask,
            ctx.ms_field,
            static_cast<double*>(ctx.h_demag.x),
            static_cast<double*>(ctx.h_demag.y),
            static_cast<double*>(ctx.h_demag.z),
            static_cast<double*>(ctx.h_demag_visual.x),
            static_cast<double*>(ctx.h_demag_visual.y),
            static_cast<double*>(ctx.h_demag_visual.z),
            static_cast<int>(ctx.nx),
            static_cast<int>(ctx.ny),
            static_cast<int>(ctx.nz),
            real_pitch_x,
            static_cast<int>(ctx.fft_ny),
            ctx.has_active_mask ? 1 : 0,
            1.0 / static_cast<double>(ctx.fft_cell_count));
    }

    // Sparse boundary correction: H_demag += H_corr
    if (ctx.has_demag_boundary_corr && ctx.demag_corr_target_count > 0) {
        int corr_grid = (ctx.demag_corr_target_count + BLOCK_SIZE - 1) / BLOCK_SIZE;
        demag_boundary_correction_fp64_kernel<<<corr_grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<double*>(ctx.h_demag.x),
            static_cast<double*>(ctx.h_demag.y),
            static_cast<double*>(ctx.h_demag.z),
            static_cast<const double*>(ctx.m.x),
            static_cast<const double*>(ctx.m.y),
            static_cast<const double*>(ctx.m.z),
            ctx.volume_fraction,
            ctx.demag_corr_target_idx,
            ctx.demag_corr_source_idx,
            ctx.demag_corr_tensor,
            ctx.Ms,
            ctx.demag_corr_target_count,
            ctx.demag_corr_stencil_size);
        demag_boundary_correction_fp64_kernel<<<corr_grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<double*>(ctx.h_demag_visual.x),
            static_cast<double*>(ctx.h_demag_visual.y),
            static_cast<double*>(ctx.h_demag_visual.z),
            static_cast<const double*>(ctx.m.x),
            static_cast<const double*>(ctx.m.y),
            static_cast<const double*>(ctx.m.z),
            ctx.volume_fraction,
            ctx.demag_corr_target_idx,
            ctx.demag_corr_source_idx,
            ctx.demag_corr_tensor,
            ctx.Ms,
            ctx.demag_corr_target_count,
            ctx.demag_corr_stencil_size);
    }

    const cudaError_t launch_error = cudaGetLastError();
    if (launch_error != cudaSuccess) {
        set_cuda_error(ctx, "launch_demag_field_fp64", launch_error);
        context_end_compute_stream_work(ctx, "launch_demag_field_fp64");
        return;
    }
    if (context_end_compute_stream_work(ctx, "launch_demag_field_fp64")) {
        ++ctx.endpoint_field_cache.demag_evaluation_count;
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_DEMAG);
        if (ctx.has_demag_boundary_corr) {
            fullmag_fdm_note_operator_device_execution(
                ctx, FULLMAG_FDM_OPERATOR_BOUNDARY_CORRECTION);
        }
    }
}

/* ── Axpy kernel: dst += scale * src  (for Oersted field addition) ── */
template<bool with_local_spin_torques = false>
static void launch_effective_field_fp64_impl(
    Context &ctx,
    double evaluation_time,
    cudaStream_t stream,
    DeviceVectorField *rhs_out,
    const SttParams &stt = {},
    const SotParams &sot = {}) {
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + BLOCK_SIZE - 1) / BLOCK_SIZE;

    // Compute thermal noise amplitude (FDT) and populate per-step RNG cache once per (step, dt).
    // Suppress Brown LLG noise when LLB is active (LLB owns its own transverse+longitudinal FDT noise).
    const double thermal_dt = ctx.trial_dt > 0.0 ? ctx.trial_dt : ctx.current_dt;
    double thermal_base_prefactor = 0.0;
    if (!ctx.has_llb && ctx.temperature > 0.0 && thermal_dt > 0.0) {
        double MU0 = 4.0 * kFullmagPi * 1e-7;
        double KB = 1.380649e-23;
        double V = ctx.dx * ctx.dy * ctx.dz;
        thermal_base_prefactor = 2.0 * KB * ctx.temperature / (ctx.gamma * MU0 * V * thermal_dt);
        if (ctx.Ms > 0.0) {
            ctx.thermal_sigma = sqrt(2.0 * ctx.alpha * KB * ctx.temperature / (ctx.gamma * MU0 * ctx.Ms * V * thermal_dt));
        } else {
            ctx.thermal_sigma = 0.0;
        }
    } else {
        ctx.thermal_sigma = 0.0;
    }
    const bool thermal_active =
        !ctx.has_llb &&
        ctx.temperature > 0.0 && thermal_dt > 0.0 &&
        (ctx.thermal_sigma > 0.0 ||
         (thermal_base_prefactor > 0.0 &&
          (ctx.alpha_field != nullptr || ctx.ms_field != nullptr)));
    const bool has_thermal_cache =
        thermal_active &&
        ctx.thermal_noise.x != nullptr &&
        ctx.thermal_noise.y != nullptr &&
        ctx.thermal_noise.z != nullptr;
    if (has_thermal_cache) {
        const uint64_t dt_bits = endpoint_cache_double_bits(thermal_dt);
        const uint64_t temperature_bits = endpoint_cache_double_bits(ctx.temperature);
        const bool cache_hit =
            ctx.thermal_noise_cache_valid &&
            ctx.thermal_noise_cached_step_index == ctx.accepted_step_index &&
            ctx.thermal_noise_cached_dt_bits == dt_bits &&
            ctx.thermal_noise_cached_temperature_bits == temperature_bits &&
            ctx.thermal_noise_cached_seed == ctx.thermal_seed;
        if (!cache_hit) {
            generate_thermal_noise_fp64_kernel<<<grid, BLOCK_SIZE, 0, stream>>>(
                static_cast<double*>(ctx.thermal_noise.x),
                static_cast<double*>(ctx.thermal_noise.y),
                static_cast<double*>(ctx.thermal_noise.z),
                ctx.active_mask,
                n,
                ctx.has_active_mask ? 1 : 0,
                ctx.thermal_sigma,
                thermal_base_prefactor,
                ctx.alpha,
                ctx.alpha_field,
                ctx.Ms,
                ctx.ms_field,
                thermal_interval_key(ctx.thermal_seed, ctx.thermal_interval_offset + ctx.accepted_step_index));
            ctx.thermal_noise_cache_valid = true;
            ctx.thermal_noise_cached_step_index = ctx.accepted_step_index;
            ctx.thermal_noise_cached_dt_bits = dt_bits;
            ctx.thermal_noise_cached_temperature_bits = temperature_bits;
            ctx.thermal_noise_cached_seed = ctx.thermal_seed;
            ctx.thermal_rng_draws += 3 * ctx.cell_count;
        }
    }

    const bool has_profile =
        ctx.has_static_external_field_profile || ctx.has_oersted_field;
    const double profile_scale = ctx.has_static_external_field_profile
        ? 1.0
        : (ctx.has_oersted_field ? oersted_field_scale(ctx, evaluation_time) : 0.0);
    const bool write_rhs = rhs_out != nullptr;
    const double gamma_bar = ctx.gamma / (1.0 + ctx.alpha * ctx.alpha);

    combine_effective_field_fp64_kernel<with_local_spin_torques><<<
        grid, BLOCK_SIZE, 0, stream>>>(
        static_cast<const double*>(ctx.m.x),
        static_cast<const double*>(ctx.m.y),
        static_cast<const double*>(ctx.m.z),
        static_cast<const double*>(ctx.h_ex.x),
        static_cast<const double*>(ctx.h_ex.y),
        static_cast<const double*>(ctx.h_ex.z),
        static_cast<const double*>(ctx.h_demag.x),
        static_cast<const double*>(ctx.h_demag.y),
        static_cast<const double*>(ctx.h_demag.z),
        ctx.active_mask,
        static_cast<double*>(ctx.work.x),
        static_cast<double*>(ctx.work.y),
        static_cast<double*>(ctx.work.z),
        n,
        ctx.enable_exchange ? 1 : 0,
        ctx.enable_demag ? 1 : 0,
        ctx.has_active_mask ? 1 : 0,
        ctx.has_external_field ? ctx.external_field[0] : 0.0,
        ctx.has_external_field ? ctx.external_field[1] : 0.0,
        ctx.has_external_field ? ctx.external_field[2] : 0.0,
        ctx.has_uniaxial_anisotropy ? 1 : 0,
        ctx.Ku1,
        ctx.Ku2,
        ctx.anisU[0],
        ctx.anisU[1],
        ctx.anisU[2],
        ctx.ku1_field,
        ctx.ku2_field,
        ctx.anisotropy_axis_x,
        ctx.anisotropy_axis_y,
        ctx.anisotropy_axis_z,
        ctx.Ms,
        ctx.ms_field,
        ctx.A,
        ctx.has_cubic_anisotropy ? 1 : 0,
        ctx.Kc1,
        ctx.Kc2,
        ctx.Kc3,
        ctx.cubic_axis1[0], ctx.cubic_axis1[1], ctx.cubic_axis1[2],
        ctx.cubic_axis2[0], ctx.cubic_axis2[1], ctx.cubic_axis2[2],
        ctx.kc1_field,
        ctx.kc2_field,
        ctx.kc3_field,
        ctx.has_interfacial_dmi ? 1 : 0,
        ctx.has_rotated_interfacial_dmi ? 1 : 0,
        ctx.has_bulk_dmi ? 1 : 0,
        ctx.D_interfacial,
        ctx.D_rotated_interfacial,
        ctx.D_bulk,
        make_single_grid_curvilinear_dmi_params(ctx),
        static_cast<int>(ctx.nx), static_cast<int>(ctx.ny), static_cast<int>(ctx.nz),
        ctx.periodic_x ? 1 : 0, ctx.periodic_y ? 1 : 0, ctx.periodic_z ? 1 : 0,
        0.5 / ctx.dx, 0.5 / ctx.dy, 0.5 / ctx.dz,
        static_cast<const double*>(ctx.thermal_noise.x),
        static_cast<const double*>(ctx.thermal_noise.y),
        static_cast<const double*>(ctx.thermal_noise.z),
        has_thermal_cache ? 1 : 0,
        // Magnetoelastic
        (ctx.elasto_ws == nullptr && ctx.has_magnetoelastic) ? 1 : 0, ctx.prescribed_mel,
        ctx.mel_b1,
        ctx.mel_b2,
        ctx.mel_strain[0], ctx.mel_strain[1], ctx.mel_strain[2],  // e11, e22, e33
        ctx.mel_strain[3] * 0.5, ctx.mel_strain[4] * 0.5, ctx.mel_strain[5] * 0.5,
        static_cast<const double*>(ctx.h_oe_static.x),
        static_cast<const double*>(ctx.h_oe_static.y),
        static_cast<const double*>(ctx.h_oe_static.z),
        has_profile ? 1 : 0,
        profile_scale,
        static_cast<const double*>(ctx.regional_field_drive_x),
        static_cast<const double*>(ctx.regional_field_drive_y),
        static_cast<const double*>(ctx.regional_field_drive_z),
        ctx.regional_field_drive_params,
        ctx.regional_field_drive_points,
        context_regional_field_drive_host_multipliers(ctx, evaluation_time),
        ctx.regional_field_drive_count,
        ctx.cell_count,
        evaluation_time,
        ctx.frozen_mask,
        ctx.has_frozen_mask ? 1 : 0,
        write_rhs ? static_cast<double*>(rhs_out->x) : nullptr,
        write_rhs ? static_cast<double*>(rhs_out->y) : nullptr,
        write_rhs ? static_cast<double*>(rhs_out->z) : nullptr,
        gamma_bar,
        ctx.alpha,
        ctx.gamma,
        ctx.alpha_field,
        ctx.disable_precession ? 1 : 0,
        write_rhs ? 1 : 0,
        stt,
        sot,
        (ctx.elasto_ws != nullptr) ? static_cast<const double *>(ctx.elasto_ws->d_mag_h_mel_x) : nullptr,
        (ctx.elasto_ws != nullptr) ? static_cast<const double *>(ctx.elasto_ws->d_mag_h_mel_y) : nullptr,
        (ctx.elasto_ws != nullptr) ? static_cast<const double *>(ctx.elasto_ws->d_mag_h_mel_z) : nullptr);
    const cudaError_t launch_error = cudaGetLastError();
    if (launch_error != cudaSuccess) {
        set_cuda_error(ctx, "launch_effective_field_fp64", launch_error);
        return;
    }
    if (write_rhs) {
        context_note_local_pipeline_fused_field_rhs(ctx);
        fullmag_fdm_note_llg_rhs_torque_device_launch(
            ctx, "fused local field/RHS fp64 launch");
    }
    ++ctx.endpoint_field_cache.effective_field_evaluation_count;
    if (ctx.has_interfacial_dmi || ctx.has_rotated_interfacial_dmi || ctx.has_bulk_dmi) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_DMI);
    }
    if (ctx.has_uniaxial_anisotropy || ctx.has_cubic_anisotropy) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_ANISOTROPY);
    }
    if (ctx.has_external_field || ctx.has_static_external_field_profile ||
        ctx.regional_field_drive_count != 0) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_EXTERNAL_FIELD);
    }
    if (ctx.has_active_mask || ctx.has_frozen_mask || ctx.has_region_mask ||
        ctx.has_slonczewski_active_mask || ctx.has_sot_active_mask) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_MASKS);
    }
    if (ctx.has_magnetoelastic || ctx.elasto_ws != nullptr) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_MAGNETOELASTIC);
    }
    if (ctx.temperature > 0.0) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_THERMAL);
    }
    if (ctx.has_oersted_field) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_OERSTED);
    }
}

void launch_effective_field_fp64(
    Context &ctx,
    double evaluation_time,
    cudaStream_t stream) {
    launch_effective_field_fp64_impl(ctx, evaluation_time, stream, nullptr);
}

bool launch_effective_field_and_base_llg_rhs_fp64(
    Context &ctx,
    double evaluation_time,
    DeviceVectorField &rhs_out,
    cudaStream_t stream) {
    if (ctx.has_zhang_li_stt || ctx.has_slonczewski_stt || ctx.has_sot) {
        return false;
    }
    launch_effective_field_fp64_impl(ctx, evaluation_time, stream, &rhs_out);
    return ctx.last_error.empty();
}

bool launch_effective_field_and_local_spin_rhs_fp64(
    Context &ctx,
    double evaluation_time,
    DeviceVectorField &rhs_out,
    const SttParams &stt,
    const SotParams &sot,
    cudaStream_t stream) {
    launch_effective_field_fp64_impl<true>(
        ctx, evaluation_time, stream, &rhs_out, stt, sot);
    return ctx.last_error.empty();
}

void launch_effective_field_fp64(Context &ctx, double evaluation_time) {
    launch_effective_field_fp64(ctx, evaluation_time, nullptr);
}

cudaError_t query_local_pipeline_kernel_resources_fp64(
    LocalPipelineKernelResources *out_resources) {
    if (out_resources == nullptr) return cudaErrorInvalidValue;
    cudaFuncAttributes attributes{};
    cudaError_t status = cudaFuncGetAttributes(
        &attributes, combine_effective_field_fp64_kernel<false>);
    if (status != cudaSuccess) return status;
    int device = 0;
    status = cudaGetDevice(&device);
    if (status != cudaSuccess) return status;
    int max_threads_per_sm = 0;
    status = cudaDeviceGetAttribute(
        &max_threads_per_sm, cudaDevAttrMaxThreadsPerMultiProcessor, device);
    if (status != cudaSuccess) return status;
    int multiprocessor_count = 0;
    status = cudaDeviceGetAttribute(
        &multiprocessor_count, cudaDevAttrMultiProcessorCount, device);
    if (status != cudaSuccess) return status;
    int max_active_blocks_per_sm = 0;
    status = cudaOccupancyMaxActiveBlocksPerMultiprocessor(
        &max_active_blocks_per_sm,
        combine_effective_field_fp64_kernel<false>,
        BLOCK_SIZE,
        0);
    if (status != cudaSuccess) return status;
    if (max_threads_per_sm <= 0 || max_active_blocks_per_sm <= 0 ||
        attributes.numRegs < 0) {
        return cudaErrorInvalidConfiguration;
    }
    LocalPipelineKernelResources resources{};
    resources.block_threads = BLOCK_SIZE;
    resources.registers_per_thread =
        static_cast<uint32_t>(attributes.numRegs);
    resources.static_shared_bytes = attributes.sharedSizeBytes;
    resources.local_bytes_per_thread = attributes.localSizeBytes;
    resources.max_active_blocks_per_sm =
        static_cast<uint32_t>(max_active_blocks_per_sm);
    resources.max_threads_per_sm = static_cast<uint32_t>(max_threads_per_sm);
    resources.multiprocessor_count =
        static_cast<uint32_t>(multiprocessor_count);
    const uint64_t resident_threads =
        static_cast<uint64_t>(max_active_blocks_per_sm) * BLOCK_SIZE;
    resources.theoretical_occupancy_permyriad = static_cast<uint32_t>(
        std::min<uint64_t>(
            10000,
            resident_threads * 10000 /
                static_cast<uint64_t>(max_threads_per_sm)));
    *out_resources = resources;
    return cudaSuccess;
}

void launch_anisotropy_field_fp64(Context &ctx) {
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + BLOCK_SIZE - 1) / BLOCK_SIZE;
    anisotropy_field_fp64_kernel<<<grid, BLOCK_SIZE>>>(
        static_cast<const double*>(ctx.m.x),
        static_cast<const double*>(ctx.m.y),
        static_cast<const double*>(ctx.m.z),
        ctx.active_mask,
        static_cast<double*>(ctx.h_ani.x),
        static_cast<double*>(ctx.h_ani.y),
        static_cast<double*>(ctx.h_ani.z),
        n,
        ctx.has_active_mask ? 1 : 0,
        ctx.has_uniaxial_anisotropy ? 1 : 0,
        ctx.Ku1,
        ctx.Ku2,
        ctx.anisU[0],
        ctx.anisU[1],
        ctx.anisU[2],
        ctx.ku1_field,
        ctx.ku2_field,
        ctx.anisotropy_axis_x,
        ctx.anisotropy_axis_y,
        ctx.anisotropy_axis_z,
        ctx.Ms,
        ctx.ms_field,
        ctx.has_cubic_anisotropy ? 1 : 0,
        ctx.Kc1,
        ctx.Kc2,
        ctx.Kc3,
        ctx.cubic_axis1[0], ctx.cubic_axis1[1], ctx.cubic_axis1[2],
        ctx.cubic_axis2[0], ctx.cubic_axis2[1], ctx.cubic_axis2[2],
        ctx.kc1_field,
        ctx.kc2_field,
        ctx.kc3_field);
}

double launch_demag_energy_fp64(Context &ctx) {
    ++ctx.endpoint_field_cache.energy_reduction_count;
    return reduce_demag_energy_fp64(ctx);
}

double launch_external_energy_fp64(Context &ctx) {
    ++ctx.endpoint_field_cache.energy_reduction_count;
    return reduce_external_energy_fp64(ctx);
}

} // namespace fdm
} // namespace fullmag
