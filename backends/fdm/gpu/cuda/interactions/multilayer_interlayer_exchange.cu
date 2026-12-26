/*
 * multilayer_interlayer_exchange.cu - Deterministic CUDA multilayer MTJ
 * interface field assembly (IEC CSR + orchestrator) and exact IEC energy reductions.
 */

#include "context.hpp"
#include "kernels.hpp"

#include <cuda_runtime.h>
#include <algorithm>
#include <limits>
#include <string>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

template <typename Scalar>
bool launch_multilayer_mtj_eb_field_on_stream(Context &ctx, cudaStream_t stream);
template <typename Scalar>
bool launch_multilayer_mtj_ipma_field_on_stream(Context &ctx, cudaStream_t stream);
template <typename Scalar>
bool launch_multilayer_mtj_eb_energy_on_stream(Context &ctx, cudaStream_t stream);
template <typename Scalar>
bool launch_multilayer_mtj_ipma_energy_on_stream(Context &ctx, cudaStream_t stream);

namespace {

constexpr int MTJ_BLOCK_SIZE = 256;
constexpr uint64_t MTJ_MAX_BLOCKS = 1024;
constexpr double MTJ_MU0 = 4.0 * 3.141592653589793238462643383279502884 * 1.0e-7;

template <typename Scalar>
__global__ void multilayer_mtj_iec_field_kernel(
    const void *const *mx_ptrs,
    const void *const *my_ptrs,
    const void *const *mz_ptrs,
    const uint8_t *const *active_mask_ptrs,
    const Scalar * __restrict__ mx_target,
    const Scalar * __restrict__ my_target,
    const Scalar * __restrict__ mz_target,
    const uint8_t * __restrict__ active_mask_target,
    const uint32_t * __restrict__ target_cells,
    const uint32_t * __restrict__ row_offsets,
    const uint32_t * __restrict__ partner_layers,
    const uint32_t * __restrict__ partner_cells,
    const double * __restrict__ areas,
    const double * __restrict__ j1s,
    const double * __restrict__ j2s,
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
    if (active_mask_target && active_mask_target[ci] == 0) return;

    double cell_inv_mu0_ms_vol = inv_mu0_ms_vol;
    // The per-cell material buffer is uploaded as f64 for either spin storage type.
    if (ms_field != nullptr) {
        const double ms_i = ms_field[ci];
        if (!(ms_i > 0.0)) return;
        cell_inv_mu0_ms_vol = inv_mu0_vol / ms_i;
    }

    const double m0 = static_cast<double>(mx_target[ci]);
    const double m1 = static_cast<double>(my_target[ci]);
    const double m2 = static_cast<double>(mz_target[ci]);
    double acc_x = 0.0;
    double acc_y = 0.0;
    double acc_z = 0.0;

    const uint32_t begin = row_offsets[r];
    const uint32_t end = row_offsets[r + 1];
    for (uint32_t e = begin; e < end; ++e) {
        const uint32_t pl = partner_layers[e];
        const uint32_t pc = partner_cells[e];
        const uint8_t *pmask = active_mask_ptrs[pl];
        if (pmask && pmask[pc] == 0) continue;
        const Scalar *pmx = static_cast<const Scalar *>(mx_ptrs[pl]);
        const Scalar *pmy = static_cast<const Scalar *>(my_ptrs[pl]);
        const Scalar *pmz = static_cast<const Scalar *>(mz_ptrs[pl]);
        const double p0 = static_cast<double>(pmx[pc]);
        const double p1 = static_cast<double>(pmy[pc]);
        const double p2 = static_cast<double>(pmz[pc]);
        // Preserve the host evaluation order even when J1 and 2 J2 c cancel.
        const double m_dot = __fma_rn(m2, p2, __fma_rn(m1, p1, m0 * p0));
        const double derivative = __fma_rn(2.0 * j2s[e], m_dot, j1s[e]);
        const double scale = areas[e] * derivative * cell_inv_mu0_ms_vol;
        acc_x += scale * p0;
        acc_y += scale * p1;
        acc_z += scale * p2;
    }

    h_mtj_x[ci] = static_cast<Scalar>(static_cast<double>(h_mtj_x[ci]) + acc_x);
    h_mtj_y[ci] = static_cast<Scalar>(static_cast<double>(h_mtj_y[ci]) + acc_y);
    h_mtj_z[ci] = static_cast<Scalar>(static_cast<double>(h_mtj_z[ci]) + acc_z);
}

template <typename Scalar>
__global__ void multilayer_mtj_iec_energy_partials_kernel(
    const Scalar * __restrict__ ml_x,
    const Scalar * __restrict__ ml_y,
    const Scalar * __restrict__ ml_z,
    const uint8_t * __restrict__ mask_l,
    const Scalar * __restrict__ mu_x,
    const Scalar * __restrict__ mu_y,
    const Scalar * __restrict__ mu_z,
    const uint8_t * __restrict__ mask_u,
    const uint32_t * __restrict__ lower_cells,
    const uint32_t * __restrict__ upper_cells,
    const double * __restrict__ face_areas,
    uint64_t pair_count,
    double scalar_j1,
    double scalar_j2,
    const double * __restrict__ pair_j1,
    const double * __restrict__ pair_j2,
    double * __restrict__ partials)
{
    __shared__ double shared[MTJ_BLOCK_SIZE];
    double sum = 0.0;
    const uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;
    for (uint64_t p = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
         p < pair_count;
         p += stride) {
        const uint32_t cl = lower_cells[p];
        const uint32_t cu = upper_cells[p];
        if ((mask_l && mask_l[cl] == 0) || (mask_u && mask_u[cu] == 0)) {
            continue;
        }
        const double m_dot = __fma_rn(
            ml_z[cl], mu_z[cu],
            __fma_rn(ml_y[cl], mu_y[cu],
                     static_cast<double>(ml_x[cl]) * static_cast<double>(mu_x[cu])));
        const double j1 = pair_j1 ? pair_j1[p] : scalar_j1;
        const double j2 = pair_j2 ? pair_j2[p] : scalar_j2;
        sum += -face_areas[p] * (j1 * m_dot + j2 * m_dot * m_dot);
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

__global__ void finish_mtj_iec_energy_kernel(
    const double * __restrict__ partials,
    uint64_t block_count,
    uint32_t lower_layer,
    uint32_t upper_layer,
    double * __restrict__ layer_e_ex)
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
        const double half = 0.5 * shared[0];
        layer_e_ex[lower_layer] += half;
        layer_e_ex[upper_layer] += half;
    }
}

template <typename Scalar>
bool launch_multilayer_mtj_field_impl(Context &ctx, const char *operation) {
    if (!ctx.has_multilayer_mtj) {
        return true;
    }
    if (!ctx.has_multilayer_plan_v2) {
        ctx.last_error = std::string(operation) + " requires a staged v2 multilayer plan";
        return false;
    }
    if (!context_begin_compute_stream_work(ctx, operation)) {
        return false;
    }

    cudaStream_t stream = context_compute_stream(ctx);
    const size_t scalar_bytes = sizeof(Scalar);
    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        if (layer.h_mtj.x == nullptr || layer.h_mtj.y == nullptr || layer.h_mtj.z == nullptr) {
            ctx.last_error = std::string(operation) + ": missing allocated layer h_mtj buffer";
            context_end_compute_stream_work(ctx, operation);
            return false;
        }
        const size_t bytes = static_cast<size_t>(layer.cell_count) * scalar_bytes;
        if (cudaMemsetAsync(layer.h_mtj.x, 0, bytes, stream) != cudaSuccess ||
            cudaMemsetAsync(layer.h_mtj.y, 0, bytes, stream) != cudaSuccess ||
            cudaMemsetAsync(layer.h_mtj.z, 0, bytes, stream) != cudaSuccess) {
            set_cuda_error(ctx, operation, cudaGetLastError());
            context_end_compute_stream_work(ctx, operation);
            return false;
        }

        if (layer.mtj_iec_row_count > 0) {
            const uint64_t blocks = (layer.mtj_iec_row_count + MTJ_BLOCK_SIZE - 1) / MTJ_BLOCK_SIZE;
            if (blocks > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
                ctx.last_error = std::string(operation) + ": IEC grid dimension exceeds int range";
                context_end_compute_stream_work(ctx, operation);
                return false;
            }
            const double vol = layer.native_grid.dx * layer.native_grid.dy * layer.native_grid.dz;
            const double inv_mu0_vol = 1.0 / (MTJ_MU0 * vol);
            const double inv_mu0_ms_vol =
                layer.material.saturation_magnetisation > 0.0
                    ? (inv_mu0_vol / layer.material.saturation_magnetisation)
                    : 0.0;
            multilayer_mtj_iec_field_kernel<Scalar>
                <<<static_cast<int>(blocks), MTJ_BLOCK_SIZE, 0, stream>>>(
                    ctx.mtj_layer_mx,
                    ctx.mtj_layer_my,
                    ctx.mtj_layer_mz,
                    ctx.mtj_layer_active_mask,
                    static_cast<const Scalar *>(layer.m.x),
                    static_cast<const Scalar *>(layer.m.y),
                    static_cast<const Scalar *>(layer.m.z),
                    layer.active_mask,
                    layer.mtj_iec_target_cells,
                    layer.mtj_iec_row_offsets,
                    layer.mtj_iec_partner_layers,
                    layer.mtj_iec_partner_cells,
                    layer.mtj_iec_areas,
                    layer.mtj_iec_j1,
                    layer.mtj_iec_j2,
                    layer.mtj_iec_row_count,
                    inv_mu0_ms_vol,
                    layer.ms_field,
                    inv_mu0_vol,
                    static_cast<Scalar *>(layer.h_mtj.x),
                    static_cast<Scalar *>(layer.h_mtj.y),
                    static_cast<Scalar *>(layer.h_mtj.z));
        }
    }

