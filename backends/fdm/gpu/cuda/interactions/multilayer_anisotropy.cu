/*
 * multilayer_anisotropy.cu - Layer-local anisotropy field for staged FDM v2 layers.
 *
 * This owner mirrors the staged v2 RHS anisotropy equations so per-layer H_ANI
 * observables can be copied without rebuilding a full effective field.
 */

#include "context.hpp"

#include <cuda_runtime.h>
#include <limits>
#include <string>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace {

constexpr int BLOCK_SIZE = 256;
constexpr double MU0 = 4.0 * 3.141592653589793238462643383279502884 * 1.0e-7;

template <typename Scalar>
__global__ void multilayer_anisotropy_field_kernel(
    const Scalar *__restrict__ mx,
    const Scalar *__restrict__ my,
    const Scalar *__restrict__ mz,
    const uint8_t *__restrict__ active_mask,
    Scalar *__restrict__ hx,
    Scalar *__restrict__ hy,
    Scalar *__restrict__ hz,
    uint64_t n,
    int has_valid_ms,
    double ms_scalar,
    const double *__restrict__ ms_field,
    int has_uniaxial_anisotropy,
    Scalar uni_pf1,
    Scalar uni_pf2,
    double Ku1,
    double Ku2,
    Scalar anis_u_x,
    Scalar anis_u_y,
    Scalar anis_u_z,
    const double *__restrict__ ku1_field,
    const double *__restrict__ ku2_field,
    const double *__restrict__ anis_ux,
    const double *__restrict__ anis_uy,
    const double *__restrict__ anis_uz,
    int has_cubic_anisotropy,
    Scalar cub_pf1,
    Scalar cub_pf2,
    Scalar cub_pf3,
    double Kc1,
    double Kc2,
    double Kc3,
    Scalar cubic_axis1_x,
    Scalar cubic_axis1_y,
    Scalar cubic_axis1_z,
    Scalar cubic_axis2_x,
    Scalar cubic_axis2_y,
    Scalar cubic_axis2_z,
    Scalar cubic_axis3_x,
    Scalar cubic_axis3_y,
    Scalar cubic_axis3_z)
{
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    const double ms_i =
        (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
            ? ms_field[idx]
            : ms_scalar;
    const bool ms_ok = (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
        ? (ms_i > 0.0)
        : (has_valid_ms != 0);

    if ((active_mask && active_mask[idx] == 0) ||
        !ms_ok ||
        (!has_uniaxial_anisotropy && !has_cubic_anisotropy))
    {
        hx[idx] = static_cast<Scalar>(0);
        hy[idx] = static_cast<Scalar>(0);
        hz[idx] = static_cast<Scalar>(0);
        return;
    }

    const Scalar m0 = mx[idx];
    const Scalar m1 = my[idx];
    const Scalar m2 = mz[idx];
    Scalar h0 = static_cast<Scalar>(0);
    Scalar h1 = static_cast<Scalar>(0);
    Scalar h2 = static_cast<Scalar>(0);
    const double inv_mu0_ms_i =
        (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
            ? (2.0 / (MU0 * ms_i))
            : 0.0;

    if (has_uniaxial_anisotropy) {
        const Scalar u_x =
            (sizeof(Scalar) == sizeof(double) && anis_ux != nullptr)
                ? static_cast<Scalar>(anis_ux[idx])
                : anis_u_x;
        const Scalar u_y =
            (sizeof(Scalar) == sizeof(double) && anis_uy != nullptr)
                ? static_cast<Scalar>(anis_uy[idx])
                : anis_u_y;
        const Scalar u_z =
            (sizeof(Scalar) == sizeof(double) && anis_uz != nullptr)
                ? static_cast<Scalar>(anis_uz[idx])
                : anis_u_z;
        const Scalar eff_pf1 =
            (sizeof(Scalar) == sizeof(double) && (ms_field != nullptr || ku1_field != nullptr))
                ? static_cast<Scalar>(
                      (ms_field != nullptr ? inv_mu0_ms_i : (2.0 / (MU0 * ms_scalar))) *
                      (ku1_field != nullptr ? ku1_field[idx] : Ku1))
                : uni_pf1;
        const Scalar eff_pf2 =
            (sizeof(Scalar) == sizeof(double) && (ms_field != nullptr || ku2_field != nullptr))
                ? static_cast<Scalar>(
                      2.0 * (ms_field != nullptr ? inv_mu0_ms_i : (2.0 / (MU0 * ms_scalar))) *
                      (ku2_field != nullptr ? ku2_field[idx] : Ku2))
                : uni_pf2;
        const Scalar m_dot_u = m0 * u_x + m1 * u_y + m2 * u_z;
        const Scalar m_dot_u_sq = m_dot_u * m_dot_u;
        const Scalar term = m_dot_u * (eff_pf1 + eff_pf2 * m_dot_u_sq);
        h0 += term * u_x;
        h1 += term * u_y;
        h2 += term * u_z;
    }

    if (has_cubic_anisotropy) {
        const Scalar c_pf1 =
            (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
                ? static_cast<Scalar>(-inv_mu0_ms_i * Kc1)
                : cub_pf1;
        const Scalar c_pf2 =
            (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
                ? static_cast<Scalar>(-inv_mu0_ms_i * Kc2)
                : cub_pf2;
        const Scalar c_pf3 =
            (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
                ? static_cast<Scalar>(-2.0 * inv_mu0_ms_i * Kc3)
                : cub_pf3;
        const Scalar mc1 = m0 * cubic_axis1_x + m1 * cubic_axis1_y + m2 * cubic_axis1_z;
        const Scalar mc2 = m0 * cubic_axis2_x + m1 * cubic_axis2_y + m2 * cubic_axis2_z;
        const Scalar mc3 = m0 * cubic_axis3_x + m1 * cubic_axis3_y + m2 * cubic_axis3_z;
        const Scalar m1sq = mc1 * mc1;
        const Scalar m2sq = mc2 * mc2;
        const Scalar m3sq = mc3 * mc3;
        const Scalar sigma = m1sq * m2sq + m2sq * m3sq + m1sq * m3sq;

        const Scalar g1 =
            mc1 * ((c_pf1 + c_pf3 * sigma) * (m2sq + m3sq) + c_pf2 * m2sq * m3sq);
        const Scalar g2 =
            mc2 * ((c_pf1 + c_pf3 * sigma) * (m1sq + m3sq) + c_pf2 * m1sq * m3sq);
        const Scalar g3 =
            mc3 * ((c_pf1 + c_pf3 * sigma) * (m1sq + m2sq) + c_pf2 * m1sq * m2sq);

        h0 += g1 * cubic_axis1_x + g2 * cubic_axis2_x + g3 * cubic_axis3_x;
        h1 += g1 * cubic_axis1_y + g2 * cubic_axis2_y + g3 * cubic_axis3_y;
        h2 += g1 * cubic_axis1_z + g2 * cubic_axis2_z + g3 * cubic_axis3_z;
    }

    hx[idx] = h0;
    hy[idx] = h1;
    hz[idx] = h2;
}

bool layer_launch_grid(Context &ctx, uint64_t n, const char *operation, int &grid)
{
    const uint64_t blocks = (n + BLOCK_SIZE - 1) / BLOCK_SIZE;
    if (blocks > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
        ctx.last_error = std::string(operation) + ": CUDA grid dimension exceeds int range";
        return false;
    }
    grid = static_cast<int>(blocks);
    return true;
}

template <typename Scalar>
bool launch_multilayer_anisotropy_field_impl(Context &ctx, const char *operation)
{
    if (!ctx.has_multilayer_plan_v2) {
        ctx.last_error = std::string(operation) + " requires a staged v2 multilayer plan";
        return false;
    }
    if (!context_begin_compute_stream_work(ctx, operation)) {
        return false;
    }

    cudaStream_t stream = context_compute_stream(ctx);
    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        int grid = 0;
        if (!layer_launch_grid(ctx, layer.cell_count, operation, grid)) {
            context_end_compute_stream_work(ctx, operation);
            return false;
        }

        const double ms = layer.material.saturation_magnetisation;
        const int has_valid_ms = ms > 0.0 ? 1 : 0;
        const double inv_mu0_ms = has_valid_ms ? (2.0 / (MU0 * ms)) : 0.0;
        const double c3x = layer.cubic_axis1[1] * layer.cubic_axis2[2] -
                           layer.cubic_axis1[2] * layer.cubic_axis2[1];
        const double c3y = layer.cubic_axis1[2] * layer.cubic_axis2[0] -
                           layer.cubic_axis1[0] * layer.cubic_axis2[2];
        const double c3z = layer.cubic_axis1[0] * layer.cubic_axis2[1] -
                           layer.cubic_axis1[1] * layer.cubic_axis2[0];

        multilayer_anisotropy_field_kernel<Scalar><<<grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(layer.m.x),
            static_cast<const Scalar *>(layer.m.y),
            static_cast<const Scalar *>(layer.m.z),
            layer.active_mask,
            static_cast<Scalar *>(layer.h_ani.x),
            static_cast<Scalar *>(layer.h_ani.y),
            static_cast<Scalar *>(layer.h_ani.z),
            layer.cell_count,
            has_valid_ms,
            ms,
            sizeof(Scalar) == sizeof(double) ? layer.ms_field : nullptr,
            layer.has_uniaxial_anisotropy ? 1 : 0,
            static_cast<Scalar>(inv_mu0_ms * layer.Ku1),
            static_cast<Scalar>(2.0 * inv_mu0_ms * layer.Ku2),
            layer.Ku1,
            layer.Ku2,
            static_cast<Scalar>(layer.anisU[0]),
            static_cast<Scalar>(layer.anisU[1]),
            static_cast<Scalar>(layer.anisU[2]),
            sizeof(Scalar) == sizeof(double) ? layer.ku1_field : nullptr,
            sizeof(Scalar) == sizeof(double) ? layer.ku2_field : nullptr,
            sizeof(Scalar) == sizeof(double) ? layer.anisotropy_axis_x : nullptr,
            sizeof(Scalar) == sizeof(double) ? layer.anisotropy_axis_y : nullptr,
            sizeof(Scalar) == sizeof(double) ? layer.anisotropy_axis_z : nullptr,
            layer.has_cubic_anisotropy ? 1 : 0,
            static_cast<Scalar>(-inv_mu0_ms * layer.Kc1),
            static_cast<Scalar>(-inv_mu0_ms * layer.Kc2),
            static_cast<Scalar>(-2.0 * inv_mu0_ms * layer.Kc3),
            layer.Kc1,
            layer.Kc2,
            layer.Kc3,
            static_cast<Scalar>(layer.cubic_axis1[0]),
            static_cast<Scalar>(layer.cubic_axis1[1]),
            static_cast<Scalar>(layer.cubic_axis1[2]),
            static_cast<Scalar>(layer.cubic_axis2[0]),
            static_cast<Scalar>(layer.cubic_axis2[1]),
            static_cast<Scalar>(layer.cubic_axis2[2]),
            static_cast<Scalar>(c3x),
            static_cast<Scalar>(c3y),
            static_cast<Scalar>(c3z));
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, operation, err);
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    if (!context_end_compute_stream_work(ctx, operation)) return false;
    if (ctx.has_uniaxial_anisotropy || ctx.has_cubic_anisotropy) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_ANISOTROPY);
    }
    return true;
}

} // namespace

bool launch_multilayer_anisotropy_field_fp64(Context &ctx)
{
    return launch_multilayer_anisotropy_field_impl<double>(
        ctx,
        "launch_multilayer_anisotropy_field_fp64");
}

bool launch_multilayer_anisotropy_field_fp32(Context &ctx)
{
    return launch_multilayer_anisotropy_field_impl<float>(
        ctx,
        "launch_multilayer_anisotropy_field_fp32");
}

} // namespace fdm
} // namespace fullmag
