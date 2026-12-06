/*
 * GPU CUDA MTJ exchange bias (J_eb, K_rot) kernels implementation.
 *
 * Uses deterministic node-to-facet CSR gather (zero atomicAdd), 6-point
 * degree-4 Dunavant triangle quadrature, and cancellation-free factored
 * Armijo difference reductions.
 */

#include "gpu/cuda/interactions/mtj/exchange_bias_kernels.hpp"
#include "gpu/cuda/interactions/mtj/interlayer_exchange_kernels.hpp"

#include <cub/cub.cuh>

#include <cmath>

namespace fullmag::fem {

namespace {

constexpr int kBlockSize = 256;

__device__ __forceinline__ void dunavant6_bary(int q, double &l0, double &l1, double &l2, double &w)
{
    constexpr double a1 = 0.8168475729804585;
    constexpr double b1 = 0.5 * (1.0 - a1);
    constexpr double w1 = 0.10995174365532187;
    constexpr double a2 = 0.10810301816807023;
    constexpr double b2 = 0.5 * (1.0 - a2);
    constexpr double w2 = (1.0 / 3.0) - w1;
    if (q == 0) {
        l0 = a1; l1 = b1; l2 = b1; w = w1;
    } else if (q == 1) {
        l0 = b1; l1 = a1; l2 = b1; w = w1;
    } else if (q == 2) {
        l0 = b1; l1 = b1; l2 = a1; w = w1;
    } else if (q == 3) {
        l0 = a2; l1 = b2; l2 = b2; w = w2;
    } else if (q == 4) {
        l0 = b2; l1 = a2; l2 = b2; w = w2;
    } else {
        l0 = b2; l1 = b2; l2 = a2; w = w2;
    }
}

bool cuda_ok(cudaError_t rc, const char *operation, std::string &error)
{
    if (rc == cudaSuccess) {
        return true;
    }
    error = std::string(operation) + " failed: " + cudaGetErrorString(rc);
    return false;
}

__global__ void eb_field_csr_gather_kernel(
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ ms_weighted_node_volumes,
    const uint32_t *__restrict__ node_offsets,
    const uint32_t *__restrict__ entry_facet,
    const uint8_t *__restrict__ entry_corner,
    const uint32_t *__restrict__ n0,
    const uint32_t *__restrict__ n1,
    const uint32_t *__restrict__ n2,
    const double *__restrict__ ux_arr,
    const double *__restrict__ uy_arr,
    const double *__restrict__ uz_arr,
    const double *__restrict__ jeb_arr,
    const double *__restrict__ krot_arr,
    const double *__restrict__ area_arr,
    double *__restrict__ h_eb_x,
    double *__restrict__ h_eb_y,
    double *__restrict__ h_eb_z,
    int N)
{
    constexpr double kMu0Local = 1.2566370614359172953850573533118e-6;
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= N) {
        return;
    }

    const uint32_t begin = node_offsets[i];
    const uint32_t end = node_offsets[i + 1];
    const double w_ms = ms_weighted_node_volumes[i];
    if (begin >= end || w_ms <= 0.0) {
        h_eb_x[i] = 0.0;
        h_eb_y[i] = 0.0;
        h_eb_z[i] = 0.0;
        return;
    }

    double res_x = 0.0;
    double res_y = 0.0;
    double res_z = 0.0;

    for (uint32_t idx = begin; idx < end; ++idx) {
        const uint32_t f = entry_facet[idx];
        const uint32_t corner = static_cast<uint32_t>(entry_corner[idx]);
        const uint32_t a0 = n0[f], a1 = n1[f], a2 = n2[f];
        const double ux = ux_arr[f], uy = uy_arr[f], uz = uz_arr[f];
        const double jeb = jeb_arr[f];
        const double krot = krot_arr[f];
        const double area = area_arr[f];

        for (int q = 0; q < 6; ++q) {
            double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
            dunavant6_bary(q, l0, l1, l2, wt);
            const double wq = area * wt;

            const double mqx = l0 * mx[a0] + l1 * mx[a1] + l2 * mx[a2];
            const double mqy = l0 * my[a0] + l1 * my[a1] + l2 * my[a2];
            const double mqz = l0 * mz[a0] + l1 * mz[a1] + l2 * mz[a2];
            const double s = mqx * ux + mqy * uy + mqz * uz;

            const double lam_c = (corner == 0u) ? l0 : ((corner == 1u) ? l1 : l2);
            const double scale = wq * (jeb + 2.0 * krot * s) * lam_c;
            res_x += scale * ux;
            res_y += scale * uy;
            res_z += scale * uz;
        }
    }

