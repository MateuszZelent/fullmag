/*
 * multilayer_exchange_bias.cu - Deterministic CUDA multilayer MTJ
 * static unidirectional / rotatable exchange-bias field and energy kernels.
 */

#include "context.hpp"

#include <cuda_runtime.h>
#include <algorithm>
#include <limits>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace {

constexpr int MTJ_BLOCK_SIZE = 256;
constexpr uint64_t MTJ_MAX_BLOCKS = 1024;
constexpr double MTJ_MU0 = 4.0 * 3.141592653589793238462643383279502884 * 1.0e-7;

template <typename Scalar>
__global__ void multilayer_mtj_eb_field_kernel(
    const Scalar * __restrict__ mx,
    const Scalar * __restrict__ my,
    const Scalar * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    const uint32_t * __restrict__ target_cells,
    const uint32_t * __restrict__ row_offsets,
    const double * __restrict__ areas,
    const double * __restrict__ jebs,
    const double * __restrict__ krots,
    const double * __restrict__ dir_x,
    const double * __restrict__ dir_y,
    const double * __restrict__ dir_z,
    uint64_t row_count,
    double inv_mu0_ms_vol,
    const double * __restrict__ ms_field,
    double inv_mu0_vol,
    Scalar * __restrict__ h_mtj_x,
    Scalar * __restrict__ h_mtj_y,
    Scalar * __restrict__ h_mtj_z)
{
    const uint64_t r = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (r >= row_count) return;
    const uint32_t ci = target_cells[r];
    if (active_mask && active_mask[ci] == 0) return;

    double cell_inv_mu0_ms_vol = inv_mu0_ms_vol;
    if (sizeof(Scalar) == sizeof(double) && ms_field != nullptr) {
        const double ms_i = ms_field[ci];
        if (!(ms_i > 0.0)) return;
        cell_inv_mu0_ms_vol = inv_mu0_vol / ms_i;
    }

    const double m0 = static_cast<double>(mx[ci]);
    const double m1 = static_cast<double>(my[ci]);
    const double m2 = static_cast<double>(mz[ci]);
    double acc_x = 0.0;
    double acc_y = 0.0;
    double acc_z = 0.0;

    const uint32_t begin = row_offsets[r];
    const uint32_t end = row_offsets[r + 1];
    for (uint32_t e = begin; e < end; ++e) {
        const double px = dir_x[e];
        const double py = dir_y[e];
        const double pz = dir_z[e];
        const double mp = m0 * px + m1 * py + m2 * pz;
        const double scale = areas[e] * (jebs[e] + 2.0 * krots[e] * mp) * cell_inv_mu0_ms_vol;
        acc_x += scale * px;
        acc_y += scale * py;
        acc_z += scale * pz;
    }

    h_mtj_x[ci] = static_cast<Scalar>(static_cast<double>(h_mtj_x[ci]) + acc_x);
    h_mtj_y[ci] = static_cast<Scalar>(static_cast<double>(h_mtj_y[ci]) + acc_y);
    h_mtj_z[ci] = static_cast<Scalar>(static_cast<double>(h_mtj_z[ci]) + acc_z);
}

template <typename Scalar>
__global__ void multilayer_mtj_eb_energy_partials_kernel(
    const Scalar * __restrict__ mx,
    const Scalar * __restrict__ my,
    const Scalar * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    const uint32_t * __restrict__ target_cells,
    const double * __restrict__ face_areas,
    uint64_t face_count,
    double j_eb,
    double k_rot,
    double px,
    double py,
    double pz,
    double * __restrict__ partials)
{
    __shared__ double shared[MTJ_BLOCK_SIZE];
    double sum = 0.0;
    const uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;
    for (uint64_t f = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
         f < face_count;
         f += stride) {
        const uint32_t ci = target_cells[f];
        if (active_mask && active_mask[ci] == 0) {
            continue;
        }
        const double mp =
            static_cast<double>(mx[ci]) * px +
            static_cast<double>(my[ci]) * py +
            static_cast<double>(mz[ci]) * pz;
        sum += face_areas[f] * (-j_eb * mp - k_rot * mp * mp);
    }
    shared[threadIdx.x] = sum;
    __syncthreads();
    for (int s = MTJ_BLOCK_SIZE / 2; s > 0; s >>= 1) {
        if (threadIdx.x < s) {
            shared[threadIdx.x] += shared[threadIdx.x + s];
        }
        __syncthreads();
    }
    if (threadIdx.x == 0) {
        partials[blockIdx.x] = shared[0];
    }
}

