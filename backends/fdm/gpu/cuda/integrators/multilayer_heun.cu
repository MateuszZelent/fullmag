/*
 * multilayer_heun.cu - Native CUDA Heun stepping for staged FDM v2 layers.
 *
 * This owner advances the first native multilayer timestep slice over the
 * per-layer state staged by fullmag_fdm_backend_create_v2.
 */

#include "context.hpp"
#include "../elastodynamics/elastodynamics_gpu.hpp"
#include "../interactions/dmi_boundary.cuh"
#include "../interactions/dmi_bond_moriya.cuh"
#include "fsal_policy.hpp"

#include <cuda_runtime.h>
#include <curand_kernel.h>
#include <cmath>
#include <limits>
#include <string>
#include <type_traits>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);
extern void launch_multilayer_demag_field_fp64(Context &ctx);
extern void launch_multilayer_demag_field_fp32(Context &ctx);
extern void launch_multilayer_exchange_field_fp64(Context &ctx);
extern void launch_multilayer_exchange_field_fp32(Context &ctx);
extern bool launch_multilayer_mtj_field_fp64(Context &ctx);
extern bool launch_multilayer_mtj_field_fp32(Context &ctx);

namespace {

constexpr int BLOCK_SIZE = 256;
constexpr double MU0 = 4.0 * 3.141592653589793238462643383279502884 * 1.0e-7;
constexpr double KB_BOLTZMANN = 1.380649e-23;

inline uint64_t multilayer_layer_thermal_seed(uint64_t base_seed, uint64_t layer_index) {
    uint64_t z = base_seed ^ (layer_index + 1ULL) * 0x9E3779B97F4A7C15ULL;
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
    z = z ^ (z >> 31);
    return z == 0ULL ? 0x9E3779B97F4A7C15ULL : z;
}

inline uint64_t multilayer_step_thermal_seed(uint64_t layer_seed, uint64_t thermal_step) {
    uint64_t z = layer_seed ^ (thermal_step + 1ULL) * 0x9E3779B97F4A7C15ULL;
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
    z = z ^ (z >> 31);
    return z == 0ULL ? 0x9E3779B97F4A7C15ULL : z;
}

__global__ void generate_multilayer_thermal_noise_fp64_kernel(
    double * __restrict__ th_x,
    double * __restrict__ th_y,
    double * __restrict__ th_z,
    const uint8_t * __restrict__ active_mask,
    uint64_t n,
    double thermal_base_prefactor,
    double alpha_scalar,
    const double * __restrict__ alpha_field,
    double ms_scalar,
    const double * __restrict__ ms_field,
    uint64_t step_seed)
{
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    if (active_mask && active_mask[idx] == 0) {
        th_x[idx] = 0.0;
        th_y[idx] = 0.0;
        th_z[idx] = 0.0;
        return;
    }
    const double alpha_i = alpha_field != nullptr ? alpha_field[idx] : alpha_scalar;
    const double ms_i = ms_field != nullptr ? ms_field[idx] : ms_scalar;
    const double sigma =
        (thermal_base_prefactor > 0.0 && alpha_i > 0.0 && ms_i > 0.0)
            ? sqrt(thermal_base_prefactor * alpha_i / ms_i)
            : 0.0;
    if (sigma <= 0.0) {
        th_x[idx] = 0.0;
        th_y[idx] = 0.0;
        th_z[idx] = 0.0;
        return;
    }
    curandStatePhilox4_32_10_t state;
    curand_init(step_seed, static_cast<unsigned long long>(idx), 0ULL, &state);
    th_x[idx] = sigma * curand_normal_double(&state);
    th_y[idx] = sigma * curand_normal_double(&state);
    th_z[idx] = sigma * curand_normal_double(&state);
}

template <typename Scalar>
__device__ __forceinline__ Scalar scalar_inv_norm(Scalar x, Scalar y, Scalar z) {
    if constexpr (std::is_same<Scalar, float>::value) {
        const float n2 = fmaf(z, z, fmaf(y, y, x * x));
        return n2 > 1e-30f ? rsqrtf(n2) : 0.0f;
    } else {
        const double n = sqrt(x * x + y * y + z * z);
        return n > 0.0 ? 1.0 / n : 0.0;
    }
}

template <typename Scalar>
__device__ __forceinline__ void add_interfacial_dmi_boundary_scalar(
    Scalar mx, Scalar my, Scalar mz, Scalar qx, Scalar qy,
    const DmiMissingFaces &missing, Scalar &hx, Scalar &hy, Scalar &hz)
{
    if (missing.xp) { hx -= qx * mz; hz += qx * mx; }
    if (missing.xm) { hx += qx * mz; hz -= qx * mx; }
    if (missing.yp) { hy -= qy * mz; hz += qy * my; }
    if (missing.ym) { hy += qy * mz; hz -= qy * my; }
}

template <typename Scalar>
__device__ __forceinline__ void add_rotated_interfacial_dmi_boundary_scalar(
    Scalar mx, Scalar my, Scalar mz, Scalar qx, Scalar qy,
    const DmiMissingFaces &missing, Scalar &hx, Scalar &hy, Scalar &hz)
{
    if (missing.xp) { hx -= qx * mz; hz += qx * mx; }
    if (missing.xm) { hx += qx * mz; hz -= qx * mx; }
    if (missing.yp) { hx += qy * my; hy -= qy * mx; }
    if (missing.ym) { hx -= qy * my; hy += qy * mx; }
}

template <typename Scalar>
__device__ __forceinline__ void add_bulk_dmi_boundary_scalar(
    Scalar mx, Scalar my, Scalar mz, Scalar qx, Scalar qy, Scalar qz,
    const DmiMissingFaces &missing, Scalar &hx, Scalar &hy, Scalar &hz)
{
    if (missing.xp) { hy -= qx * mz; hz += qx * my; }
    if (missing.xm) { hy += qx * mz; hz -= qx * my; }
    if (missing.yp) { hx += qy * mz; hz -= qy * mx; }
    if (missing.ym) { hx -= qy * mz; hz += qy * mx; }
    if (missing.zp) { hx -= qz * my; hy += qz * mx; }
    if (missing.zm) { hx += qz * my; hy -= qz * mx; }
}

template <typename Scalar>
__global__ void multilayer_llg_rhs_kernel(
    const Scalar * __restrict__ mx,
    const Scalar * __restrict__ my,
    const Scalar * __restrict__ mz,
    const Scalar * __restrict__ hx,
    const Scalar * __restrict__ hy,
    const Scalar * __restrict__ hz,
    const Scalar * __restrict__ h_ex_x,
    const Scalar * __restrict__ h_ex_y,
    const Scalar * __restrict__ h_ex_z,
    const Scalar * __restrict__ h_mel_x,
    const Scalar * __restrict__ h_mel_y,
    const Scalar * __restrict__ h_mel_z,
    const Scalar * __restrict__ h_mtj_x,
    const Scalar * __restrict__ h_mtj_y,
    const Scalar * __restrict__ h_mtj_z,
    const Scalar * __restrict__ h_oe_x,
    const Scalar * __restrict__ h_oe_y,
    const Scalar * __restrict__ h_oe_z,
    const Scalar * __restrict__ t_mtj_x,
    const Scalar * __restrict__ t_mtj_y,
    const Scalar * __restrict__ t_mtj_z,
    const uint8_t * __restrict__ active_mask,
    Scalar * __restrict__ out_x,
    Scalar * __restrict__ out_y,
    Scalar * __restrict__ out_z,
    uint64_t n,
    Scalar neg_gamma_bar,
    Scalar alpha,
    Scalar precession_scale,
    int has_external_field,
    Scalar h_ext_x,
    Scalar h_ext_y,
    Scalar h_ext_z,
    int has_valid_ms,
    int has_uniaxial_anisotropy,
    Scalar uni_pf1_scalar,
    Scalar uni_pf2_scalar,
    Scalar anis_u_x,
    Scalar anis_u_y,
    Scalar anis_u_z,
    int has_cubic_anisotropy,
    Scalar cub_pf1_scalar,
    Scalar cub_pf2_scalar,
    Scalar cub_pf3_scalar,
    Scalar cubic_axis1_x,
    Scalar cubic_axis1_y,
    Scalar cubic_axis1_z,
    Scalar cubic_axis2_x,
    Scalar cubic_axis2_y,
    Scalar cubic_axis2_z,
    Scalar cubic_axis3_x,
    Scalar cubic_axis3_y,
    Scalar cubic_axis3_z,
    int has_interfacial_dmi,
    Scalar qx_i_scalar,
    Scalar qy_i_scalar,
    int has_rotated_interfacial_dmi,
    Scalar qx_r_scalar,
    Scalar qy_r_scalar,
    int has_bulk_dmi,
    Scalar qx_b_scalar,
    Scalar qy_b_scalar,
    Scalar qz_b_scalar,
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    int periodic_x,
    int periodic_y,
    int periodic_z,
    int enable_exchange,
    double ms_scalar,
    double alpha_scalar,
    double gamma_scalar,
    const double * __restrict__ ms_field,
    const double * __restrict__ alpha_field,
    double Ku1_scalar,
    double Ku2_scalar,
    const double * __restrict__ ku1_field,
    const double * __restrict__ ku2_field,
    const double * __restrict__ anis_ux,
    const double * __restrict__ anis_uy,
    const double * __restrict__ anis_uz,
    double Kc1_scalar,
    double Kc2_scalar,
    double Kc3_scalar,
    double d_interfacial,
    double d_rotated_interfacial,
    double d_bulk,
    CurvilinearDmiDeviceParams curvilinear_dmi,
    double inv_2dx_d,
    double inv_2dy_d,
    double inv_2dz_d,
    const double * __restrict__ h_th_x,
    const double * __restrict__ h_th_y,
    const double * __restrict__ h_th_z)
{
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    if (active_mask && active_mask[idx] == 0) {
        out_x[idx] = static_cast<Scalar>(0);
        out_y[idx] = static_cast<Scalar>(0);
        out_z[idx] = static_cast<Scalar>(0);
        return;
    }

    const bool use_spatial_f64 = std::is_same<Scalar, double>::value;
    const double ms_i =
        (use_spatial_f64 && ms_field != nullptr) ? ms_field[idx] : ms_scalar;
    const bool ms_ok =
        (use_spatial_f64 && ms_field != nullptr) ? (ms_i > 0.0) : (has_valid_ms != 0);
    const double inv_mu0_ms_i =
        (use_spatial_f64 && ms_field != nullptr && ms_i > 0.0)
            ? (2.0 / (MU0 * ms_i))
            : (ms_scalar > 0.0 ? (2.0 / (MU0 * ms_scalar)) : 0.0);

    const Scalar m0 = mx[idx];
    const Scalar m1 = my[idx];
    const Scalar m2 = mz[idx];
    Scalar h0 = hx[idx];
    Scalar h1 = hy[idx];
    Scalar h2 = hz[idx];
    if (has_external_field) {
        h0 += h_ext_x;
        h1 += h_ext_y;
        h2 += h_ext_z;
    }
    if (has_uniaxial_anisotropy && ms_ok) {
        const Scalar u_x = (use_spatial_f64 && anis_ux != nullptr) ? static_cast<Scalar>(anis_ux[idx]) : anis_u_x;
        const Scalar u_y = (use_spatial_f64 && anis_uy != nullptr) ? static_cast<Scalar>(anis_uy[idx]) : anis_u_y;
        const Scalar u_z = (use_spatial_f64 && anis_uz != nullptr) ? static_cast<Scalar>(anis_uz[idx]) : anis_u_z;
        const Scalar uni_pf1 = (use_spatial_f64 && (ms_field != nullptr || ku1_field != nullptr))
            ? static_cast<Scalar>(inv_mu0_ms_i * (ku1_field != nullptr ? ku1_field[idx] : Ku1_scalar))
            : uni_pf1_scalar;
        const Scalar uni_pf2 = (use_spatial_f64 && (ms_field != nullptr || ku2_field != nullptr))
            ? static_cast<Scalar>(2.0 * inv_mu0_ms_i * (ku2_field != nullptr ? ku2_field[idx] : Ku2_scalar))
            : uni_pf2_scalar;
        const Scalar m_dot_u = m0 * u_x + m1 * u_y + m2 * u_z;
        const Scalar m_dot_u_sq = m_dot_u * m_dot_u;
        const Scalar term = m_dot_u * (uni_pf1 + uni_pf2 * m_dot_u_sq);
        h0 += term * u_x;
        h1 += term * u_y;
        h2 += term * u_z;
    }
    if (has_cubic_anisotropy && ms_ok) {
        const Scalar cub_pf1 = (use_spatial_f64 && ms_field != nullptr)
            ? static_cast<Scalar>(-inv_mu0_ms_i * Kc1_scalar) : cub_pf1_scalar;
        const Scalar cub_pf2 = (use_spatial_f64 && ms_field != nullptr)
            ? static_cast<Scalar>(-inv_mu0_ms_i * Kc2_scalar) : cub_pf2_scalar;
        const Scalar cub_pf3 = (use_spatial_f64 && ms_field != nullptr)
            ? static_cast<Scalar>(-2.0 * inv_mu0_ms_i * Kc3_scalar) : cub_pf3_scalar;
        const Scalar mc1 = m0 * cubic_axis1_x + m1 * cubic_axis1_y + m2 * cubic_axis1_z;
        const Scalar mc2 = m0 * cubic_axis2_x + m1 * cubic_axis2_y + m2 * cubic_axis2_z;
        const Scalar mc3 = m0 * cubic_axis3_x + m1 * cubic_axis3_y + m2 * cubic_axis3_z;
        const Scalar m1sq = mc1 * mc1;
        const Scalar m2sq = mc2 * mc2;
        const Scalar m3sq = mc3 * mc3;
        const Scalar sigma = m1sq * m2sq + m2sq * m3sq + m1sq * m3sq;

        const Scalar g1 =
            mc1 * ((cub_pf1 + cub_pf3 * sigma) * (m2sq + m3sq) + cub_pf2 * m2sq * m3sq);
        const Scalar g2 =
            mc2 * ((cub_pf1 + cub_pf3 * sigma) * (m1sq + m3sq) + cub_pf2 * m1sq * m3sq);
        const Scalar g3 =
            mc3 * ((cub_pf1 + cub_pf3 * sigma) * (m1sq + m2sq) + cub_pf2 * m1sq * m2sq);

        h0 += g1 * cubic_axis1_x + g2 * cubic_axis2_x + g3 * cubic_axis3_x;
        h1 += g1 * cubic_axis1_y + g2 * cubic_axis2_y + g3 * cubic_axis3_y;
        h2 += g1 * cubic_axis1_z + g2 * cubic_axis2_z + g3 * cubic_axis3_z;
    }
    if ((has_interfacial_dmi || has_rotated_interfacial_dmi || has_bulk_dmi) && ms_ok) {
        const uint64_t plane = static_cast<uint64_t>(nx) * ny;
        const uint32_t iz = static_cast<uint32_t>(idx / plane);
        const uint64_t rem = idx - static_cast<uint64_t>(iz) * plane;
        const uint32_t iy = static_cast<uint32_t>(rem / nx);
        const uint32_t ix = static_cast<uint32_t>(rem - static_cast<uint64_t>(iy) * nx);

        uint64_t xm = ix > 0 ? idx - 1 : (periodic_x && nx > 1 ? idx + nx - 1 : idx);
        uint64_t xp = ix + 1 < nx ? idx + 1 : (periodic_x && nx > 1 ? idx - nx + 1 : idx);
        uint64_t ym = iy > 0 ? idx - nx : (periodic_y && ny > 1 ? idx + plane - nx : idx);
        uint64_t yp = iy + 1 < ny ? idx + nx : (periodic_y && ny > 1 ? idx - plane + nx : idx);
        uint64_t zm = iz > 0 ? idx - plane : (periodic_z && nz > 1 ? idx + plane * (nz - 1) : idx);
        uint64_t zp = iz + 1 < nz ? idx + plane : (periodic_z && nz > 1 ? idx - plane * (nz - 1) : idx);

        bool missing_xm = ix == 0 && !periodic_x;
        bool missing_xp = ix + 1 == nx && !periodic_x;
        bool missing_ym = iy == 0 && !periodic_y;
        bool missing_yp = iy + 1 == ny && !periodic_y;
        bool missing_zm = iz == 0 && !periodic_z;
        bool missing_zp = iz + 1 == nz && !periodic_z;

        if (active_mask) {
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

        const DmiMissingFaces missing{
            missing_xp, missing_xm, missing_yp, missing_ym, missing_zp, missing_zm};
        if (has_interfacial_dmi) {
            if (use_spatial_f64 && curvilinear_dmi.enabled) {
                double rx = 0.0, ry = 0.0, rz = 0.0, phi_c = 1.0;
                bond_moriya_dmi_residual_fp64(
                    curvilinear_dmi,
                    idx, ix, iy, iz, nx, ny, nz,
                    periodic_x, periodic_y, periodic_z,
                    2.0 * inv_2dx_d, 2.0 * inv_2dy_d, 2.0 * inv_2dz_d,
                    mx, my, mz,
                    active_mask, active_mask != nullptr ? 1 : 0,
                    nullptr, 0u,
                    rx, ry, rz, phi_c);
                if (phi_c > 0.0 && ms_i > 0.0) {
                    const double inv_bm = -1.0 / (MU0 * ms_i * phi_c);
                    h0 += static_cast<Scalar>(inv_bm * rx);
                    h1 += static_cast<Scalar>(inv_bm * ry);
                    h2 += static_cast<Scalar>(inv_bm * rz);
                }
            } else {
                const Scalar qx_i = (use_spatial_f64 && ms_field != nullptr)
                    ? static_cast<Scalar>(inv_mu0_ms_i * d_interfacial * inv_2dx_d) : qx_i_scalar;
                const Scalar qy_i = (use_spatial_f64 && ms_field != nullptr)
                    ? static_cast<Scalar>(inv_mu0_ms_i * d_interfacial * inv_2dy_d) : qy_i_scalar;
                h0 += qx_i * (mz[xp] - mz[xm]);
                h1 += qy_i * (mz[yp] - mz[ym]);
                h2 -= qx_i * (mx[xp] - mx[xm]) + qy_i * (my[yp] - my[ym]);
                add_interfacial_dmi_boundary_scalar(
                    m0, m1, m2, qx_i, qy_i, missing, h0, h1, h2);
            }
        }
        if (has_rotated_interfacial_dmi) {
            const Scalar qx_r = (use_spatial_f64 && ms_field != nullptr)
                ? static_cast<Scalar>(inv_mu0_ms_i * d_rotated_interfacial * inv_2dx_d) : qx_r_scalar;
            const Scalar qy_r = (use_spatial_f64 && ms_field != nullptr)
                ? static_cast<Scalar>(inv_mu0_ms_i * d_rotated_interfacial * inv_2dy_d) : qy_r_scalar;
            h0 += qx_r * (mz[xp] - mz[xm]) - qy_r * (my[yp] - my[ym]);
            h1 += qy_r * (mx[yp] - mx[ym]);
            h2 -= qx_r * (mx[xp] - mx[xm]);
            add_rotated_interfacial_dmi_boundary_scalar(
                m0, m1, m2, qx_r, qy_r, missing, h0, h1, h2);
        }
        if (has_bulk_dmi) {
            const Scalar qx_b = (use_spatial_f64 && ms_field != nullptr)
                ? static_cast<Scalar>(inv_mu0_ms_i * d_bulk * inv_2dx_d) : qx_b_scalar;
            const Scalar qy_b = (use_spatial_f64 && ms_field != nullptr)
                ? static_cast<Scalar>(inv_mu0_ms_i * d_bulk * inv_2dy_d) : qy_b_scalar;
            const Scalar qz_b = (use_spatial_f64 && ms_field != nullptr)
                ? static_cast<Scalar>(inv_mu0_ms_i * d_bulk * inv_2dz_d) : qz_b_scalar;
            h0 -= qy_b * (mz[yp] - mz[ym]) - qz_b * (my[zp] - my[zm]);
            h1 -= qz_b * (mx[zp] - mx[zm]) - qx_b * (mz[xp] - mz[xm]);
            h2 -= qx_b * (my[xp] - my[xm]) - qy_b * (mx[yp] - mx[ym]);
            add_bulk_dmi_boundary_scalar(
                m0, m1, m2, qx_b, qy_b, qz_b, missing, h0, h1, h2);
        }
    }
    if (enable_exchange) {
        h0 += h_ex_x[idx];
        h1 += h_ex_y[idx];
        h2 += h_ex_z[idx];
    }
    if (h_mel_x != nullptr) {
        h0 += h_mel_x[idx];
        h1 += h_mel_y[idx];
        h2 += h_mel_z[idx];
    }
    if (h_mtj_x != nullptr) {
        h0 += h_mtj_x[idx];
        h1 += h_mtj_y[idx];
        h2 += h_mtj_z[idx];
    }
    if (h_oe_x != nullptr) {
        h0 += h_oe_x[idx];
        h1 += h_oe_y[idx];
        h2 += h_oe_z[idx];
    }
    if (use_spatial_f64 && h_th_x != nullptr) {
        h0 += static_cast<Scalar>(h_th_x[idx]);
        h1 += static_cast<Scalar>(h_th_y[idx]);
        h2 += static_cast<Scalar>(h_th_z[idx]);
    }

    const Scalar px = m1 * h2 - m2 * h1;
    const Scalar py = m2 * h0 - m0 * h2;
    const Scalar pz = m0 * h1 - m1 * h0;

    const Scalar dx = m1 * pz - m2 * py;
    const Scalar dy = m2 * px - m0 * pz;
    const Scalar dz = m0 * py - m1 * px;

    const Scalar eff_alpha = (use_spatial_f64 && alpha_field != nullptr)
        ? static_cast<Scalar>(alpha_field[idx]) : alpha;
    const Scalar eff_neg_gamma_bar = (use_spatial_f64 && alpha_field != nullptr)
        ? static_cast<Scalar>(-(gamma_scalar / (1.0 + static_cast<double>(eff_alpha) * static_cast<double>(eff_alpha))))
        : neg_gamma_bar;

    Scalar ox, oy, oz;
    if constexpr (std::is_same<Scalar, float>::value) {
        ox = eff_neg_gamma_bar * fmaf(eff_alpha, dx, precession_scale * px);
        oy = eff_neg_gamma_bar * fmaf(eff_alpha, dy, precession_scale * py);
        oz = eff_neg_gamma_bar * fmaf(eff_alpha, dz, precession_scale * pz);
    } else {
        ox = eff_neg_gamma_bar * (precession_scale * px + eff_alpha * dx);
        oy = eff_neg_gamma_bar * (precession_scale * py + eff_alpha * dy);
        oz = eff_neg_gamma_bar * (precession_scale * pz + eff_alpha * dz);
    }

    if (t_mtj_x != nullptr) {
        const Scalar tx = t_mtj_x[idx];
        const Scalar ty = t_mtj_y[idx];
        const Scalar tz = t_mtj_z[idx];
        const Scalar inv_1_a2 =
            static_cast<Scalar>(1.0) / (static_cast<Scalar>(1.0) + eff_alpha * eff_alpha);
        const Scalar mxt_x = m1 * tz - m2 * ty;
        const Scalar mxt_y = m2 * tx - m0 * tz;
        const Scalar mxt_z = m0 * ty - m1 * tx;
        ox += (tx + eff_alpha * mxt_x) * inv_1_a2;
        oy += (ty + eff_alpha * mxt_y) * inv_1_a2;
        oz += (tz + eff_alpha * mxt_z) * inv_1_a2;
    }

    out_x[idx] = ox;
    out_y[idx] = oy;
    out_z[idx] = oz;
}

template <typename Scalar>
__global__ void multilayer_heun_predictor_kernel(
    const Scalar * __restrict__ orig_x,
    const Scalar * __restrict__ orig_y,
    const Scalar * __restrict__ orig_z,
    const Scalar * __restrict__ k1x,
    const Scalar * __restrict__ k1y,
    const Scalar * __restrict__ k1z,
    const uint8_t * __restrict__ active_mask,
    Scalar * __restrict__ mx,
    Scalar * __restrict__ my,
    Scalar * __restrict__ mz,
    uint64_t n,
    Scalar dt)
{
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    if (active_mask && active_mask[idx] == 0) {
        mx[idx] = orig_x[idx];
        my[idx] = orig_y[idx];
        mz[idx] = orig_z[idx];
        return;
    }

    Scalar px, py, pz;
    if constexpr (std::is_same<Scalar, float>::value) {
        px = fmaf(dt, k1x[idx], orig_x[idx]);
        py = fmaf(dt, k1y[idx], orig_y[idx]);
        pz = fmaf(dt, k1z[idx], orig_z[idx]);
    } else {
        px = orig_x[idx] + dt * k1x[idx];
        py = orig_y[idx] + dt * k1y[idx];
        pz = orig_z[idx] + dt * k1z[idx];
    }
    const Scalar inv_norm = scalar_inv_norm(px, py, pz);

    mx[idx] = px * inv_norm;
    my[idx] = py * inv_norm;
    mz[idx] = pz * inv_norm;
}

template <typename Scalar>
__global__ void multilayer_heun_corrector_kernel(
    const Scalar * __restrict__ orig_x,
    const Scalar * __restrict__ orig_y,
    const Scalar * __restrict__ orig_z,
    const Scalar * __restrict__ k1x,
    const Scalar * __restrict__ k1y,
    const Scalar * __restrict__ k1z,
    const Scalar * __restrict__ k2x,
    const Scalar * __restrict__ k2y,
    const Scalar * __restrict__ k2z,
    const uint8_t * __restrict__ active_mask,
    Scalar * __restrict__ mx,
    Scalar * __restrict__ my,
    Scalar * __restrict__ mz,
    uint64_t n,
    Scalar half_dt)
{
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    if (active_mask && active_mask[idx] == 0) {
        mx[idx] = orig_x[idx];
        my[idx] = orig_y[idx];
        mz[idx] = orig_z[idx];
        return;
    }

    Scalar cx, cy, cz;
    if constexpr (std::is_same<Scalar, float>::value) {
        cx = fmaf(half_dt, k1x[idx] + k2x[idx], orig_x[idx]);
        cy = fmaf(half_dt, k1y[idx] + k2y[idx], orig_y[idx]);
        cz = fmaf(half_dt, k1z[idx] + k2z[idx], orig_z[idx]);
    } else {
        cx = orig_x[idx] + half_dt * (k1x[idx] + k2x[idx]);
        cy = orig_y[idx] + half_dt * (k1y[idx] + k2y[idx]);
        cz = orig_z[idx] + half_dt * (k1z[idx] + k2z[idx]);
    }
    const Scalar inv_norm = scalar_inv_norm(cx, cy, cz);

    mx[idx] = cx * inv_norm;
    my[idx] = cy * inv_norm;
    mz[idx] = cz * inv_norm;
}

bool layer_launch_grid(Context &ctx, uint64_t n, const char *operation, int &grid) {
    const uint64_t blocks = (n + BLOCK_SIZE - 1) / BLOCK_SIZE;
    if (blocks > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
        ctx.last_error = std::string(operation) + ": CUDA grid dimension exceeds int range";
        return false;
    }
    grid = static_cast<int>(blocks);
    return true;
}

bool ensure_multilayer_thermal_noise_fp64(
    Context &ctx,
    double dt,
    const char *operation)
{
    if (ctx.temperature <= 0.0 || dt <= 0.0) {
        return true;
    }
    const uint64_t dt_bits = endpoint_cache_double_bits(dt);
    const uint64_t temp_bits = endpoint_cache_double_bits(ctx.temperature);
    const bool cache_hit =
        ctx.thermal_noise_cache_valid &&
        ctx.thermal_noise_cached_step_index == ctx.accepted_step_index &&
        ctx.thermal_noise_cached_dt_bits == dt_bits &&
        ctx.thermal_noise_cached_temperature_bits == temp_bits &&
        ctx.thermal_noise_cached_seed == ctx.thermal_seed;
    if (cache_hit) {
        return true;
    }
    if (!context_begin_compute_stream_work(ctx, operation)) {
        return false;
    }
    cudaStream_t stream = context_compute_stream(ctx);
    for (size_t li = 0; li < ctx.multilayer_layers.size(); ++li) {
        DeviceMultilayerLayer &layer = ctx.multilayer_layers[li];
        if (layer.thermal_noise.x == nullptr ||
            layer.thermal_noise.y == nullptr ||
            layer.thermal_noise.z == nullptr) {
            ctx.last_error = std::string(operation) +
                ": multilayer thermal noise buffers are not allocated";
            context_end_compute_stream_work(ctx, operation);
            return false;
        }
        int grid = 0;
        if (!layer_launch_grid(ctx, layer.cell_count, operation, grid)) {
            context_end_compute_stream_work(ctx, operation);
            return false;
        }
        const double cell_volume =
            layer.native_grid.dx * layer.native_grid.dy * layer.native_grid.dz;
        const double gamma = layer.material.gyromagnetic_ratio;
        const double prefactor = (cell_volume > 0.0 && gamma > 0.0)
            ? (2.0 * KB_BOLTZMANN * ctx.temperature / (gamma * MU0 * cell_volume * dt))
            : 0.0;
        const uint64_t layer_seed =
            multilayer_layer_thermal_seed(ctx.thermal_seed, static_cast<uint64_t>(li));
        const uint64_t step_seed =
            multilayer_step_thermal_seed(layer_seed, ctx.accepted_step_index);
        generate_multilayer_thermal_noise_fp64_kernel<<<grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<double *>(layer.thermal_noise.x),
            static_cast<double *>(layer.thermal_noise.y),
            static_cast<double *>(layer.thermal_noise.z),
            layer.active_mask,
            layer.cell_count,
            prefactor,
            layer.material.damping,
            layer.alpha_field,
            layer.material.saturation_magnetisation,
            layer.ms_field,
            step_seed);
        ctx.thermal_rng_draws += 3ULL * layer.cell_count;
    }
    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, operation, err);
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_THERMAL);
    ctx.thermal_noise_cache_valid = true;
    ctx.thermal_noise_cached_step_index = ctx.accepted_step_index;
    ctx.thermal_noise_cached_dt_bits = dt_bits;
    ctx.thermal_noise_cached_temperature_bits = temp_bits;
    ctx.thermal_noise_cached_seed = ctx.thermal_seed;
    return context_end_compute_stream_work(ctx, operation);
}