    const double inv_denom = 1.0 / (kMu0Local * w_ms);
    h_eb_x[i] = res_x * inv_denom;
    h_eb_y[i] = res_y * inv_denom;
    h_eb_z[i] = res_z * inv_denom;
}

__global__ void eb_energy_blocks_kernel(
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const uint32_t *__restrict__ n0,
    const uint32_t *__restrict__ n1,
    const uint32_t *__restrict__ n2,
    const double *__restrict__ ux_arr,
    const double *__restrict__ uy_arr,
    const double *__restrict__ uz_arr,
    const double *__restrict__ jeb_arr,
    const double *__restrict__ krot_arr,
    const double *__restrict__ area_arr,
    double *__restrict__ block_sums,
    int facet_count)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;

    const int f = blockIdx.x * blockDim.x + threadIdx.x;
    double local = 0.0;
    if (f < facet_count) {
        const uint32_t a0 = n0[f], a1 = n1[f], a2 = n2[f];
        const double ux = ux_arr[f], uy = uy_arr[f], uz = uz_arr[f];
        const double jeb = jeb_arr[f];
        const double krot = krot_arr[f];
        const double area = area_arr[f];

        for (int q = 0; q < 6; ++q) {
            double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
            dunavant6_bary(q, l0, l1, l2, wt);
            const double wq = area * wt;
            const double mqx = l0 * mx[a0] + l1 * mx[a1] + l2 * mx[a2];
            const double mqy = l0 * my[a0] + l1 * my[a1] + l2 * my[a2];
            const double mqz = l0 * mz[a0] + l1 * mz[a1] + l2 * mz[a2];
            const double s = mqx * ux + mqy * uy + mqz * uz;
            local -= wq * (jeb * s + krot * s * s);
        }
    }
    const double bsum = BlockReduce(temp_storage).Sum(local);
    if (threadIdx.x == 0) {
        block_sums[blockIdx.x] = bsum;
    }
}

__global__ void eb_direct_diff_blocks_kernel(
    const double *__restrict__ base_mx,
    const double *__restrict__ base_my,
    const double *__restrict__ base_mz,
    const double *__restrict__ trial_mx,
    const double *__restrict__ trial_my,
    const double *__restrict__ trial_mz,
    const uint32_t *__restrict__ n0,
    const uint32_t *__restrict__ n1,
    const uint32_t *__restrict__ n2,
    const double *__restrict__ ux_arr,
    const double *__restrict__ uy_arr,
    const double *__restrict__ uz_arr,
    const double *__restrict__ jeb_arr,
    const double *__restrict__ krot_arr,
    const double *__restrict__ area_arr,
    double *__restrict__ block_deltas,
    double *__restrict__ block_abs,
    int facet_count)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_delta;
    __shared__ typename BlockReduce::TempStorage temp_abs;

    const int f = blockIdx.x * blockDim.x + threadIdx.x;
    double local_delta = 0.0;
    double local_abs = 0.0;
    if (f < facet_count) {
        const uint32_t a0 = n0[f], a1 = n1[f], a2 = n2[f];
        const double ux = ux_arr[f], uy = uy_arr[f], uz = uz_arr[f];
        const double jeb = jeb_arr[f];
        const double krot = krot_arr[f];
        const double area = area_arr[f];

        for (int q = 0; q < 6; ++q) {
            double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
            dunavant6_bary(q, l0, l1, l2, wt);
            const double wq = area * wt;

            const double mbx = l0 * base_mx[a0] + l1 * base_mx[a1] + l2 * base_mx[a2];
            const double mby = l0 * base_my[a0] + l1 * base_my[a1] + l2 * base_my[a2];
            const double mbz = l0 * base_mz[a0] + l1 * base_mz[a1] + l2 * base_mz[a2];

            const double mtx = l0 * trial_mx[a0] + l1 * trial_mx[a1] + l2 * trial_mx[a2];
            const double mty = l0 * trial_my[a0] + l1 * trial_my[a1] + l2 * trial_my[a2];
            const double mtz = l0 * trial_mz[a0] + l1 * trial_mz[a1] + l2 * trial_mz[a2];

            const double dmx = l0 * (trial_mx[a0] - base_mx[a0]) + l1 * (trial_mx[a1] - base_mx[a1]) + l2 * (trial_mx[a2] - base_mx[a2]);
            const double dmy = l0 * (trial_my[a0] - base_my[a0]) + l1 * (trial_my[a1] - base_my[a1]) + l2 * (trial_my[a2] - base_my[a2]);
            const double dmz = l0 * (trial_mz[a0] - base_mz[a0]) + l1 * (trial_mz[a1] - base_mz[a1]) + l2 * (trial_mz[a2] - base_mz[a2]);

            const double sb = mbx * ux + mby * uy + mbz * uz;
            const double st = mtx * ux + mty * uy + mtz * uz;
            const double ds = dmx * ux + dmy * uy + dmz * uz;
            const double term = -wq * (jeb + krot * (st + sb)) * ds;
            local_delta += term;
            local_abs += fabs(term);
        }
    }
    const double bdelta = BlockReduce(temp_delta).Sum(local_delta);
    const double babs = BlockReduce(temp_abs).Sum(local_abs);
    if (threadIdx.x == 0) {
        block_deltas[blockIdx.x] = bdelta;
        block_abs[blockIdx.x] = babs;
    }
}

} // namespace

