/*
 * multilayer_interfacial_anisotropy.cu - Deterministic CUDA multilayer MTJ
 * interfacial PMA + live VCMA (xi * DeltaPhi / t_b) field and energy kernels.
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
__global__ void multilayer_mtj_ipma_field_kernel(
    const Scalar * __restrict__ mx,
    const Scalar * __restrict__ my,
    const Scalar * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    const uint32_t * __restrict__ target_cells,
    const uint32_t * __restrict__ row_offsets,
    const double * __restrict__ areas,
    const double * __restrict__ kss,
    const double * __restrict__ norm_x,
    const double * __restrict__ norm_y,
    const double * __restrict__ norm_z,
    const double * __restrict__ vcma_coeffs,
    const int32_t * __restrict__ vcma_barrier_idxs,
    const uint32_t * __restrict__ vcma_barrier_faces,
    const double *const * __restrict__ barrier_delta_phi_ptrs,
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
        const double nx = norm_x[e];
        const double ny = norm_y[e];
        const double nz = norm_z[e];
        const double mn = m0 * nx + m1 * ny + m2 * nz;
        double ks_eff = kss[e];
        if (vcma_coeffs != nullptr && vcma_barrier_idxs != nullptr &&
            vcma_barrier_faces != nullptr && barrier_delta_phi_ptrs != nullptr) {
            const int32_t bidx = vcma_barrier_idxs[e];
            if (bidx >= 0) {
                const double *dphi = barrier_delta_phi_ptrs[bidx];
                if (dphi != nullptr) {
                    ks_eff += vcma_coeffs[e] * dphi[vcma_barrier_faces[e]];
                }
            }
        }
        const double scale = 2.0 * areas[e] * ks_eff * mn * cell_inv_mu0_ms_vol;
        acc_x += scale * nx;
        acc_y += scale * ny;
        acc_z += scale * nz;
    }

    h_mtj_x[ci] = static_cast<Scalar>(static_cast<double>(h_mtj_x[ci]) + acc_x);
    h_mtj_y[ci] = static_cast<Scalar>(static_cast<double>(h_mtj_y[ci]) + acc_y);
    h_mtj_z[ci] = static_cast<Scalar>(static_cast<double>(h_mtj_z[ci]) + acc_z);
}

template <typename Scalar>
__global__ void multilayer_mtj_ipma_energy_partials_kernel(
    const Scalar * __restrict__ mx,
    const Scalar * __restrict__ my,
    const Scalar * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    const uint32_t * __restrict__ target_cells,
    const double * __restrict__ face_areas,
    uint64_t face_count,
    double k_s,
    double vcma_coeff,
    const uint32_t * __restrict__ vcma_barrier_face_map,
    const double * __restrict__ barrier_delta_phi,
    double nx,
    double ny,
    double nz,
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
        const double mn =
            static_cast<double>(mx[ci]) * nx +
            static_cast<double>(my[ci]) * ny +
            static_cast<double>(mz[ci]) * nz;
        double ks_eff = k_s;
        if (vcma_coeff != 0.0 && vcma_barrier_face_map != nullptr &&
            barrier_delta_phi != nullptr) {
            ks_eff += vcma_coeff * barrier_delta_phi[vcma_barrier_face_map[f]];
        }
        sum += -face_areas[f] * ks_eff * mn * mn;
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

__global__ void finish_mtj_ipma_energy_add_kernel(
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
bool launch_multilayer_mtj_ipma_field_on_stream(Context &ctx, cudaStream_t stream) {
    const double *const *barrier_dphi_table = context_mtj_barrier_delta_phi_table(ctx);
    for (const DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        if (layer.mtj_ipma_row_count == 0) {
            continue;
        }
        const uint64_t blocks = (layer.mtj_ipma_row_count + MTJ_BLOCK_SIZE - 1) / MTJ_BLOCK_SIZE;
        if (blocks > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
            ctx.last_error = "launch_multilayer_mtj_ipma_field: CUDA grid exceeds int range";
            return false;
        }
        const double vol = layer.native_grid.dx * layer.native_grid.dy * layer.native_grid.dz;
        const double inv_mu0_vol = 1.0 / (MTJ_MU0 * vol);
        const double inv_mu0_ms_vol =
            layer.material.saturation_magnetisation > 0.0
                ? (inv_mu0_vol / layer.material.saturation_magnetisation)
                : 0.0;
        multilayer_mtj_ipma_field_kernel<Scalar>
            <<<static_cast<int>(blocks), MTJ_BLOCK_SIZE, 0, stream>>>(
                static_cast<const Scalar *>(layer.m.x),
                static_cast<const Scalar *>(layer.m.y),
                static_cast<const Scalar *>(layer.m.z),
                layer.active_mask,
                layer.mtj_ipma_target_cells,
                layer.mtj_ipma_row_offsets,
                layer.mtj_ipma_areas,
                layer.mtj_ipma_ks,
                layer.mtj_ipma_norm_x,
                layer.mtj_ipma_norm_y,
                layer.mtj_ipma_norm_z,
                layer.mtj_ipma_vcma_coeff,
                layer.mtj_ipma_vcma_barrier_idx,
                layer.mtj_ipma_vcma_barrier_face,
                barrier_dphi_table,
                layer.mtj_ipma_row_count,
                inv_mu0_ms_vol,
                sizeof(Scalar) == sizeof(double) ? layer.ms_field : nullptr,
                inv_mu0_vol,
                static_cast<Scalar *>(layer.h_mtj.x),
                static_cast<Scalar *>(layer.h_mtj.y),
                static_cast<Scalar *>(layer.h_mtj.z));
    }
    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "launch_multilayer_mtj_ipma_field_on_stream", err);
        return false;
    }
    return true;
}

template <typename Scalar>
bool launch_multilayer_mtj_ipma_energy_on_stream(Context &ctx, cudaStream_t stream) {
    for (const DeviceMultilayerMtjIpmaInterface &ipma : ctx.mtj_ipma_interfaces) {
        const bool has_live_vcma =
            ipma.vcma_enabled && ipma.vcma_xi != 0.0 && ipma.barrier_thickness_m > 0.0 &&
            ipma.vcma_barrier_index >= 0 && ipma.vcma_barrier_face_map != nullptr;
        if (ipma.face_count == 0 || (ipma.k_s == 0.0 && !has_live_vcma)) {
            continue;
        }
        const double vcma_coeff = has_live_vcma ? (ipma.vcma_xi / ipma.barrier_thickness_m) : 0.0;
        const double *d_dphi = has_live_vcma
            ? context_mtj_barrier_delta_phi_ptr(ctx, static_cast<uint32_t>(ipma.vcma_barrier_index))
            : nullptr;
        const uint64_t blocks = std::min<uint64_t>(
            MTJ_MAX_BLOCKS,
            std::max<uint64_t>(1, (ipma.face_count + MTJ_BLOCK_SIZE - 1) / MTJ_BLOCK_SIZE));
        const DeviceMultilayerLayer &layer = ctx.multilayer_layers[ipma.target_layer_index];
        multilayer_mtj_ipma_energy_partials_kernel<Scalar>
            <<<static_cast<unsigned>(blocks), MTJ_BLOCK_SIZE, 0, stream>>>(
                static_cast<const Scalar *>(layer.m.x),
                static_cast<const Scalar *>(layer.m.y),
                static_cast<const Scalar *>(layer.m.z),
                layer.active_mask,
                ipma.target_cells,
                ipma.face_areas,
                ipma.face_count,
                ipma.k_s,
                vcma_coeff,
                has_live_vcma ? ipma.vcma_barrier_face_map : nullptr,
                d_dphi,
                ipma.normal[0],
                ipma.normal[1],
                ipma.normal[2],
                ctx.mtj_energy_partials);
        finish_mtj_ipma_energy_add_kernel<<<1, MTJ_BLOCK_SIZE, 0, stream>>>(
            ctx.mtj_energy_partials,
            blocks,
            ipma.target_layer_index,
            ctx.mtj_layer_e_ani);
    }
    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "launch_multilayer_mtj_ipma_energy_on_stream", err);
        return false;
    }
    return true;
}

template bool launch_multilayer_mtj_ipma_field_on_stream<double>(Context &, cudaStream_t);
template bool launch_multilayer_mtj_ipma_field_on_stream<float>(Context &, cudaStream_t);
template bool launch_multilayer_mtj_ipma_energy_on_stream<double>(Context &, cudaStream_t);
template bool launch_multilayer_mtj_ipma_energy_on_stream<float>(Context &, cudaStream_t);

} // namespace fdm
} // namespace fullmag