template <typename Scalar>
bool copy_component_async(
    Context &ctx,
    void *dst,
    const void *src,
    uint64_t n,
    cudaStream_t stream,
    const char *label)
{
    const size_t bytes = static_cast<size_t>(n) * sizeof(Scalar);
    cudaError_t err = cudaMemcpyAsync(dst, src, bytes, cudaMemcpyDeviceToDevice, stream);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    return true;
}

template <typename Scalar>
bool save_original_and_predict(Context &ctx, double dt, const char *operation) {
    if (!context_begin_compute_stream_work(ctx, operation)) {
        return false;
    }
    cudaStream_t stream = context_compute_stream(ctx);
    if (ctx.elasto_ws != nullptr) {
        auto *ws = ctx.elasto_ws;
        if (!elastodynamics::elasto_snapshot_state_to_pre_step(ctx, stream)) {
            context_end_compute_stream_work(ctx, operation);
            return false;
        }
        if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, ctx.current_time, true, stream)) {
                context_end_compute_stream_work(ctx, operation);
                return false;
            }
        } else {
            if (!elastodynamics::elasto_push_multilayer_m_to_mech(ctx, ws->d_hermite_m0, stream) ||
                !elastodynamics::elasto_push_multilayer_m_to_mech(ctx, ws->d_cell_m_mech, stream) ||
                !elastodynamics::elasto_compute_h_mel_and_energies(ctx, ctx.current_time, true, stream)) {
                context_end_compute_stream_work(ctx, operation);
                return false;
            }
            if constexpr (std::is_same<Scalar, double>::value) {
                if (ws->has_any_barnett && !ctx.disable_precession &&
                    ws->mode != FULLMAG_FDM_MECH_MODE_PRESCRIBED &&
                    ws->d_cell_omega_lat != nullptr) {
                    if (!elastodynamics::elasto_compute_cell_omega_lat_fp64(
                            ctx, ws->v.x, ws->v.y, ws->v.z, nullptr, ws->d_cell_omega_lat, stream)) {
                        context_end_compute_stream_work(ctx, operation);
                        return false;
                    }
                }
            }
        }
    }

    for (size_t li = 0; li < ctx.multilayer_layers.size(); ++li) {
        DeviceMultilayerLayer &layer = ctx.multilayer_layers[li];
        int grid = 0;
        if (!layer_launch_grid(ctx, layer.cell_count, operation, grid)) {
            context_end_compute_stream_work(ctx, operation);
            return false;
        }

        if (!copy_component_async<Scalar>(ctx, layer.tmp.x, layer.m.x, layer.cell_count, stream, "cudaMemcpyAsync(multilayer_tmp.x)") ||
            !copy_component_async<Scalar>(ctx, layer.tmp.y, layer.m.y, layer.cell_count, stream, "cudaMemcpyAsync(multilayer_tmp.y)") ||
            !copy_component_async<Scalar>(ctx, layer.tmp.z, layer.m.z, layer.cell_count, stream, "cudaMemcpyAsync(multilayer_tmp.z)"))
        {
            context_end_compute_stream_work(ctx, operation);
            return false;
        }

        const Scalar *h_mel_x = nullptr, *h_mel_y = nullptr, *h_mel_z = nullptr;
        if (ctx.elasto_ws != nullptr && li < ctx.elasto_ws->d_layer_h_mel_x.size()) {
            h_mel_x = static_cast<const Scalar *>(ctx.elasto_ws->d_layer_h_mel_x[li]);
            h_mel_y = static_cast<const Scalar *>(ctx.elasto_ws->d_layer_h_mel_y[li]);
            h_mel_z = static_cast<const Scalar *>(ctx.elasto_ws->d_layer_h_mel_z[li]);
        }

        const double alpha = layer.material.damping;
        const double gamma_bar = layer.material.gyromagnetic_ratio / (1.0 + alpha * alpha);
        const double ms = layer.material.saturation_magnetisation;
        const int has_valid_ms = ms > 0.0 ? 1 : 0;
        const double inv_mu0_ms = has_valid_ms ? (2.0 / (MU0 * ms)) : 0.0;
        const double inv_2dx = 0.5 / layer.native_grid.dx;
        const double inv_2dy = 0.5 / layer.native_grid.dy;
        const double inv_2dz = 0.5 / layer.native_grid.dz;
        const double c3x = layer.cubic_axis1[1] * layer.cubic_axis2[2] -
                           layer.cubic_axis1[2] * layer.cubic_axis2[1];
        const double c3y = layer.cubic_axis1[2] * layer.cubic_axis2[0] -
                           layer.cubic_axis1[0] * layer.cubic_axis2[2];
        const double c3z = layer.cubic_axis1[0] * layer.cubic_axis2[1] -
                           layer.cubic_axis1[1] * layer.cubic_axis2[0];
        multilayer_llg_rhs_kernel<Scalar><<<grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(layer.m.x),
            static_cast<const Scalar *>(layer.m.y),
            static_cast<const Scalar *>(layer.m.z),
            static_cast<const Scalar *>(layer.h_demag.x),
            static_cast<const Scalar *>(layer.h_demag.y),
            static_cast<const Scalar *>(layer.h_demag.z),
            static_cast<const Scalar *>(layer.h_ex.x),
            static_cast<const Scalar *>(layer.h_ex.y),
            static_cast<const Scalar *>(layer.h_ex.z),
            h_mel_x,
            h_mel_y,
            h_mel_z,
            ctx.has_multilayer_mtj ? static_cast<const Scalar *>(layer.h_mtj.x) : nullptr,
            ctx.has_multilayer_mtj ? static_cast<const Scalar *>(layer.h_mtj.y) : nullptr,
            ctx.has_multilayer_mtj ? static_cast<const Scalar *>(layer.h_mtj.z) : nullptr,
            (ctx.mtj_oersted != nullptr) ? static_cast<const Scalar *>(layer.h_oersted.x) : nullptr,
            (ctx.mtj_oersted != nullptr) ? static_cast<const Scalar *>(layer.h_oersted.y) : nullptr,
            (ctx.mtj_oersted != nullptr) ? static_cast<const Scalar *>(layer.h_oersted.z) : nullptr,
            context_mtj_has_interface_stt(ctx) ? static_cast<const Scalar *>(layer.t_mtj.x) : nullptr,
            context_mtj_has_interface_stt(ctx) ? static_cast<const Scalar *>(layer.t_mtj.y) : nullptr,
            context_mtj_has_interface_stt(ctx) ? static_cast<const Scalar *>(layer.t_mtj.z) : nullptr,
            layer.active_mask,
            static_cast<Scalar *>(layer.k1.x),
            static_cast<Scalar *>(layer.k1.y),
            static_cast<Scalar *>(layer.k1.z),
            layer.cell_count,
            static_cast<Scalar>(-gamma_bar),
            static_cast<Scalar>(alpha),
            static_cast<Scalar>(ctx.disable_precession ? 0.0 : 1.0),
            ctx.has_external_field ? 1 : 0,
            static_cast<Scalar>(ctx.external_field[0]),
            static_cast<Scalar>(ctx.external_field[1]),
            static_cast<Scalar>(ctx.external_field[2]),
            has_valid_ms,
            layer.has_uniaxial_anisotropy ? 1 : 0,
            static_cast<Scalar>(inv_mu0_ms * layer.Ku1),
            static_cast<Scalar>(2.0 * inv_mu0_ms * layer.Ku2),
            static_cast<Scalar>(layer.anisU[0]),
            static_cast<Scalar>(layer.anisU[1]),
            static_cast<Scalar>(layer.anisU[2]),
            layer.has_cubic_anisotropy ? 1 : 0,
            static_cast<Scalar>(-inv_mu0_ms * layer.Kc1),
            static_cast<Scalar>(-inv_mu0_ms * layer.Kc2),
            static_cast<Scalar>(-2.0 * inv_mu0_ms * layer.Kc3),
            static_cast<Scalar>(layer.cubic_axis1[0]),
            static_cast<Scalar>(layer.cubic_axis1[1]),
            static_cast<Scalar>(layer.cubic_axis1[2]),
            static_cast<Scalar>(layer.cubic_axis2[0]),
            static_cast<Scalar>(layer.cubic_axis2[1]),
            static_cast<Scalar>(layer.cubic_axis2[2]),
            static_cast<Scalar>(c3x),
            static_cast<Scalar>(c3y),
            static_cast<Scalar>(c3z),
            ctx.has_interfacial_dmi ? 1 : 0,
            static_cast<Scalar>(inv_mu0_ms * ctx.D_interfacial * inv_2dx),
            static_cast<Scalar>(inv_mu0_ms * ctx.D_interfacial * inv_2dy),
            layer.has_rotated_interfacial_dmi ? 1 : 0,
            static_cast<Scalar>(inv_mu0_ms * layer.D_rotated_interfacial * inv_2dx),
            static_cast<Scalar>(inv_mu0_ms * layer.D_rotated_interfacial * inv_2dy),
            ctx.has_bulk_dmi ? 1 : 0,
            static_cast<Scalar>(inv_mu0_ms * ctx.D_bulk * inv_2dx),
            static_cast<Scalar>(inv_mu0_ms * ctx.D_bulk * inv_2dy),
            static_cast<Scalar>(inv_mu0_ms * ctx.D_bulk * inv_2dz),
            layer.native_grid.nx,
            layer.native_grid.ny,
            layer.native_grid.nz,
            ctx.periodic_x ? 1 : 0,
            ctx.periodic_y ? 1 : 0,
            ctx.periodic_z ? 1 : 0,
            ctx.enable_exchange ? 1 : 0,
            ms,
            alpha,
            layer.material.gyromagnetic_ratio,
            std::is_same<Scalar, double>::value ? layer.ms_field : nullptr,
            std::is_same<Scalar, double>::value ? layer.alpha_field : nullptr,
            layer.Ku1,
            layer.Ku2,
            std::is_same<Scalar, double>::value ? layer.ku1_field : nullptr,
            std::is_same<Scalar, double>::value ? layer.ku2_field : nullptr,
            std::is_same<Scalar, double>::value ? layer.anisotropy_axis_x : nullptr,
            std::is_same<Scalar, double>::value ? layer.anisotropy_axis_y : nullptr,
            std::is_same<Scalar, double>::value ? layer.anisotropy_axis_z : nullptr,
            layer.Kc1,
            layer.Kc2,
            layer.Kc3,
            ctx.D_interfacial,
            layer.D_rotated_interfacial,
            ctx.D_bulk,
            std::is_same<Scalar, double>::value
                ? make_layer_curvilinear_dmi_params(ctx, layer)
                : make_disabled_curvilinear_dmi_params(),
            inv_2dx,
            inv_2dy,
            inv_2dz,
            (std::is_same<Scalar, double>::value && ctx.temperature > 0.0)
                ? static_cast<const double *>(layer.thermal_noise.x) : nullptr,
            (std::is_same<Scalar, double>::value && ctx.temperature > 0.0)
                ? static_cast<const double *>(layer.thermal_noise.y) : nullptr,
            (std::is_same<Scalar, double>::value && ctx.temperature > 0.0)
                ? static_cast<const double *>(layer.thermal_noise.z) : nullptr);

        if constexpr (std::is_same<Scalar, double>::value) {
            if (!elastodynamics::elasto_add_barnett_torque_multilayer_layer_fp64(
                    ctx, li, layer.m, layer.k1, false, stream)) {
                context_end_compute_stream_work(ctx, operation);
                return false;
            }
        }

        multilayer_heun_predictor_kernel<Scalar><<<grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(layer.tmp.x),
            static_cast<const Scalar *>(layer.tmp.y),
            static_cast<const Scalar *>(layer.tmp.z),
            static_cast<const Scalar *>(layer.k1.x),
            static_cast<const Scalar *>(layer.k1.y),
            static_cast<const Scalar *>(layer.k1.z),
            layer.active_mask,
            static_cast<Scalar *>(layer.m.x),
            static_cast<Scalar *>(layer.m.y),
            static_cast<Scalar *>(layer.m.z),
            layer.cell_count,
            static_cast<Scalar>(dt));
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, operation, err);
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    return context_end_compute_stream_work(ctx, operation);
}

