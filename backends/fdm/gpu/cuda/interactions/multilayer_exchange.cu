/*
 * multilayer_exchange.cu - Layer-local exchange field for staged FDM v2 layers.
 *
 * The uniform-A six-neighbor stencil uses the layer's native grid, open
 * Neumann boundaries or periodic seams, and active-mask clamping.
 */

#include "context.hpp"

#include <cuda_runtime.h>
#include <limits>
#include <string>
#include <type_traits>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace {

constexpr int BLOCK_SIZE = 256;
constexpr double MU0 = 4.0 * 3.141592653589793238462643383279502884 * 1.0e-7;

__device__ __forceinline__ uint64_t layer_neighbor_index(
    uint32_t coord,
    uint32_t dim,
    uint64_t stride,
    uint64_t idx,
    int delta,
    bool periodic)
{
    if (delta < 0) {
        if (coord > 0) return idx - stride;
        return periodic ? idx + (dim - 1u) * stride : idx;
    }
    if (coord + 1 < dim) return idx + stride;
    return periodic ? idx - (dim - 1u) * stride : idx;
}

template <typename Scalar>
__global__ void multilayer_exchange_field_kernel(
    const Scalar * __restrict__ mx,
    const Scalar * __restrict__ my,
    const Scalar * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    Scalar * __restrict__ hx,
    Scalar * __restrict__ hy,
    Scalar * __restrict__ hz,
    uint64_t n,
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    bool periodic_x,
    bool periodic_y,
    Scalar inv_dx2,
    Scalar inv_dy2,
    Scalar inv_dz2,
    Scalar prefactor,
    Scalar coeff_x,
    Scalar coeff_y,
    Scalar coeff_z,
    double ms_scalar,
    double exchange_a,
    const double * __restrict__ ms_field,
    int has_exchange_faces,
    const double * __restrict__ face_xp,
    const double * __restrict__ face_yp,
    const double * __restrict__ face_zp)
{
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    if (active_mask && active_mask[idx] == 0) {
        hx[idx] = static_cast<Scalar>(0);
        hy[idx] = static_cast<Scalar>(0);
        hz[idx] = static_cast<Scalar>(0);
        return;
    }

    const uint64_t xy = static_cast<uint64_t>(nx) * ny;
    const uint32_t z = static_cast<uint32_t>(idx / xy);
    const uint64_t rem = idx - static_cast<uint64_t>(z) * xy;
    const uint32_t y = static_cast<uint32_t>(rem / nx);
    const uint32_t x = static_cast<uint32_t>(rem - static_cast<uint64_t>(y) * nx);

    uint64_t xm = layer_neighbor_index(x, nx, 1, idx, -1, periodic_x);
    uint64_t xp = layer_neighbor_index(x, nx, 1, idx, +1, periodic_x);
    uint64_t ym = layer_neighbor_index(y, ny, nx, idx, -1, periodic_y);
    uint64_t yp = layer_neighbor_index(y, ny, nx, idx, +1, periodic_y);
    uint64_t zm = layer_neighbor_index(z, nz, xy, idx, -1, false);
    uint64_t zp = layer_neighbor_index(z, nz, xy, idx, +1, false);

    if (active_mask) {
        if (active_mask[xm] == 0) xm = idx;
        if (active_mask[xp] == 0) xp = idx;
        if (active_mask[ym] == 0) ym = idx;
        if (active_mask[yp] == 0) yp = idx;
        if (active_mask[zm] == 0) zm = idx;
        if (active_mask[zp] == 0) zp = idx;
    }

    const Scalar cx = mx[idx];
    const Scalar cy = my[idx];
    const Scalar cz = mz[idx];

    if constexpr (std::is_same<Scalar, float>::value) {
        const float two_cx = 2.0f * cx;
        const float two_cy = 2.0f * cy;
        const float two_cz = 2.0f * cz;
        const float dx_x = (mx[xp] - two_cx) + mx[xm];
        const float dy_x = (mx[yp] - two_cx) + mx[ym];
        const float dz_x = (mx[zp] - two_cx) + mx[zm];
        const float dx_y = (my[xp] - two_cy) + my[xm];
        const float dy_y = (my[yp] - two_cy) + my[ym];
        const float dz_y = (my[zp] - two_cy) + my[zm];
        const float dx_z = (mz[xp] - two_cz) + mz[xm];
        const float dy_z = (mz[yp] - two_cz) + mz[ym];
        const float dz_z = (mz[zp] - two_cz) + mz[zm];
        hx[idx] = fmaf(dz_x, coeff_z, fmaf(dy_x, coeff_y, dx_x * coeff_x));
        hy[idx] = fmaf(dz_y, coeff_z, fmaf(dy_y, coeff_y, dx_y * coeff_x));
        hz[idx] = fmaf(dz_z, coeff_z, fmaf(dy_z, coeff_y, dx_z * coeff_x));
    } else {
        const double ms_i = ms_field ? ms_field[idx] : ms_scalar;
        if (!(ms_i > 0.0)) {
            hx[idx] = 0.0;
            hy[idx] = 0.0;
            hz[idx] = 0.0;
            return;
        }
        if (has_exchange_faces && face_xp != nullptr && face_yp != nullptr && face_zp != nullptr) {
            const double A_xm = face_xp[xm];
            const double A_xp = face_xp[idx];
            const double A_ym = face_yp[ym];
            const double A_yp = face_yp[idx];
            const double A_zm = face_zp[zm];
            const double A_zp = face_zp[idx];

            const double ex = A_xp * (mx[xp] - cx) * inv_dx2 + A_xm * (mx[xm] - cx) * inv_dx2
                            + A_yp * (mx[yp] - cx) * inv_dy2 + A_ym * (mx[ym] - cx) * inv_dy2
                            + A_zp * (mx[zp] - cx) * inv_dz2 + A_zm * (mx[zm] - cx) * inv_dz2;
            const double ey = A_xp * (my[xp] - cy) * inv_dx2 + A_xm * (my[xm] - cy) * inv_dx2
                            + A_yp * (my[yp] - cy) * inv_dy2 + A_ym * (my[ym] - cy) * inv_dy2
                            + A_zp * (my[zp] - cy) * inv_dz2 + A_zm * (my[zm] - cy) * inv_dz2;
            const double ez = A_xp * (mz[xp] - cz) * inv_dx2 + A_xm * (mz[xm] - cz) * inv_dx2
                            + A_yp * (mz[yp] - cz) * inv_dy2 + A_ym * (mz[ym] - cz) * inv_dy2
                            + A_zp * (mz[zp] - cz) * inv_dz2 + A_zm * (mz[zm] - cz) * inv_dz2;

            const double scale = (2.0 / MU0) / ms_i;
            hx[idx] = scale * ex;
            hy[idx] = scale * ey;
            hz[idx] = scale * ez;
        } else {
            const double lap_x = (mx[xp] - 2.0 * cx + mx[xm]) * inv_dx2
                + (mx[yp] - 2.0 * cx + mx[ym]) * inv_dy2
                + (mx[zp] - 2.0 * cx + mx[zm]) * inv_dz2;
            const double lap_y = (my[xp] - 2.0 * cy + my[xm]) * inv_dx2
                + (my[yp] - 2.0 * cy + my[ym]) * inv_dy2
                + (my[zp] - 2.0 * cy + my[zm]) * inv_dz2;
            const double lap_z = (mz[xp] - 2.0 * cz + mz[xm]) * inv_dx2
                + (mz[yp] - 2.0 * cz + mz[ym]) * inv_dy2
                + (mz[zp] - 2.0 * cz + mz[zm]) * inv_dz2;

            const double scale = ms_field
                ? ((2.0 * exchange_a / MU0) / ms_i)
                : static_cast<double>(prefactor);
            hx[idx] = scale * lap_x;
            hy[idx] = scale * lap_y;
            hz[idx] = scale * lap_z;
        }
    }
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

template <typename Scalar>
void launch_multilayer_exchange_field_impl(Context &ctx, const char *operation) {
    if (!ctx.enable_exchange) {
        return;
    }
    if (!ctx.has_multilayer_plan_v2) {
        ctx.last_error = std::string(operation) + " requires a staged v2 multilayer plan";
        return;
    }
    if (!context_begin_compute_stream_work(ctx, operation)) {
        return;
    }

    cudaStream_t stream = context_compute_stream(ctx);
    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        int grid = 0;
        if (!layer_launch_grid(ctx, layer.cell_count, operation, grid)) {
            context_end_compute_stream_work(ctx, operation);
            return;
        }
        const double inv_dx2 = 1.0 / (layer.native_grid.dx * layer.native_grid.dx);
        const double inv_dy2 = 1.0 / (layer.native_grid.dy * layer.native_grid.dy);
        const double inv_dz2 = 1.0 / (layer.native_grid.dz * layer.native_grid.dz);
        const double prefactor = layer.material.saturation_magnetisation > 0.0
            ? (2.0 * layer.material.exchange_stiffness /
               (MU0 * layer.material.saturation_magnetisation))
            : 0.0;

        multilayer_exchange_field_kernel<Scalar><<<grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(layer.m.x),
            static_cast<const Scalar *>(layer.m.y),
            static_cast<const Scalar *>(layer.m.z),
            layer.active_mask,
            static_cast<Scalar *>(layer.h_ex.x),
            static_cast<Scalar *>(layer.h_ex.y),
            static_cast<Scalar *>(layer.h_ex.z),
            layer.cell_count,
            layer.native_grid.nx,
            layer.native_grid.ny,
            layer.native_grid.nz,
            layer.periodic_x,
            layer.periodic_y,
            static_cast<Scalar>(inv_dx2),
            static_cast<Scalar>(inv_dy2),
            static_cast<Scalar>(inv_dz2),
            static_cast<Scalar>(prefactor),
            static_cast<Scalar>(prefactor * inv_dx2),
            static_cast<Scalar>(prefactor * inv_dy2),
            static_cast<Scalar>(prefactor * inv_dz2),
            layer.material.saturation_magnetisation,
            layer.material.exchange_stiffness,
            sizeof(Scalar) == sizeof(double) ? layer.ms_field : nullptr,
            (sizeof(Scalar) == sizeof(double) && layer.has_exchange_faces) ? 1 : 0,
            sizeof(Scalar) == sizeof(double) ? layer.exchange_face_xp : nullptr,
            sizeof(Scalar) == sizeof(double) ? layer.exchange_face_yp : nullptr,
            sizeof(Scalar) == sizeof(double) ? layer.exchange_face_zp : nullptr);
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, operation, err);
        context_end_compute_stream_work(ctx, operation);
        return;
    }
    if (context_end_compute_stream_work(ctx, operation)) {
        ++ctx.endpoint_field_cache.exchange_evaluation_count;
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_EXCHANGE);
    }
}

} // namespace

void launch_multilayer_exchange_field_fp64(Context &ctx) {
    launch_multilayer_exchange_field_impl<double>(ctx, "launch_multilayer_exchange_field_fp64");
}

void launch_multilayer_exchange_field_fp32(Context &ctx) {
    launch_multilayer_exchange_field_impl<float>(ctx, "launch_multilayer_exchange_field_fp32");
}

} // namespace fdm
} // namespace fullmag