    if (!launch_multilayer_mtj_eb_field_on_stream<Scalar>(ctx, stream)) {
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    if (!launch_multilayer_mtj_ipma_field_on_stream<Scalar>(ctx, stream)) {
        context_end_compute_stream_work(ctx, operation);
        return false;
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, operation, err);
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    if (!context_end_compute_stream_work(ctx, operation)) {
        return false;
    }
    fullmag_fdm_note_operator_device_execution(
        ctx, FULLMAG_FDM_OPERATOR_MULTILAYER_INTERACTIONS);
    return true;
}

template <typename Scalar>
bool launch_multilayer_mtj_energy_impl(Context &ctx, const char *operation) {
    if (!ctx.has_multilayer_mtj) {
        return true;
    }
    if (!ctx.has_multilayer_plan_v2 || ctx.multilayer_layers.empty()) {
        ctx.last_error = std::string(operation) + " requires a staged v2 multilayer plan";
        return false;
    }
    if (!context_begin_compute_stream_work(ctx, operation)) {
        return false;
    }

    cudaStream_t stream = context_compute_stream(ctx);
    const size_t layer_energy_bytes = ctx.multilayer_layers.size() * sizeof(double);
    if (cudaMemsetAsync(ctx.mtj_layer_e_ex, 0, layer_energy_bytes, stream) != cudaSuccess ||
        cudaMemsetAsync(ctx.mtj_layer_e_ani, 0, layer_energy_bytes, stream) != cudaSuccess) {
        set_cuda_error(ctx, operation, cudaGetLastError());
        context_end_compute_stream_work(ctx, operation);
        return false;
    }

    for (const DeviceMultilayerMtjIecInterface &iec : ctx.mtj_iec_interfaces) {
        if (iec.pair_count == 0 || (!iec.pair_j1 && iec.j1 == 0.0 && iec.j2 == 0.0)) {
            continue;
        }
        const uint64_t blocks = std::min<uint64_t>(
            MTJ_MAX_BLOCKS,
            std::max<uint64_t>(1, (iec.pair_count + MTJ_BLOCK_SIZE - 1) / MTJ_BLOCK_SIZE));
        const DeviceMultilayerLayer &ll = ctx.multilayer_layers[iec.lower_layer_index];
        const DeviceMultilayerLayer &ul = ctx.multilayer_layers[iec.upper_layer_index];
        multilayer_mtj_iec_energy_partials_kernel<Scalar>
            <<<static_cast<unsigned>(blocks), MTJ_BLOCK_SIZE, 0, stream>>>(
                static_cast<const Scalar *>(ll.m.x),
                static_cast<const Scalar *>(ll.m.y),
                static_cast<const Scalar *>(ll.m.z),
                ll.active_mask,
                static_cast<const Scalar *>(ul.m.x),
                static_cast<const Scalar *>(ul.m.y),
                static_cast<const Scalar *>(ul.m.z),
                ul.active_mask,
                iec.lower_cells,
                iec.upper_cells,
                iec.face_areas,
                iec.pair_count,
                iec.j1,
                iec.j2,
                iec.pair_j1,
                iec.pair_j2,
                ctx.mtj_energy_partials);
        finish_mtj_iec_energy_kernel<<<1, MTJ_BLOCK_SIZE, 0, stream>>>(
            ctx.mtj_energy_partials,
            blocks,
            iec.lower_layer_index,
            iec.upper_layer_index,
            ctx.mtj_layer_e_ex);
    }

    if (!launch_multilayer_mtj_eb_energy_on_stream<Scalar>(ctx, stream)) {
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    if (!launch_multilayer_mtj_ipma_energy_on_stream<Scalar>(ctx, stream)) {
        context_end_compute_stream_work(ctx, operation);
        return false;
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, operation, err);
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    if (!context_end_compute_stream_work(ctx, operation)) {
        return false;
    }
    fullmag_fdm_note_operator_device_execution(
        ctx, FULLMAG_FDM_OPERATOR_MULTILAYER_INTERACTIONS);
    return true;
}

} // namespace

bool launch_multilayer_mtj_field_fp64(Context &ctx) {
    return launch_multilayer_mtj_field_impl<double>(ctx, "launch_multilayer_mtj_field_fp64");
}

bool launch_multilayer_mtj_field_fp32(Context &ctx) {
    return launch_multilayer_mtj_field_impl<float>(ctx, "launch_multilayer_mtj_field_fp32");
}

bool launch_multilayer_mtj_energy_fp64(Context &ctx) {
    return launch_multilayer_mtj_energy_impl<double>(ctx, "launch_multilayer_mtj_energy_fp64");
}

bool launch_multilayer_mtj_energy_fp32(Context &ctx) {
    return launch_multilayer_mtj_energy_impl<float>(ctx, "launch_multilayer_mtj_energy_fp32");
}

} // namespace fdm
} // namespace fullmag