template <typename Scalar>
bool correct_from_predicted(Context &ctx, double dt, const char *operation) {
    if (!context_begin_compute_stream_work(ctx, operation)) {
        return false;
    }
    cudaStream_t stream = context_compute_stream(ctx);
    if (ctx.elasto_ws != nullptr) {
        auto *ws = ctx.elasto_ws;
        if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, ctx.current_time + dt, true, stream)) {
                context_end_compute_stream_work(ctx, operation);
                return false;
            }
        } else {
            if constexpr (std::is_same<Scalar, double>::value) {
                if (ws->has_any_barnett && ws->d_cell_dm_dt != nullptr) {
                    if (!elastodynamics::elasto_push_multilayer_field_to_mech(
                            ctx, &DeviceMultilayerLayer::k1, ws->d_cell_dm_dt, stream)) {
                        context_end_compute_stream_work(ctx, operation);
                        return false;
                    }
                    ws->has_dm_dt = true;
                }
            }
            if (!elastodynamics::elasto_push_multilayer_m_to_mech(ctx, ws->d_cell_m_stage_b, stream) ||
                !elastodynamics::elasto_advance_stage_subcycled(
                    ctx, ctx.current_time, dt, ws->d_hermite_m0, ws->d_cell_m_stage_b, stream) ||
                !elastodynamics::elasto_push_multilayer_m_to_mech(ctx, ws->d_cell_m_mech, stream) ||
                !elastodynamics::elasto_compute_h_mel_and_energies(ctx, ctx.current_time + dt, true, stream)) {
                context_end_compute_stream_work(ctx, operation);
                return false;
            }
            if constexpr (std::is_same<Scalar, double>::value) {
                if (ws->has_any_barnett && !ctx.disable_precession &&
                    ws->mode != FULLMAG_FDM_MECH_MODE_PRESCRIBED &&
                    ws->d_cell_omega_lat != nullptr) {
                    if (!elastodynamics::elasto_compute_cell_omega_lat_fp64(
                            ctx, ws->v.x, ws->v.y, ws->v.z, nullptr, ws->d_cell_omega_lat, stream)) {
                        context_end_compute_stream_work(ctx, operation);
                        return false;
                    }
                }
            }
        }
    }

    for (size_t li = 0; li < ctx.multilayer_layers.size(); ++li) {
        DeviceMultilayerLayer &layer = ctx.multilayer_layers[li];
        int grid = 0;
        if (!layer_launch_grid(ctx, layer.cell_count, operation, grid)) {
            context_end_compute_stream_work(ctx, operation);
            return false;
        }
        const Scalar *h_mel_x = nullptr, *h_mel_y = nullptr, *h_mel_z = nullptr;
        if (ctx.elasto_ws != nullptr && li < ctx.elasto_ws->d_layer_h_mel_x.size()) {
            h_mel_x = static_cast<const Scalar *>(ctx.elasto_ws->d_layer_h_mel_x[li]);
            h_mel_y = static_cast<const Scalar *>(ctx.elasto_ws->d_layer_h_mel_y[li]);
            h_mel_z = static_cast<const Scalar *>(ctx.elasto_ws->d_layer_h_mel_z[li]);
        }

        const double alpha = layer.material.damping;
        const double gamma_bar = layer.material.gyromagnetic_ratio / (1.0 + alpha * alpha);
        const double ms = layer.material.saturation_magnetisation;
        const int has_valid_ms = ms > 0.0 ? 1 : 0;
        const double inv_mu0_ms = has_valid_ms ? (2.0 / (MU0 * ms)) : 0.0;
        const double inv_2dx = 0.5 / layer.native_grid.dx;
        const double inv_2dy = 0.5 / layer.native_grid.dy;
        const double inv_2dz = 0.5 / layer.native_grid.dz;
        const double c3x = layer.cubic_axis1[1] * layer.cubic_axis2[2] -
                           layer.cubic_axis1[2] * layer.cubic_axis2[1];
        const double c3y = layer.cubic_axis1[2] * layer.cubic_axis2[0] -
                           layer.cubic_axis1[0] * layer.cubic_axis2[2];
        const double c3z = layer.cubic_axis1[0] * layer.cubic_axis2[1] -
                           layer.cubic_axis1[1] * layer.cubic_axis2[0];
        multilayer_llg_rhs_kernel<Scalar><<<grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(layer.m.x),
            static_cast<const Scalar *>(layer.m.y),
            static_cast<const Scalar *>(layer.m.z),
            static_cast<const Scalar *>(layer.h_demag.x),
            static_cast<const Scalar *>(layer.h_demag.y),
            static_cast<const Scalar *>(layer.h_demag.z),
            static_cast<const Scalar *>(layer.h_ex.x),
            static_cast<const Scalar *>(layer.h_ex.y),
            static_cast<const Scalar *>(layer.h_ex.z),
            h_mel_x,
            h_mel_y,
            h_mel_z,
            ctx.has_multilayer_mtj ? static_cast<const Scalar *>(layer.h_mtj.x) : nullptr,
            ctx.has_multilayer_mtj ? static_cast<const Scalar *>(layer.h_mtj.y) : nullptr,
            ctx.has_multilayer_mtj ? static_cast<const Scalar *>(layer.h_mtj.z) : nullptr,
            (ctx.mtj_oersted != nullptr) ? static_cast<const Scalar *>(layer.h_oersted.x) : nullptr,
            (ctx.mtj_oersted != nullptr) ? static_cast<const Scalar *>(layer.h_oersted.y) : nullptr,
            (ctx.mtj_oersted != nullptr) ? static_cast<const Scalar *>(layer.h_oersted.z) : nullptr,
            context_mtj_has_interface_stt(ctx) ? static_cast<const Scalar *>(layer.t_mtj.x) : nullptr,
            context_mtj_has_interface_stt(ctx) ? static_cast<const Scalar *>(layer.t_mtj.y) : nullptr,
            context_mtj_has_interface_stt(ctx) ? static_cast<const Scalar *>(layer.t_mtj.z) : nullptr,
            layer.active_mask,
            static_cast<Scalar *>(layer.k2.x),
            static_cast<Scalar *>(layer.k2.y),
            static_cast<Scalar *>(layer.k2.z),
            layer.cell_count,
            static_cast<Scalar>(-gamma_bar),
            static_cast<Scalar>(alpha),
            static_cast<Scalar>(ctx.disable_precession ? 0.0 : 1.0),
            ctx.has_external_field ? 1 : 0,
            static_cast<Scalar>(ctx.external_field[0]),
            static_cast<Scalar>(ctx.external_field[1]),
            static_cast<Scalar>(ctx.external_field[2]),
            has_valid_ms,
            layer.has_uniaxial_anisotropy ? 1 : 0,
            static_cast<Scalar>(inv_mu0_ms * layer.Ku1),
            static_cast<Scalar>(2.0 * inv_mu0_ms * layer.Ku2),
            static_cast<Scalar>(layer.anisU[0]),
            static_cast<Scalar>(layer.anisU[1]),
            static_cast<Scalar>(layer.anisU[2]),
            layer.has_cubic_anisotropy ? 1 : 0,
            static_cast<Scalar>(-inv_mu0_ms * layer.Kc1),
            static_cast<Scalar>(-inv_mu0_ms * layer.Kc2),
            static_cast<Scalar>(-2.0 * inv_mu0_ms * layer.Kc3),
            static_cast<Scalar>(layer.cubic_axis1[0]),
            static_cast<Scalar>(layer.cubic_axis1[1]),
            static_cast<Scalar>(layer.cubic_axis1[2]),
            static_cast<Scalar>(layer.cubic_axis2[0]),
            static_cast<Scalar>(layer.cubic_axis2[1]),
            static_cast<Scalar>(layer.cubic_axis2[2]),
            static_cast<Scalar>(c3x),
            static_cast<Scalar>(c3y),
            static_cast<Scalar>(c3z),
            ctx.has_interfacial_dmi ? 1 : 0,
            static_cast<Scalar>(inv_mu0_ms * ctx.D_interfacial * inv_2dx),
            static_cast<Scalar>(inv_mu0_ms * ctx.D_interfacial * inv_2dy),
            layer.has_rotated_interfacial_dmi ? 1 : 0,
            static_cast<Scalar>(inv_mu0_ms * layer.D_rotated_interfacial * inv_2dx),
            static_cast<Scalar>(inv_mu0_ms * layer.D_rotated_interfacial * inv_2dy),
            ctx.has_bulk_dmi ? 1 : 0,
            static_cast<Scalar>(inv_mu0_ms * ctx.D_bulk * inv_2dx),
            static_cast<Scalar>(inv_mu0_ms * ctx.D_bulk * inv_2dy),
            static_cast<Scalar>(inv_mu0_ms * ctx.D_bulk * inv_2dz),
            layer.native_grid.nx,
            layer.native_grid.ny,
            layer.native_grid.nz,
            ctx.periodic_x ? 1 : 0,
            ctx.periodic_y ? 1 : 0,
            ctx.periodic_z ? 1 : 0,
            ctx.enable_exchange ? 1 : 0,
            ms,
            alpha,
            layer.material.gyromagnetic_ratio,
            std::is_same<Scalar, double>::value ? layer.ms_field : nullptr,
            std::is_same<Scalar, double>::value ? layer.alpha_field : nullptr,
            layer.Ku1,
            layer.Ku2,
            std::is_same<Scalar, double>::value ? layer.ku1_field : nullptr,
            std::is_same<Scalar, double>::value ? layer.ku2_field : nullptr,
            std::is_same<Scalar, double>::value ? layer.anisotropy_axis_x : nullptr,
            std::is_same<Scalar, double>::value ? layer.anisotropy_axis_y : nullptr,
            std::is_same<Scalar, double>::value ? layer.anisotropy_axis_z : nullptr,
            layer.Kc1,
            layer.Kc2,
            layer.Kc3,
            ctx.D_interfacial,
            layer.D_rotated_interfacial,
            ctx.D_bulk,
            std::is_same<Scalar, double>::value
                ? make_layer_curvilinear_dmi_params(ctx, layer)
                : make_disabled_curvilinear_dmi_params(),
            inv_2dx,
            inv_2dy,
            inv_2dz,
            (std::is_same<Scalar, double>::value && ctx.temperature > 0.0)
                ? static_cast<const double *>(layer.thermal_noise.x) : nullptr,
            (std::is_same<Scalar, double>::value && ctx.temperature > 0.0)
                ? static_cast<const double *>(layer.thermal_noise.y) : nullptr,
            (std::is_same<Scalar, double>::value && ctx.temperature > 0.0)
                ? static_cast<const double *>(layer.thermal_noise.z) : nullptr);

        if constexpr (std::is_same<Scalar, double>::value) {
            if (!elastodynamics::elasto_add_barnett_torque_multilayer_layer_fp64(
                    ctx, li, layer.m, layer.k2, false, stream)) {
                context_end_compute_stream_work(ctx, operation);
                return false;
            }
        }

        multilayer_heun_corrector_kernel<Scalar><<<grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(layer.tmp.x),
            static_cast<const Scalar *>(layer.tmp.y),
            static_cast<const Scalar *>(layer.tmp.z),
            static_cast<const Scalar *>(layer.k1.x),
            static_cast<const Scalar *>(layer.k1.y),
            static_cast<const Scalar *>(layer.k1.z),
            static_cast<const Scalar *>(layer.k2.x),
            static_cast<const Scalar *>(layer.k2.y),
            static_cast<const Scalar *>(layer.k2.z),
            layer.active_mask,
            static_cast<Scalar *>(layer.m.x),
            static_cast<Scalar *>(layer.m.y),
            static_cast<Scalar *>(layer.m.z),
            layer.cell_count,
            static_cast<Scalar>(0.5 * dt));
    }

    if constexpr (std::is_same<Scalar, double>::value) {
        if (ctx.elasto_ws != nullptr && ctx.elasto_ws->has_any_barnett &&
            ctx.elasto_ws->mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC &&
            ctx.elasto_ws->mode != FULLMAG_FDM_MECH_MODE_PRESCRIBED &&
            ctx.elasto_ws->d_cell_dm_dt != nullptr) {
            if (!elastodynamics::elasto_push_multilayer_field_to_mech(
                    ctx, &DeviceMultilayerLayer::k2, ctx.elasto_ws->d_cell_dm_dt, stream)) {
                context_end_compute_stream_work(ctx, operation);
                return false;
            }
            ctx.elasto_ws->has_dm_dt = true;
        }
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, operation, err);
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    return context_end_compute_stream_work(ctx, operation);
}