void fullmag_cuda_mtj_eb_field_kernel_launch(
    const double *mx,
    const double *my,
    const double *mz,
    const double *ms_weighted_node_volumes,
    const uint32_t *node_offsets,
    const uint32_t *entry_facet,
    const uint8_t *entry_corner,
    const uint32_t *n0,
    const uint32_t *n1,
    const uint32_t *n2,
    const double *ux,
    const double *uy,
    const double *uz,
    const double *jeb,
    const double *krot,
    const double *area,
    double *h_eb_x,
    double *h_eb_y,
    double *h_eb_z,
    int N,
    cudaStream_t stream)
{
    if (N <= 0) {
        return;
    }
    const int blocks = (N + kBlockSize - 1) / kBlockSize;
    eb_field_csr_gather_kernel<<<blocks, kBlockSize, 0, stream>>>(
        mx, my, mz, ms_weighted_node_volumes,
        node_offsets, entry_facet, entry_corner,
        n0, n1, n2, ux, uy, uz, jeb, krot, area,
        h_eb_x, h_eb_y, h_eb_z, N);
}

bool fullmag_cuda_mtj_eb_energy_and_max_reduce(
    const double *mx,
    const double *my,
    const double *mz,
    const double *h_eb_x,
    const double *h_eb_y,
    const double *h_eb_z,
    const uint32_t *n0,
    const uint32_t *n1,
    const uint32_t *n2,
    const double *ux,
    const double *uy,
    const double *uz,
    const double *jeb,
    const double *krot,
    const double *area,
    double *d_partials,
    size_t partials_capacity,
    double *d_out_energy,
    double *d_out_max_h,
    int facet_count,
    int node_count,
    cudaStream_t stream,
    std::string &reason)
{
    const int blocks = (facet_count + kBlockSize - 1) / kBlockSize;
    if (facet_count > 0) {
        if (static_cast<size_t>(blocks) > partials_capacity) {
            reason = "GPU MTJ exchange-bias reduction workspace too small";
            return false;
        }
        eb_energy_blocks_kernel<<<blocks, kBlockSize, 0, stream>>>(
            mx, my, mz, n0, n1, n2, ux, uy, uz, jeb, krot, area,
            d_partials, facet_count);
        if (!cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ exchange-bias energy kernel", reason)) {
            return false;
        }
    }
    if (!gpu_mtj_reduce_sum_two_stage(
            d_partials, blocks, d_out_energy, false, stream, reason)) {
        return false;
    }
    if (d_out_max_h != nullptr) {
        if (!gpu_mtj_reduce_max_field_magnitude(
                h_eb_x, h_eb_y, h_eb_z, d_partials, d_out_max_h,
                node_count, stream, reason)) {
            return false;
        }
    }
    return true;
}

bool fullmag_cuda_mtj_eb_direct_diff_reduce(
    const double *base_mx,
    const double *base_my,
    const double *base_mz,
    const double *trial_mx,
    const double *trial_my,
    const double *trial_mz,
    const uint32_t *n0,
    const uint32_t *n1,
    const uint32_t *n2,
    const double *ux,
    const double *uy,
    const double *uz,
    const double *jeb,
    const double *krot,
    const double *area,
    double *d_partials,
    size_t partials_capacity,
    double *d_out_delta,
    double *d_out_abs,
    int facet_count,
    cudaStream_t stream,
    std::string &reason)
{
    if (facet_count <= 0) {
        return true;
    }
    const int blocks = (facet_count + kBlockSize - 1) / kBlockSize;
    const size_t half_cap = partials_capacity / 2u;
    if (static_cast<size_t>(blocks) > half_cap) {
        reason = "GPU MTJ exchange-bias direct-diff workspace too small";
        return false;
    }
    double *d_abs_partials = d_partials + half_cap;
    eb_direct_diff_blocks_kernel<<<blocks, kBlockSize, 0, stream>>>(
        base_mx, base_my, base_mz,
        trial_mx, trial_my, trial_mz,
        n0, n1, n2, ux, uy, uz, jeb, krot, area,
        d_partials, d_abs_partials, facet_count);
    if (!cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ exchange-bias direct-diff kernel", reason)) {
        return false;
    }
    return gpu_mtj_reduce_sum_two_stage(
               d_partials, blocks, d_out_delta, true, stream, reason) &&
           gpu_mtj_reduce_sum_two_stage(
               d_abs_partials, blocks, d_out_abs, true, stream, reason);
}

} // namespace fullmag::fem