__global__ void finish_mtj_layer_energy_add_kernel(
    const double * __restrict__ partials,
    uint64_t block_count,
    uint32_t target_layer,
    double * __restrict__ layer_energies)
{
    __shared__ double shared[MTJ_BLOCK_SIZE];
    double sum = 0.0;
    for (uint64_t i = threadIdx.x; i < block_count; i += MTJ_BLOCK_SIZE) {
        sum += partials[i];
    }
    shared[threadIdx.x] = sum;
    __syncthreads();
    for (int s = MTJ_BLOCK_SIZE / 2; s > 0; s >>= 1) {
        if (threadIdx.x < s) {
            shared[threadIdx.x] += shared[threadIdx.x + s];
        }
        __syncthreads();
    }
    if (threadIdx.x == 0) {
        layer_energies[target_layer] += shared[0];
    }
}

} // namespace

template <typename Scalar>
bool launch_multilayer_mtj_eb_field_on_stream(Context &ctx, cudaStream_t stream) {
    for (const DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        if (layer.mtj_eb_row_count == 0) {
            continue;
        }
        const uint64_t blocks = (layer.mtj_eb_row_count + MTJ_BLOCK_SIZE - 1) / MTJ_BLOCK_SIZE;
        if (blocks > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
            ctx.last_error = "launch_multilayer_mtj_eb_field: CUDA grid exceeds int range";
            return false;
        }
        const double vol = layer.native_grid.dx * layer.native_grid.dy * layer.native_grid.dz;
        const double inv_mu0_vol = 1.0 / (MTJ_MU0 * vol);
        const double inv_mu0_ms_vol =
            layer.material.saturation_magnetisation > 0.0
                ? (inv_mu0_vol / layer.material.saturation_magnetisation)
                : 0.0;
        multilayer_mtj_eb_field_kernel<Scalar>
            <<<static_cast<int>(blocks), MTJ_BLOCK_SIZE, 0, stream>>>(
                static_cast<const Scalar *>(layer.m.x),
                static_cast<const Scalar *>(layer.m.y),
                static_cast<const Scalar *>(layer.m.z),
                layer.active_mask,
                layer.mtj_eb_target_cells,
                layer.mtj_eb_row_offsets,
                layer.mtj_eb_areas,
                layer.mtj_eb_jeb,
                layer.mtj_eb_krot,
                layer.mtj_eb_dir_x,
                layer.mtj_eb_dir_y,
                layer.mtj_eb_dir_z,
                layer.mtj_eb_row_count,
                inv_mu0_ms_vol,
                sizeof(Scalar) == sizeof(double) ? layer.ms_field : nullptr,
                inv_mu0_vol,
                static_cast<Scalar *>(layer.h_mtj.x),
                static_cast<Scalar *>(layer.h_mtj.y),
                static_cast<Scalar *>(layer.h_mtj.z));
    }
    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "launch_multilayer_mtj_eb_field_on_stream", err);
        return false;
    }
    return true;
}

template <typename Scalar>
bool launch_multilayer_mtj_eb_energy_on_stream(Context &ctx, cudaStream_t stream) {
    for (const DeviceMultilayerMtjEbInterface &eb : ctx.mtj_eb_interfaces) {
        if (eb.face_count == 0 || (eb.j_eb == 0.0 && eb.k_rot == 0.0)) {
            continue;
        }
        const uint64_t blocks = std::min<uint64_t>(
            MTJ_MAX_BLOCKS,
            std::max<uint64_t>(1, (eb.face_count + MTJ_BLOCK_SIZE - 1) / MTJ_BLOCK_SIZE));
        const DeviceMultilayerLayer &layer = ctx.multilayer_layers[eb.target_layer_index];
        multilayer_mtj_eb_energy_partials_kernel<Scalar>
            <<<static_cast<unsigned>(blocks), MTJ_BLOCK_SIZE, 0, stream>>>(
                static_cast<const Scalar *>(layer.m.x),
                static_cast<const Scalar *>(layer.m.y),
                static_cast<const Scalar *>(layer.m.z),
                layer.active_mask,
                eb.target_cells,
                eb.face_areas,
                eb.face_count,
                eb.j_eb,
                eb.k_rot,
                eb.dir[0],
                eb.dir[1],
                eb.dir[2],
                ctx.mtj_energy_partials);
        finish_mtj_layer_energy_add_kernel<<<1, MTJ_BLOCK_SIZE, 0, stream>>>(
            ctx.mtj_energy_partials,
            blocks,
            eb.target_layer_index,
            ctx.mtj_layer_e_ex);
    }
    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "launch_multilayer_mtj_eb_energy_on_stream", err);
        return false;
    }
    return true;
}

template bool launch_multilayer_mtj_eb_field_on_stream<double>(Context &, cudaStream_t);
template bool launch_multilayer_mtj_eb_field_on_stream<float>(Context &, cudaStream_t);
template bool launch_multilayer_mtj_eb_energy_on_stream<double>(Context &, cudaStream_t);
template bool launch_multilayer_mtj_eb_energy_on_stream<float>(Context &, cudaStream_t);

} // namespace fdm
} // namespace fullmag