template <typename Scalar>
bool refresh_mtj_transport_and_fields(
    Context &ctx,
    bool (*refresh_mtj)(Context &ctx),
    double t_stage,
    double dt_stage,
    uint32_t stage_idx)
{
    if constexpr (std::is_same<Scalar, double>::value) {
        if (ctx.mtj_transport != nullptr) {
            if (!launch_multilayer_mtj_stage_eval_fp64(ctx, t_stage, dt_stage, stage_idx)) {
                return false;
            }
            if (!launch_multilayer_interface_stt_fp64(ctx)) {
                return false;
            }
            if (ctx.mtj_oersted != nullptr && !launch_multilayer_oersted_fp64(ctx)) {
                return false;
            }
        }
        if (ctx.tier2_transport != nullptr) {
            if (!launch_multilayer_tier2_stage_eval_fp64(ctx, t_stage, dt_stage, stage_idx)) {
                return false;
            }
        }
    } else if (ctx.mtj_transport != nullptr || ctx.tier2_transport != nullptr) {
        ctx.last_error = "multilayer MTJ transport/circuit requires FP64 precision";
        return false;
    }
    if (ctx.has_multilayer_mtj && !refresh_mtj(ctx)) {
        return false;
    }
    return true;
}

template <typename Scalar>
void launch_multilayer_heun_step_impl(
    Context &ctx,
    double dt,
    fullmag_fdm_step_stats *stats,
    void (*refresh_demag)(Context &ctx),
    void (*refresh_exchange)(Context &ctx),
    bool (*refresh_mtj)(Context &ctx),
    const char *operation)
{
    if (!ctx.has_multilayer_plan_v2) {
        ctx.last_error = std::string(operation) + " requires a staged v2 multilayer plan";
        return;
    }
    if (dt <= 0.0) {
        ctx.last_error = std::string(operation) + " requires dt_seconds > 0";
        return;
    }
    if constexpr (!std::is_same<Scalar, double>::value) {
        if (ctx.temperature > 0.0) {
            ctx.last_error = "multilayer CUDA thermal noise requires FP64 double precision";
            return;
        }
    }

    ctx.last_error.clear();
    if constexpr (std::is_same<Scalar, double>::value) {
        if (ctx.temperature > 0.0 && !ensure_multilayer_thermal_noise_fp64(ctx, dt, operation)) {
            return;
        }
    }
    const double t_n = ctx.current_time;
    const bool reuse_demag =
        ctx.enable_demag &&
        context_endpoint_fields_are_fresh(ctx, OBSERVABLE_ENDPOINT_H_DEMAG);
    const bool reuse_exchange =
        ctx.enable_exchange &&
        context_endpoint_fields_are_fresh(ctx, OBSERVABLE_ENDPOINT_H_EX);
    if (reuse_demag || reuse_exchange) {
        ++ctx.endpoint_field_cache.refresh_cache_hit_count;
    }
    if (ctx.enable_demag && !reuse_demag) {
        refresh_demag(ctx);
        if (!ctx.last_error.empty()) return;
    }
    if (ctx.enable_exchange && !reuse_exchange) {
        refresh_exchange(ctx);
        if (!ctx.last_error.empty()) return;
    }
    if (!refresh_mtj_transport_and_fields<Scalar>(ctx, refresh_mtj, t_n, 0.0, 0u)) {
        return;
    }

    // Clear endpoint freshness before mutating layer.m and staging Stage 2
    // so an aborted/rolled-back step never leaves stale fields marked fresh.
    ctx.endpoint_field_cache.valid_field_mask = 0;
    ctx.observables_valid = false;
    ctx.multilayer_pending_endpoint_field_mask = 0;

    if (!save_original_and_predict<Scalar>(ctx, dt, operation)) return;

    if (ctx.enable_demag) {
        refresh_demag(ctx);
        if (!ctx.last_error.empty()) return;
    }
    if (ctx.enable_exchange) {
        refresh_exchange(ctx);
        if (!ctx.last_error.empty()) return;
    }
    if (!refresh_mtj_transport_and_fields<Scalar>(ctx, refresh_mtj, t_n + dt, dt, 1u)) {
        return;
    }

    if (!correct_from_predicted<Scalar>(ctx, dt, operation)) return;

    if (ctx.enable_demag) {
        refresh_demag(ctx);
        if (!ctx.last_error.empty()) return;
    }
    if (ctx.enable_exchange) {
        refresh_exchange(ctx);
        if (!ctx.last_error.empty()) return;
    }
    if (!refresh_mtj_transport_and_fields<Scalar>(ctx, refresh_mtj, t_n + dt, dt, 2u)) {
        return;
    }
    if constexpr (std::is_same<Scalar, double>::value) {
        if (ctx.mtj_transport != nullptr &&
            !launch_multilayer_mtj_commit_step_fp64(ctx, t_n, dt)) {
            return;
        }
    }

    ctx.multilayer_pending_endpoint_field_mask =
        (ctx.enable_demag ? OBSERVABLE_ENDPOINT_H_DEMAG : 0) |
        (ctx.enable_exchange ? OBSERVABLE_ENDPOINT_H_EX : 0);
    context_stage_accepted_step(ctx, dt);
    fullmag_fdm_note_multilayer_rhs_device_execution(ctx);
    fullmag_fdm_fill_step_stats_metadata(ctx, stats, dt);
}

} // namespace

void launch_multilayer_heun_step_fp64(
    Context &ctx,
    double dt,
    fullmag_fdm_step_stats *stats)
{
    launch_multilayer_heun_step_impl<double>(
        ctx,
        dt,
        stats,
        launch_multilayer_demag_field_fp64,
        launch_multilayer_exchange_field_fp64,
        launch_multilayer_mtj_field_fp64,
        "launch_multilayer_heun_step_fp64");
}

void launch_multilayer_heun_step_fp32(
    Context &ctx,
    double dt,
    fullmag_fdm_step_stats *stats)
{
    launch_multilayer_heun_step_impl<float>(
        ctx,
        dt,
        stats,
        launch_multilayer_demag_field_fp32,
        launch_multilayer_exchange_field_fp32,
        launch_multilayer_mtj_field_fp32,
        "launch_multilayer_heun_step_fp32");
}

} // namespace fdm
} // namespace fullmag
