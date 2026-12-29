/*
 * GPU CUDA MTJ interlayer exchange (RKKY J1/J2) and shared orchestration kernels.
 *
 * Implements zero-atomicAdd deterministic node-to-facet CSR gather kernels,
 * 6-point degree-4 Dunavant triangle quadrature energy reductions, cancellation-free
 * Armijo direct energy differences, and static setup-only GPU upload.
 */

#include "gpu/cuda/interactions/mtj/interlayer_exchange_kernels.hpp"
#include "gpu/cuda/interactions/mtj/exchange_bias_kernels.hpp"
#include "gpu/cuda/interactions/mtj/interfacial_anisotropy_kernels.hpp"

#include "context.hpp"
#include "fem_common.hpp"
#include "gpu/cuda/relaxation/relaxation_state.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"

#include <cub/cub.cuh>

#include <algorithm>
#include <cmath>
#include <cstring>
#include <limits>
#include <vector>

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

template <typename T>
void free_device_ptr(T *&ptr) noexcept
{
    if (ptr != nullptr) {
        cudaFree(ptr);
        ptr = nullptr;
    }
}

template <typename T>
bool alloc_and_upload_vec(
    const std::vector<T> &host_vec,
    T *&device_ptr,
    uint64_t &bytes_counter,
    const char *label,
    std::string &error)
{
    if (host_vec.empty()) {
        device_ptr = nullptr;
        return true;
    }
    const size_t bytes = host_vec.size() * sizeof(T);
    if (!cuda_ok(cudaMalloc(reinterpret_cast<void **>(&device_ptr), bytes), label, error)) {
        return false;
    }
    if (!cuda_ok(
            cudaMemcpy(device_ptr, host_vec.data(), bytes, cudaMemcpyHostToDevice),
            label,
            error)) {
        return false;
    }
    bytes_counter += static_cast<uint64_t>(bytes);
    return true;
}

bool alloc_zero_doubles(
    size_t count,
    double *&device_ptr,
    uint64_t &bytes_counter,
    const char *label,
    std::string &error)
{
    if (count == 0u) {
        device_ptr = nullptr;
        return true;
    }
    const size_t bytes = count * sizeof(double);
    if (!cuda_ok(cudaMalloc(reinterpret_cast<void **>(&device_ptr), bytes), label, error)) {
        return false;
    }
    if (!cuda_ok(cudaMemset(device_ptr, 0, bytes), label, error)) {
        return false;
    }
    bytes_counter += static_cast<uint64_t>(bytes);
    return true;
}

__global__ void set_zero_scalar_kernel(double *out)
{
    if (threadIdx.x == 0 && blockIdx.x == 0) {
        *out = 0.0;
    }
}

__global__ void reduce_sum_stage2_kernel(
    const double *__restrict__ partials,
    int count,
    double *__restrict__ out,
    bool accumulate_into_out)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;

    double thread_val = 0.0;
    for (int i = threadIdx.x; i < count; i += kBlockSize) {
        thread_val += partials[i];
    }
    const double total = BlockReduce(temp_storage).Sum(thread_val);
    if (threadIdx.x == 0) {
        if (accumulate_into_out) {
            *out += total;
        } else {
            *out = total;
        }
    }
}

__global__ void reduce_max_mag_stage1_kernel(
    const double *__restrict__ hx,
    const double *__restrict__ hy,
    const double *__restrict__ hz,
    double *__restrict__ block_max,
    int N)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;

    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    double val = 0.0;
    if (i < N) {
        const double x = hx[i];
        const double y = hy[i];
        const double z = hz[i];
        val = sqrt(x * x + y * y + z * z);
    }
    const double bmax = BlockReduce(temp_storage).Reduce(val, cub::Max());
    if (threadIdx.x == 0) {
        block_max[blockIdx.x] = bmax;
    }
}

__global__ void reduce_max_stage2_kernel(
    const double *__restrict__ partials,
    int count,
    double *__restrict__ out)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;

    double thread_val = 0.0;
    for (int i = threadIdx.x; i < count; i += kBlockSize) {
        thread_val = fmax(thread_val, partials[i]);
    }
    const double total_max = BlockReduce(temp_storage).Reduce(thread_val, cub::Max());
    if (threadIdx.x == 0) {
        *out = total_max;
    }
}

__global__ void iec_field_csr_gather_kernel(
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ ms_weighted_node_volumes,
    const uint32_t *__restrict__ node_offsets,
    const uint32_t *__restrict__ entry_pair,
    const uint8_t *__restrict__ entry_side_corner,
    const uint32_t *__restrict__ m0,
    const uint32_t *__restrict__ m1,
    const uint32_t *__restrict__ m2,
    const uint32_t *__restrict__ p0,
    const uint32_t *__restrict__ p1,
    const uint32_t *__restrict__ p2,
    const double *__restrict__ j1_arr,
    const double *__restrict__ j2_arr,
    const double *__restrict__ area_arr,
    double *__restrict__ h_iec_x,
    double *__restrict__ h_iec_y,
    double *__restrict__ h_iec_z,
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
        h_iec_x[i] = 0.0;
        h_iec_y[i] = 0.0;
        h_iec_z[i] = 0.0;
        return;
    }

    double res_x = 0.0;
    double res_y = 0.0;
    double res_z = 0.0;

    for (uint32_t idx = begin; idx < end; ++idx) {
        const uint32_t pair = entry_pair[idx];
        const uint8_t sc = entry_side_corner[idx];
        const uint32_t side = static_cast<uint32_t>(sc >> 2u);
        const uint32_t corner = static_cast<uint32_t>(sc & 3u);

        const uint32_t u0 = m0[pair], u1 = m1[pair], u2 = m2[pair];
        const uint32_t v0 = p0[pair], v1 = p1[pair], v2 = p2[pair];
        const double area = area_arr[pair];

        for (int q = 0; q < 6; ++q) {
            const size_t coefficient_index = static_cast<size_t>(pair) * 6u + static_cast<size_t>(q);
            const double j1 = j1_arr[coefficient_index];
            const double j2 = j2_arr[coefficient_index];
            double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
            dunavant6_bary(q, l0, l1, l2, wt);
            const double wq = area * wt;

            const double m1x = l0 * mx[u0] + l1 * mx[u1] + l2 * mx[u2];
            const double m1y = l0 * my[u0] + l1 * my[u1] + l2 * my[u2];
            const double m1z = l0 * mz[u0] + l1 * mz[u1] + l2 * mz[u2];

            const double m2x = l0 * mx[v0] + l1 * mx[v1] + l2 * mx[v2];
            const double m2y = l0 * my[v0] + l1 * my[v1] + l2 * my[v2];
            const double m2z = l0 * mz[v0] + l1 * mz[v1] + l2 * mz[v2];

            const double c_dot = m1x * m2x + m1y * m2y + m1z * m2z;
            const double lam_c = (corner == 0u) ? l0 : ((corner == 1u) ? l1 : l2);
            const double scale = wq * (j1 + 2.0 * j2 * c_dot) * lam_c;

            if (side == 0u) {
                res_x += scale * m2x;
                res_y += scale * m2y;
                res_z += scale * m2z;
            } else {
                res_x += scale * m1x;
                res_y += scale * m1y;
                res_z += scale * m1z;
            }
        }
    }

    const double inv_denom = 1.0 / (kMu0Local * w_ms);
    h_iec_x[i] = res_x * inv_denom;
    h_iec_y[i] = res_y * inv_denom;
    h_iec_z[i] = res_z * inv_denom;
}

__global__ void iec_energy_blocks_kernel(
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const uint32_t *__restrict__ m0,
    const uint32_t *__restrict__ m1,
    const uint32_t *__restrict__ m2,
    const uint32_t *__restrict__ p0,
    const uint32_t *__restrict__ p1,
    const uint32_t *__restrict__ p2,
    const double *__restrict__ j1_arr,
    const double *__restrict__ j2_arr,
    const double *__restrict__ area_arr,
    double *__restrict__ block_sums,
    int pair_count)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;

    const int pair = blockIdx.x * blockDim.x + threadIdx.x;
    double local = 0.0;
    if (pair < pair_count) {
        const uint32_t u0 = m0[pair], u1 = m1[pair], u2 = m2[pair];
        const uint32_t v0 = p0[pair], v1 = p1[pair], v2 = p2[pair];
        const double area = area_arr[pair];
        for (int q = 0; q < 6; ++q) {
            const size_t coefficient_index = static_cast<size_t>(pair) * 6u + static_cast<size_t>(q);
            const double j1 = j1_arr[coefficient_index];
            const double j2 = j2_arr[coefficient_index];
            double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
            dunavant6_bary(q, l0, l1, l2, wt);
            const double wq = area * wt;
            const double m1x = l0 * mx[u0] + l1 * mx[u1] + l2 * mx[u2];
            const double m1y = l0 * my[u0] + l1 * my[u1] + l2 * my[u2];
            const double m1z = l0 * mz[u0] + l1 * mz[u1] + l2 * mz[u2];
            const double m2x = l0 * mx[v0] + l1 * mx[v1] + l2 * mx[v2];
            const double m2y = l0 * my[v0] + l1 * my[v1] + l2 * my[v2];
            const double m2z = l0 * mz[v0] + l1 * mz[v1] + l2 * mz[v2];
            const double c_dot = m1x * m2x + m1y * m2y + m1z * m2z;
            local -= wq * (j1 * c_dot + j2 * c_dot * c_dot);
        }
    }
    const double bsum = BlockReduce(temp_storage).Sum(local);
    if (threadIdx.x == 0) {
        block_sums[blockIdx.x] = bsum;
    }
}

__global__ void iec_direct_diff_blocks_kernel(
    const double *__restrict__ base_mx,
    const double *__restrict__ base_my,
    const double *__restrict__ base_mz,
    const double *__restrict__ trial_mx,
    const double *__restrict__ trial_my,
    const double *__restrict__ trial_mz,
    const uint32_t *__restrict__ m0,
    const uint32_t *__restrict__ m1,
    const uint32_t *__restrict__ m2,
    const uint32_t *__restrict__ p0,
    const uint32_t *__restrict__ p1,
    const uint32_t *__restrict__ p2,
    const double *__restrict__ j1_arr,
    const double *__restrict__ j2_arr,
    const double *__restrict__ area_arr,
    double *__restrict__ block_deltas,
    double *__restrict__ block_abs,
    int pair_count)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_delta;
    __shared__ typename BlockReduce::TempStorage temp_abs;

    const int pair = blockIdx.x * blockDim.x + threadIdx.x;
    double local_delta = 0.0;
    double local_abs = 0.0;
    if (pair < pair_count) {
        const uint32_t u0 = m0[pair], u1 = m1[pair], u2 = m2[pair];
        const uint32_t v0 = p0[pair], v1 = p1[pair], v2 = p2[pair];
        const double area = area_arr[pair];

        for (int q = 0; q < 6; ++q) {
            const size_t coefficient_index = static_cast<size_t>(pair) * 6u + static_cast<size_t>(q);
            const double j1 = j1_arr[coefficient_index];
            const double j2 = j2_arr[coefficient_index];
            double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
            dunavant6_bary(q, l0, l1, l2, wt);
            const double wq = area * wt;

            const double m1bx = l0 * base_mx[u0] + l1 * base_mx[u1] + l2 * base_mx[u2];
            const double m1by = l0 * base_my[u0] + l1 * base_my[u1] + l2 * base_my[u2];
            const double m1bz = l0 * base_mz[u0] + l1 * base_mz[u1] + l2 * base_mz[u2];

            const double m2bx = l0 * base_mx[v0] + l1 * base_mx[v1] + l2 * base_mx[v2];
            const double m2by = l0 * base_my[v0] + l1 * base_my[v1] + l2 * base_my[v2];
            const double m2bz = l0 * base_mz[v0] + l1 * base_mz[v1] + l2 * base_mz[v2];

            const double m1tx = l0 * trial_mx[u0] + l1 * trial_mx[u1] + l2 * trial_mx[u2];
            const double m1ty = l0 * trial_my[u0] + l1 * trial_my[u1] + l2 * trial_my[u2];
            const double m1tz = l0 * trial_mz[u0] + l1 * trial_mz[u1] + l2 * trial_mz[u2];

            const double m2tx = l0 * trial_mx[v0] + l1 * trial_mx[v1] + l2 * trial_mx[v2];
            const double m2ty = l0 * trial_my[v0] + l1 * trial_my[v1] + l2 * trial_my[v2];
            const double m2tz = l0 * trial_mz[v0] + l1 * trial_mz[v1] + l2 * trial_mz[v2];

            const double dm1x = l0 * (trial_mx[u0] - base_mx[u0]) + l1 * (trial_mx[u1] - base_mx[u1]) + l2 * (trial_mx[u2] - base_mx[u2]);
            const double dm1y = l0 * (trial_my[u0] - base_my[u0]) + l1 * (trial_my[u1] - base_my[u1]) + l2 * (trial_my[u2] - base_my[u2]);
            const double dm1z = l0 * (trial_mz[u0] - base_mz[u0]) + l1 * (trial_mz[u1] - base_mz[u1]) + l2 * (trial_mz[u2] - base_mz[u2]);

            const double dm2x = l0 * (trial_mx[v0] - base_mx[v0]) + l1 * (trial_mx[v1] - base_mx[v1]) + l2 * (trial_mx[v2] - base_mx[v2]);
            const double dm2y = l0 * (trial_my[v0] - base_my[v0]) + l1 * (trial_my[v1] - base_my[v1]) + l2 * (trial_my[v2] - base_my[v2]);
            const double dm2z = l0 * (trial_mz[v0] - base_mz[v0]) + l1 * (trial_mz[v1] - base_mz[v1]) + l2 * (trial_mz[v2] - base_mz[v2]);

            const double c_base = m1bx * m2bx + m1by * m2by + m1bz * m2bz;
            const double c_trial = m1tx * m2tx + m1ty * m2ty + m1tz * m2tz;
            const double dc =
                (dm1x * m2tx + dm1y * m2ty + dm1z * m2tz) +
                (m1bx * dm2x + m1by * dm2y + m1bz * dm2z);
            const double term = -wq * (j1 + j2 * (c_trial + c_base)) * dc;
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

__global__ void mtj_accumulate_heff_inplace_kernel(
    const double *__restrict__ h_iec_x,
    const double *__restrict__ h_iec_y,
    const double *__restrict__ h_iec_z,
    const double *__restrict__ h_eb_x,
    const double *__restrict__ h_eb_y,
    const double *__restrict__ h_eb_z,
    const double *__restrict__ h_ipma_x,
    const double *__restrict__ h_ipma_y,
    const double *__restrict__ h_ipma_z,
    double *__restrict__ h_eff_x,
    double *__restrict__ h_eff_y,
    double *__restrict__ h_eff_z,
    bool has_iec,
    bool has_eb,
    bool has_ipma,
    int N)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= N) {
        return;
    }
    double hx = h_eff_x[i];
    double hy = h_eff_y[i];
    double hz = h_eff_z[i];
    if (has_iec) {
        hx += h_iec_x[i];
        hy += h_iec_y[i];
        hz += h_iec_z[i];
    }
    if (has_eb) {
        hx += h_eb_x[i];
        hy += h_eb_y[i];
        hz += h_eb_z[i];
    }
    if (has_ipma) {
        hx += h_ipma_x[i];
        hy += h_ipma_y[i];
        hz += h_ipma_z[i];
    }
    h_eff_x[i] = hx;
    h_eff_y[i] = hy;
    h_eff_z[i] = hz;
}

__global__ void finalize_mtj_variational_energy_kernel(
    double *__restrict__ mtj_scalars,
    bool iec_enabled,
    bool eb_enabled,
    bool ipma_variational_enabled,
    double *__restrict__ scalar_result_iec_slot,
    double *__restrict__ scalar_result_mtj_slot)
{
    if (threadIdx.x == 0 && blockIdx.x == 0) {
        const double e_iec = iec_enabled ? mtj_scalars[0] : 0.0;
        const double e_eb = eb_enabled ? mtj_scalars[1] : 0.0;
        const double e_ipma_var = ipma_variational_enabled ? mtj_scalars[2] : 0.0;
        const double e_var = e_iec + e_eb + e_ipma_var;
        mtj_scalars[3] = e_var;
        if (scalar_result_iec_slot != nullptr) {
            *scalar_result_iec_slot = e_iec;
        }
        if (scalar_result_mtj_slot != nullptr) {
            *scalar_result_mtj_slot = e_var;
        }
    }
}

__global__ void add_mtj_variational_to_output_kernel(
    const double *__restrict__ mtj_scalars,
    double *__restrict__ output)
{
    if (threadIdx.x == 0 && blockIdx.x == 0) {
        *output += mtj_scalars[3];
    }
}

const std::shared_ptr<MtjSharedGpuResources> &active_mtj_gpu_resources(const Context &ctx) noexcept
{
    if (ctx.interlayer_exchange.gpu != nullptr) {
        return ctx.interlayer_exchange.gpu;
    }
    if (ctx.exchange_bias.gpu != nullptr) {
        return ctx.exchange_bias.gpu;
    }
    return ctx.interfacial_anisotropy.gpu;
}

} // namespace

void MtjSharedGpuResources::release() noexcept
{
    free_device_ptr(d_ms_weighted_node_volumes);
    free_device_ptr(d_h_iec_x);
    free_device_ptr(d_h_iec_y);
    free_device_ptr(d_h_iec_z);
    free_device_ptr(d_h_eb_x);
    free_device_ptr(d_h_eb_y);
    free_device_ptr(d_h_eb_z);
    free_device_ptr(d_h_ipma_x);
    free_device_ptr(d_h_ipma_y);
    free_device_ptr(d_h_ipma_z);
    free_device_ptr(d_mtj_scalars);
    free_device_ptr(d_mtj_max_fields);
    free_device_ptr(d_mtj_scalars_backup);
    free_device_ptr(d_mtj_max_fields_backup);
    free_device_ptr(d_reduce_partials);
    reduce_capacity = 0;

    free_device_ptr(d_iec_m0);
    free_device_ptr(d_iec_m1);
    free_device_ptr(d_iec_m2);
    free_device_ptr(d_iec_p0);
    free_device_ptr(d_iec_p1);
    free_device_ptr(d_iec_p2);
    free_device_ptr(d_iec_j1);
    free_device_ptr(d_iec_j2);
    free_device_ptr(d_iec_area);
    free_device_ptr(d_iec_node_offsets);
    free_device_ptr(d_iec_entry_pair);
    free_device_ptr(d_iec_entry_side_corner);
    iec_pair_count = 0;

    free_device_ptr(d_eb_n0);
    free_device_ptr(d_eb_n1);
    free_device_ptr(d_eb_n2);
    free_device_ptr(d_eb_ux);
    free_device_ptr(d_eb_uy);
    free_device_ptr(d_eb_uz);
    free_device_ptr(d_eb_jeb);
    free_device_ptr(d_eb_krot);
    free_device_ptr(d_eb_area);
    free_device_ptr(d_eb_node_offsets);
    free_device_ptr(d_eb_entry_facet);
    free_device_ptr(d_eb_entry_corner);
    eb_facet_count = 0;

    free_device_ptr(d_ipma_n0);
    free_device_ptr(d_ipma_n1);
    free_device_ptr(d_ipma_n2);
    free_device_ptr(d_ipma_nx);
    free_device_ptr(d_ipma_ny);
    free_device_ptr(d_ipma_nz);
    free_device_ptr(d_ipma_ks0);
    free_device_ptr(d_ipma_xi_over_t);
    free_device_ptr(d_ipma_static_delta_phi);
    free_device_ptr(d_ipma_area);
    free_device_ptr(d_ipma_dyn_v_idx);
    free_device_ptr(d_ipma_node_offsets);
    free_device_ptr(d_ipma_entry_facet);
    free_device_ptr(d_ipma_entry_corner);
    ipma_facet_count = 0;
    ipma_dynamic_facet_count = 0;
    node_count = 0;
    total_device_bytes = 0;
}

bool gpu_mtj_reduce_sum_two_stage(
    double *d_partials,
    int count,
    double *d_out,
    bool accumulate_into_out,
    cudaStream_t stream,
    std::string &reason)
{
    if (d_out == nullptr) {
        reason = "GPU MTJ scalar sum output pointer is null";
        return false;
    }
    if (count <= 0) {
        if (!accumulate_into_out) {
            set_zero_scalar_kernel<<<1, 1, 0, stream>>>(d_out);
            return cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ scalar zero kernel", reason);
        }
        return true;
    }
    if (d_partials == nullptr) {
        reason = "GPU MTJ reduction partials buffer is null";
        return false;
    }
    reduce_sum_stage2_kernel<<<1, kBlockSize, 0, stream>>>(
        d_partials,
        count,
        d_out,
        accumulate_into_out);
    return cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ scalar sum stage2 kernel", reason);
}

bool gpu_mtj_reduce_max_field_magnitude(
    const double *hx,
    const double *hy,
    const double *hz,
    double *d_partials,
    double *d_out_max,
    int n,
    cudaStream_t stream,
    std::string &reason)
{
    if (d_out_max == nullptr) {
        reason = "GPU MTJ max-field output pointer is null";
        return false;
    }
    if (n <= 0 || hx == nullptr || hy == nullptr || hz == nullptr) {
        set_zero_scalar_kernel<<<1, 1, 0, stream>>>(d_out_max);
        return cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ max-field zero kernel", reason);
    }
    if (d_partials == nullptr) {
        reason = "GPU MTJ max-field reduction partials buffer is null";
        return false;
    }
    const int blocks = (n + kBlockSize - 1) / kBlockSize;
    reduce_max_mag_stage1_kernel<<<blocks, kBlockSize, 0, stream>>>(
        hx, hy, hz, d_partials, n);
    if (!cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ max-field stage1 kernel", reason)) {
        return false;
    }
    reduce_max_stage2_kernel<<<1, kBlockSize, 0, stream>>>(
        d_partials, blocks, d_out_max);
    return cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ max-field stage2 kernel", reason);
}

void fullmag_cuda_mtj_iec_field_kernel_launch(
    const double *mx,
    const double *my,
    const double *mz,
    const double *ms_weighted_node_volumes,
    const uint32_t *node_offsets,
    const uint32_t *entry_pair,
    const uint8_t *entry_side_corner,
    const uint32_t *m0,
    const uint32_t *m1,
    const uint32_t *m2,
    const uint32_t *p0,
    const uint32_t *p1,
    const uint32_t *p2,
    const double *j1,
    const double *j2,
    const double *area,
    double *h_iec_x,
    double *h_iec_y,
    double *h_iec_z,
    int N,
    cudaStream_t stream)
{
    if (N <= 0) {
        return;
    }
    const int blocks = (N + kBlockSize - 1) / kBlockSize;
    iec_field_csr_gather_kernel<<<blocks, kBlockSize, 0, stream>>>(
        mx, my, mz, ms_weighted_node_volumes,
        node_offsets, entry_pair, entry_side_corner,
        m0, m1, m2, p0, p1, p2,
        j1, j2, area,
        h_iec_x, h_iec_y, h_iec_z, N);
}

bool fullmag_cuda_mtj_iec_energy_and_max_reduce(
    const double *mx,
    const double *my,
    const double *mz,
    const double *h_iec_x,
    const double *h_iec_y,
    const double *h_iec_z,
    const uint32_t *m0,
    const uint32_t *m1,
    const uint32_t *m2,
    const uint32_t *p0,
    const uint32_t *p1,
    const uint32_t *p2,
    const double *j1,
    const double *j2,
    const double *area,
    double *d_partials,
    size_t partials_capacity,
    double *d_out_energy,
    double *d_out_max_h,
    int pair_count,
    int node_count,
    cudaStream_t stream,
    std::string &reason)
{
    const int blocks = (pair_count + kBlockSize - 1) / kBlockSize;
    if (pair_count > 0) {
        if (static_cast<size_t>(blocks) > partials_capacity) {
            reason = "GPU MTJ IEC reduction workspace too small";
            return false;
        }
        iec_energy_blocks_kernel<<<blocks, kBlockSize, 0, stream>>>(
            mx, my, mz, m0, m1, m2, p0, p1, p2, j1, j2, area,
            d_partials, pair_count);
        if (!cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ IEC energy kernel", reason)) {
            return false;
        }
    }
    if (!gpu_mtj_reduce_sum_two_stage(
            d_partials, blocks, d_out_energy, false, stream, reason)) {
        return false;
    }
    if (d_out_max_h != nullptr) {
        if (!gpu_mtj_reduce_max_field_magnitude(
                h_iec_x, h_iec_y, h_iec_z, d_partials, d_out_max_h,
                node_count, stream, reason)) {
            return false;
        }
    }
    return true;
}

bool fullmag_cuda_mtj_iec_direct_diff_reduce(
    const double *base_mx,
    const double *base_my,
    const double *base_mz,
    const double *trial_mx,
    const double *trial_my,
    const double *trial_mz,
    const uint32_t *m0,
    const uint32_t *m1,
    const uint32_t *m2,
    const uint32_t *p0,
    const uint32_t *p1,
    const uint32_t *p2,
    const double *j1,
    const double *j2,
    const double *area,
    double *d_partials,
    size_t partials_capacity,
    double *d_out_delta,
    double *d_out_abs,
    int pair_count,
    cudaStream_t stream,
    std::string &reason)
{
    if (pair_count <= 0) {
        return true;
    }
    const int blocks = (pair_count + kBlockSize - 1) / kBlockSize;
    const size_t half_cap = partials_capacity / 2u;
    if (static_cast<size_t>(blocks) > half_cap) {
        reason = "GPU MTJ IEC direct-diff workspace too small";
        return false;
    }
    double *d_abs_partials = d_partials + half_cap;
    iec_direct_diff_blocks_kernel<<<blocks, kBlockSize, 0, stream>>>(
        base_mx, base_my, base_mz,
        trial_mx, trial_my, trial_mz,
        m0, m1, m2, p0, p1, p2,
        j1, j2, area,
        d_partials, d_abs_partials, pair_count);
    if (!cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ IEC direct-diff kernel", reason)) {
        return false;
    }
    return gpu_mtj_reduce_sum_two_stage(
               d_partials, blocks, d_out_delta, true, stream, reason) &&
           gpu_mtj_reduce_sum_two_stage(
               d_abs_partials, blocks, d_out_abs, true, stream, reason);
}

bool gpu_mtj_upload_interfaces(Context &ctx, std::string &error)
{
    auto &gpu = ctx.gpu_state.device;
    gpu.fields.h_iec = {};
    gpu.fields.h_eb = {};
    gpu.fields.h_ipma = {};
    ctx.interlayer_exchange.gpu.reset();
    ctx.exchange_bias.gpu.reset();
    ctx.interfacial_anisotropy.gpu.reset();
    gpu_relax_invalidate_accepted_evaluation(gpu.relaxation);

    if (!gpu_mtj_any_enabled(ctx)) {
        return true;
    }
    if (!gpu.lifecycle.allocated) {
        error = "GPU MTJ upload requires allocated FemGpuState";
        return false;
    }

    const size_t n_nodes = static_cast<size_t>(gpu.lifecycle.node_count);
    if (n_nodes > static_cast<size_t>(std::numeric_limits<int>::max())) {
        error = "GPU MTJ mesh node count exceeds CUDA kernel index range";
        return false;
    }

    const std::vector<double> *ms_vols_ptr = nullptr;
    if (ctx.interlayer_exchange.ms_weighted_node_volumes.size() == n_nodes) {
        ms_vols_ptr = &ctx.interlayer_exchange.ms_weighted_node_volumes;
    } else if (ctx.exchange_bias.ms_weighted_node_volumes.size() == n_nodes) {
        ms_vols_ptr = &ctx.exchange_bias.ms_weighted_node_volumes;
    } else if (ctx.interfacial_anisotropy.ms_weighted_node_volumes.size() == n_nodes) {
        ms_vols_ptr = &ctx.interfacial_anisotropy.ms_weighted_node_volumes;
    } else {
        error = "GPU MTJ upload requires Ms-weighted nodal volumes matching mesh node count";
        return false;
    }

    auto res = std::make_shared<MtjSharedGpuResources>();
    res->node_count = static_cast<uint64_t>(n_nodes);

    if (!alloc_and_upload_vec(
            *ms_vols_ptr,
            res->d_ms_weighted_node_volumes,
            res->total_device_bytes,
            "upload GPU MTJ Ms-weighted nodal volumes",
            error)) {
        return false;
    }
    if (!alloc_zero_doubles(
            4u,
            res->d_mtj_scalars,
            res->total_device_bytes,
            "allocate GPU MTJ scalar results",
            error) ||
        !alloc_zero_doubles(
            3u,
            res->d_mtj_max_fields,
            res->total_device_bytes,
            "allocate GPU MTJ max-field scalars",
            error) ||
        !alloc_zero_doubles(
            4u,
            res->d_mtj_scalars_backup,
            res->total_device_bytes,
            "allocate GPU MTJ scalar transaction backup",
            error) ||
        !alloc_zero_doubles(
            3u,
            res->d_mtj_max_fields_backup,
            res->total_device_bytes,
            "allocate GPU MTJ max-field transaction backup",
            error)) {
        return false;
    }

    const size_t node_blocks = std::max<size_t>(1u, (n_nodes + kBlockSize - 1u) / kBlockSize);
    const size_t iec_count =
        ctx.interlayer_exchange.enabled ? ctx.interlayer_exchange.facet_pairs.size() : 0u;
    // CSR offsets count six node entries per pair and kernels use signed pair indices.
    if (iec_count > static_cast<size_t>(std::numeric_limits<uint32_t>::max() / 6u) ||
        iec_count > static_cast<size_t>(std::numeric_limits<int>::max())) {
        error = "GPU MTJ IEC pair count exceeds CUDA CSR index range";
        return false;
    }
    const size_t eb_count =
        ctx.exchange_bias.enabled ? ctx.exchange_bias.facets.size() : 0u;
    const size_t ipma_count =
        ctx.interfacial_anisotropy.enabled ? ctx.interfacial_anisotropy.facets.size() : 0u;

    size_t max_blocks = node_blocks;
    max_blocks = std::max(max_blocks, (iec_count + kBlockSize - 1u) / kBlockSize);
    max_blocks = std::max(max_blocks, (eb_count + kBlockSize - 1u) / kBlockSize);
    max_blocks = std::max(max_blocks, (ipma_count + kBlockSize - 1u) / kBlockSize);
    res->reduce_capacity = max_blocks * 2u;
    if (!alloc_zero_doubles(
            res->reduce_capacity,
            res->d_reduce_partials,
            res->total_device_bytes,
            "allocate GPU MTJ reduction workspace",
            error)) {
        return false;
    }

    if (ctx.interlayer_exchange.enabled) {
        if (!alloc_zero_doubles(n_nodes, res->d_h_iec_x, res->total_device_bytes, "alloc GPU h_iec_x", error) ||
            !alloc_zero_doubles(n_nodes, res->d_h_iec_y, res->total_device_bytes, "alloc GPU h_iec_y", error) ||
            !alloc_zero_doubles(n_nodes, res->d_h_iec_z, res->total_device_bytes, "alloc GPU h_iec_z", error)) {
            return false;
        }
        gpu.fields.h_iec = {res->d_h_iec_x, res->d_h_iec_y, res->d_h_iec_z};

        res->iec_pair_count = static_cast<int>(iec_count);
        std::vector<uint32_t> m0(iec_count), m1(iec_count), m2(iec_count);
        std::vector<uint32_t> p0(iec_count), p1(iec_count), p2(iec_count);
        std::vector<double> j1(iec_count * 6u), j2(iec_count * 6u), area(iec_count);
        std::vector<uint32_t> offsets(n_nodes + 1u, 0u);
        for (size_t idx = 0; idx < iec_count; ++idx) {
            const auto &pair = ctx.interlayer_exchange.facet_pairs[idx];
            m0[idx] = pair.minus_nodes[0];
            m1[idx] = pair.minus_nodes[1];
            m2[idx] = pair.minus_nodes[2];
            p0[idx] = pair.plus_nodes[0];
            p1[idx] = pair.plus_nodes[1];
            p2[idx] = pair.plus_nodes[2];
            for (size_t q = 0; q < 6u; ++q) {
                j1[idx * 6u + q] = pair.j1_j_per_m2[q];
                j2[idx * 6u + q] = pair.j2_j_per_m2[q];
            }
            area[idx] = pair.area_m2;
            for (size_t c = 0; c < 3u; ++c) {
                offsets[static_cast<size_t>(pair.minus_nodes[c]) + 1u] += 1u;
                offsets[static_cast<size_t>(pair.plus_nodes[c]) + 1u] += 1u;
            }
        }
        for (size_t i = 0; i < n_nodes; ++i) {
            offsets[i + 1u] += offsets[i];
        }
        const size_t total_entries = static_cast<size_t>(offsets.back());
        std::vector<uint32_t> entry_pair(total_entries, 0u);
        std::vector<uint8_t> entry_sc(total_entries, 0u);
        std::vector<uint32_t> cursor = offsets;
        // Iterate pairs in canonical ascending order so node CSR entries preserve
        // exact CPU accumulation order without atomics.
        for (size_t idx = 0; idx < iec_count; ++idx) {
            const auto &pair = ctx.interlayer_exchange.facet_pairs[idx];
            for (size_t c = 0; c < 3u; ++c) {
                const uint32_t mu = cursor[pair.minus_nodes[c]]++;
                entry_pair[mu] = static_cast<uint32_t>(idx);
                entry_sc[mu] = static_cast<uint8_t>(c);
                const uint32_t pu = cursor[pair.plus_nodes[c]]++;
                entry_pair[pu] = static_cast<uint32_t>(idx);
                entry_sc[pu] = static_cast<uint8_t>((1u << 2u) | c);
            }
        }
        if (!alloc_and_upload_vec(m0, res->d_iec_m0, res->total_device_bytes, "upload GPU IEC m0", error) ||
            !alloc_and_upload_vec(m1, res->d_iec_m1, res->total_device_bytes, "upload GPU IEC m1", error) ||
            !alloc_and_upload_vec(m2, res->d_iec_m2, res->total_device_bytes, "upload GPU IEC m2", error) ||
            !alloc_and_upload_vec(p0, res->d_iec_p0, res->total_device_bytes, "upload GPU IEC p0", error) ||
            !alloc_and_upload_vec(p1, res->d_iec_p1, res->total_device_bytes, "upload GPU IEC p1", error) ||
            !alloc_and_upload_vec(p2, res->d_iec_p2, res->total_device_bytes, "upload GPU IEC p2", error) ||
            !alloc_and_upload_vec(j1, res->d_iec_j1, res->total_device_bytes, "upload GPU IEC j1", error) ||
            !alloc_and_upload_vec(j2, res->d_iec_j2, res->total_device_bytes, "upload GPU IEC j2", error) ||
            !alloc_and_upload_vec(area, res->d_iec_area, res->total_device_bytes, "upload GPU IEC area", error) ||
            !alloc_and_upload_vec(offsets, res->d_iec_node_offsets, res->total_device_bytes, "upload GPU IEC offsets", error) ||
            !alloc_and_upload_vec(entry_pair, res->d_iec_entry_pair, res->total_device_bytes, "upload GPU IEC entry_pair", error) ||
            !alloc_and_upload_vec(entry_sc, res->d_iec_entry_side_corner, res->total_device_bytes, "upload GPU IEC entry_sc", error)) {
            return false;
        }
    }

    if (ctx.exchange_bias.enabled) {
        if (!alloc_zero_doubles(n_nodes, res->d_h_eb_x, res->total_device_bytes, "alloc GPU h_eb_x", error) ||
            !alloc_zero_doubles(n_nodes, res->d_h_eb_y, res->total_device_bytes, "alloc GPU h_eb_y", error) ||
            !alloc_zero_doubles(n_nodes, res->d_h_eb_z, res->total_device_bytes, "alloc GPU h_eb_z", error)) {
            return false;
        }
        gpu.fields.h_eb = {res->d_h_eb_x, res->d_h_eb_y, res->d_h_eb_z};

        res->eb_facet_count = static_cast<int>(eb_count);
        std::vector<uint32_t> n0(eb_count), n1(eb_count), n2(eb_count);
        std::vector<double> ux(eb_count), uy(eb_count), uz(eb_count);
        std::vector<double> jeb(eb_count), krot(eb_count), area(eb_count);
        std::vector<uint32_t> offsets(n_nodes + 1u, 0u);
        for (size_t idx = 0; idx < eb_count; ++idx) {
            const auto &f = ctx.exchange_bias.facets[idx];
            n0[idx] = f.nodes[0];
            n1[idx] = f.nodes[1];
            n2[idx] = f.nodes[2];
            ux[idx] = f.direction_unit[0];
            uy[idx] = f.direction_unit[1];
            uz[idx] = f.direction_unit[2];
            jeb[idx] = f.j_eb_j_per_m2;
            krot[idx] = f.k_rot_j_per_m2;
            area[idx] = f.area_m2;
            for (size_t c = 0; c < 3u; ++c) {
                offsets[static_cast<size_t>(f.nodes[c]) + 1u] += 1u;
            }
        }
        for (size_t i = 0; i < n_nodes; ++i) {
            offsets[i + 1u] += offsets[i];
        }
        const size_t total_entries = static_cast<size_t>(offsets.back());
        std::vector<uint32_t> entry_facet(total_entries, 0u);
        std::vector<uint8_t> entry_corner(total_entries, 0u);
        std::vector<uint32_t> cursor = offsets;
        for (size_t idx = 0; idx < eb_count; ++idx) {
            const auto &f = ctx.exchange_bias.facets[idx];
            for (size_t c = 0; c < 3u; ++c) {
                const uint32_t slot = cursor[f.nodes[c]]++;
                entry_facet[slot] = static_cast<uint32_t>(idx);
                entry_corner[slot] = static_cast<uint8_t>(c);
            }
        }
        if (!alloc_and_upload_vec(n0, res->d_eb_n0, res->total_device_bytes, "upload GPU EB n0", error) ||
            !alloc_and_upload_vec(n1, res->d_eb_n1, res->total_device_bytes, "upload GPU EB n1", error) ||
            !alloc_and_upload_vec(n2, res->d_eb_n2, res->total_device_bytes, "upload GPU EB n2", error) ||
            !alloc_and_upload_vec(ux, res->d_eb_ux, res->total_device_bytes, "upload GPU EB ux", error) ||
            !alloc_and_upload_vec(uy, res->d_eb_uy, res->total_device_bytes, "upload GPU EB uy", error) ||
            !alloc_and_upload_vec(uz, res->d_eb_uz, res->total_device_bytes, "upload GPU EB uz", error) ||
            !alloc_and_upload_vec(jeb, res->d_eb_jeb, res->total_device_bytes, "upload GPU EB jeb", error) ||
            !alloc_and_upload_vec(krot, res->d_eb_krot, res->total_device_bytes, "upload GPU EB krot", error) ||
            !alloc_and_upload_vec(area, res->d_eb_area, res->total_device_bytes, "upload GPU EB area", error) ||
            !alloc_and_upload_vec(offsets, res->d_eb_node_offsets, res->total_device_bytes, "upload GPU EB offsets", error) ||
            !alloc_and_upload_vec(entry_facet, res->d_eb_entry_facet, res->total_device_bytes, "upload GPU EB entry_facet", error) ||
            !alloc_and_upload_vec(entry_corner, res->d_eb_entry_corner, res->total_device_bytes, "upload GPU EB entry_corner", error)) {
            return false;
        }
    }

    if (ctx.interfacial_anisotropy.enabled) {
        if (!alloc_zero_doubles(n_nodes, res->d_h_ipma_x, res->total_device_bytes, "alloc GPU h_ipma_x", error) ||
            !alloc_zero_doubles(n_nodes, res->d_h_ipma_y, res->total_device_bytes, "alloc GPU h_ipma_y", error) ||
            !alloc_zero_doubles(n_nodes, res->d_h_ipma_z, res->total_device_bytes, "alloc GPU h_ipma_z", error)) {
            return false;
        }
        gpu.fields.h_ipma = {res->d_h_ipma_x, res->d_h_ipma_y, res->d_h_ipma_z};

        res->ipma_facet_count = static_cast<int>(ipma_count);
        res->ipma_dynamic_facet_count = ctx.interfacial_anisotropy.vcma_facet_count;
        std::vector<uint32_t> n0(ipma_count), n1(ipma_count), n2(ipma_count);
        std::vector<double> nx(ipma_count), ny(ipma_count), nz(ipma_count);
        std::vector<double> ks0(ipma_count), xi_t(ipma_count), s_dphi(ipma_count), area(ipma_count);
        std::vector<int32_t> dyn_idx(ipma_count);
        std::vector<uint32_t> offsets(n_nodes + 1u, 0u);
        for (size_t idx = 0; idx < ipma_count; ++idx) {
            const auto &f = ctx.interfacial_anisotropy.facets[idx];
            n0[idx] = f.nodes[0];
            n1[idx] = f.nodes[1];
            n2[idx] = f.nodes[2];
            nx[idx] = f.normal_unit[0];
            ny[idx] = f.normal_unit[1];
            nz[idx] = f.normal_unit[2];
            ks0[idx] = f.ks0_j_per_m2;
            xi_t[idx] = f.xi_over_t_j_per_vm2;
            s_dphi[idx] = f.static_delta_phi_v;
            area[idx] = f.area_m2;
            dyn_idx[idx] = f.dynamic_voltage_index;
            for (size_t c = 0; c < 3u; ++c) {
                offsets[static_cast<size_t>(f.nodes[c]) + 1u] += 1u;
            }
        }
        for (size_t i = 0; i < n_nodes; ++i) {
            offsets[i + 1u] += offsets[i];
        }
        const size_t total_entries = static_cast<size_t>(offsets.back());
        std::vector<uint32_t> entry_facet(total_entries, 0u);
        std::vector<uint8_t> entry_corner(total_entries, 0u);
        std::vector<uint32_t> cursor = offsets;
        for (size_t idx = 0; idx < ipma_count; ++idx) {
            const auto &f = ctx.interfacial_anisotropy.facets[idx];
            for (size_t c = 0; c < 3u; ++c) {
                const uint32_t slot = cursor[f.nodes[c]]++;
                entry_facet[slot] = static_cast<uint32_t>(idx);
                entry_corner[slot] = static_cast<uint8_t>(c);
            }
        }
        if (!alloc_and_upload_vec(n0, res->d_ipma_n0, res->total_device_bytes, "upload GPU iPMA n0", error) ||
            !alloc_and_upload_vec(n1, res->d_ipma_n1, res->total_device_bytes, "upload GPU iPMA n1", error) ||
            !alloc_and_upload_vec(n2, res->d_ipma_n2, res->total_device_bytes, "upload GPU iPMA n2", error) ||
            !alloc_and_upload_vec(nx, res->d_ipma_nx, res->total_device_bytes, "upload GPU iPMA nx", error) ||
            !alloc_and_upload_vec(ny, res->d_ipma_ny, res->total_device_bytes, "upload GPU iPMA ny", error) ||
            !alloc_and_upload_vec(nz, res->d_ipma_nz, res->total_device_bytes, "upload GPU iPMA nz", error) ||
            !alloc_and_upload_vec(ks0, res->d_ipma_ks0, res->total_device_bytes, "upload GPU iPMA ks0", error) ||
            !alloc_and_upload_vec(xi_t, res->d_ipma_xi_over_t, res->total_device_bytes, "upload GPU iPMA xi_over_t", error) ||
            !alloc_and_upload_vec(s_dphi, res->d_ipma_static_delta_phi, res->total_device_bytes, "upload GPU iPMA static_delta_phi", error) ||
            !alloc_and_upload_vec(area, res->d_ipma_area, res->total_device_bytes, "upload GPU iPMA area", error) ||
            !alloc_and_upload_vec(dyn_idx, res->d_ipma_dyn_v_idx, res->total_device_bytes, "upload GPU iPMA dyn_idx", error) ||
            !alloc_and_upload_vec(offsets, res->d_ipma_node_offsets, res->total_device_bytes, "upload GPU iPMA offsets", error) ||
            !alloc_and_upload_vec(entry_facet, res->d_ipma_entry_facet, res->total_device_bytes, "upload GPU iPMA entry_facet", error) ||
            !alloc_and_upload_vec(entry_corner, res->d_ipma_entry_corner, res->total_device_bytes, "upload GPU iPMA entry_corner", error)) {
            return false;
        }
    }

    // Recorded once at setup (hot_loop_depth == 0), outside compute hot loops.
    record_host_to_device(ctx.transfer_audit.audit, res->total_device_bytes);

    ctx.interlayer_exchange.gpu = res;
    ctx.exchange_bias.gpu = res;
    ctx.interfacial_anisotropy.gpu = res;
    return true;
}

bool gpu_mtj_compute_fields(
    Context &ctx,
    const FemGpuComponentField &m,
    cudaStream_t stream,
    int n,
    std::string &reason)
{
    if (!gpu_mtj_any_enabled(ctx)) {
        return true;
    }
    if (gpu_mtj_host_only_voltage_blocks_gpu(ctx)) {
        reason = "GPU interfacial anisotropy with dynamic BarrierVoltageView requires device_delta_phi_per_facet (zero warm host->device transfers)";
        return false;
    }
    const auto &res = active_mtj_gpu_resources(ctx);
    if (res == nullptr || static_cast<int>(res->node_count) != n) {
        reason = "GPU MTJ device resources not uploaded for active mesh";
        return false;
    }
    if (ctx.interlayer_exchange.enabled) {
        if (res->d_h_iec_x == nullptr || res->d_iec_node_offsets == nullptr) {
            reason = "GPU MTJ IEC device buffers not allocated";
            return false;
        }
        fullmag_cuda_mtj_iec_field_kernel_launch(
            m.x, m.y, m.z,
            res->d_ms_weighted_node_volumes,
            res->d_iec_node_offsets,
            res->d_iec_entry_pair,
            res->d_iec_entry_side_corner,
            res->d_iec_m0, res->d_iec_m1, res->d_iec_m2,
            res->d_iec_p0, res->d_iec_p1, res->d_iec_p2,
            res->d_iec_j1, res->d_iec_j2, res->d_iec_area,
            res->d_h_iec_x, res->d_h_iec_y, res->d_h_iec_z,
            n, stream);
        if (!cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ IEC field kernel", reason)) {
            return false;
        }
    }
    if (ctx.exchange_bias.enabled) {
        if (res->d_h_eb_x == nullptr || res->d_eb_node_offsets == nullptr) {
            reason = "GPU MTJ exchange-bias device buffers not allocated";
            return false;
        }
        fullmag_cuda_mtj_eb_field_kernel_launch(
            m.x, m.y, m.z,
            res->d_ms_weighted_node_volumes,
            res->d_eb_node_offsets,
            res->d_eb_entry_facet,
            res->d_eb_entry_corner,
            res->d_eb_n0, res->d_eb_n1, res->d_eb_n2,
            res->d_eb_ux, res->d_eb_uy, res->d_eb_uz,
            res->d_eb_jeb, res->d_eb_krot, res->d_eb_area,
            res->d_h_eb_x, res->d_h_eb_y, res->d_h_eb_z,
            n, stream);
        if (!cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ exchange-bias field kernel", reason)) {
            return false;
        }
    }
    if (ctx.interfacial_anisotropy.enabled) {
        if (res->d_h_ipma_x == nullptr || res->d_ipma_node_offsets == nullptr) {
            reason = "GPU MTJ interfacial-anisotropy device buffers not allocated";
            return false;
        }
        const auto &view = ctx.interfacial_anisotropy.barrier_voltage_view;
        fullmag_cuda_mtj_ipma_field_kernel_launch(
            m.x, m.y, m.z,
            res->d_ms_weighted_node_volumes,
            res->d_ipma_node_offsets,
            res->d_ipma_entry_facet,
            res->d_ipma_entry_corner,
            res->d_ipma_n0, res->d_ipma_n1, res->d_ipma_n2,
            res->d_ipma_nx, res->d_ipma_ny, res->d_ipma_nz,
            res->d_ipma_ks0, res->d_ipma_xi_over_t,
            res->d_ipma_static_delta_phi,
            view.device_delta_phi,
            view.facet_count,
            res->ipma_dynamic_facet_count,
            res->d_ipma_dyn_v_idx,
            res->d_ipma_area,
            res->ipma_facet_count,
            res->d_h_ipma_x, res->d_h_ipma_y, res->d_h_ipma_z,
            n, stream);
        if (!cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ iPMA field kernel", reason)) {
            return false;
        }
    }
    return true;
}

bool gpu_mtj_accumulate_effective_field_inplace(
    const Context &ctx,
    cudaStream_t stream,
    int n,
    std::string &reason)
{
    if (!gpu_mtj_any_enabled(ctx) || n <= 0) {
        return true;
    }
    const auto &gpu = ctx.gpu_state.device;
    const auto &res = active_mtj_gpu_resources(ctx);
    if (res == nullptr) {
        reason = "GPU MTJ device resources missing during H_eff accumulation";
        return false;
    }
    const int blocks = (n + kBlockSize - 1) / kBlockSize;
    mtj_accumulate_heff_inplace_kernel<<<blocks, kBlockSize, 0, stream>>>(
        res->d_h_iec_x, res->d_h_iec_y, res->d_h_iec_z,
        res->d_h_eb_x, res->d_h_eb_y, res->d_h_eb_z,
        res->d_h_ipma_x, res->d_h_ipma_y, res->d_h_ipma_z,
        gpu.fields.h_eff.x, gpu.fields.h_eff.y, gpu.fields.h_eff.z,
        ctx.interlayer_exchange.enabled,
        ctx.exchange_bias.enabled,
        ctx.interfacial_anisotropy.enabled,
        n);
    return cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ accumulate H_eff kernel", reason);
}

bool gpu_mtj_reduce_energies(
    Context &ctx,
    cudaStream_t stream,
    int n,
    std::string &reason)
{
    if (!gpu_mtj_any_enabled(ctx)) {
        return true;
    }
    if (gpu_mtj_host_only_voltage_blocks_gpu(ctx)) {
        reason = "GPU interfacial anisotropy with dynamic BarrierVoltageView requires device_delta_phi_per_facet (zero warm host->device transfers)";
        return false;
    }
    const auto &gpu = ctx.gpu_state.device;
    const auto &res = active_mtj_gpu_resources(ctx);
    if (res == nullptr || res->d_mtj_scalars == nullptr || res->d_mtj_max_fields == nullptr) {
        reason = "GPU MTJ energy reduction resources not initialized";
        return false;
    }

    if (ctx.interlayer_exchange.enabled) {
        if (!fullmag_cuda_mtj_iec_energy_and_max_reduce(
                gpu.magnetization.m.x, gpu.magnetization.m.y, gpu.magnetization.m.z,
                res->d_h_iec_x, res->d_h_iec_y, res->d_h_iec_z,
                res->d_iec_m0, res->d_iec_m1, res->d_iec_m2,
                res->d_iec_p0, res->d_iec_p1, res->d_iec_p2,
                res->d_iec_j1, res->d_iec_j2, res->d_iec_area,
                res->d_reduce_partials, res->reduce_capacity,
                res->d_mtj_scalars + 0, res->d_mtj_max_fields + 0,
                res->iec_pair_count, n, stream, reason)) {
            return false;
        }
    }
    if (ctx.exchange_bias.enabled) {
        if (!fullmag_cuda_mtj_eb_energy_and_max_reduce(
                gpu.magnetization.m.x, gpu.magnetization.m.y, gpu.magnetization.m.z,
                res->d_h_eb_x, res->d_h_eb_y, res->d_h_eb_z,
                res->d_eb_n0, res->d_eb_n1, res->d_eb_n2,
                res->d_eb_ux, res->d_eb_uy, res->d_eb_uz,
                res->d_eb_jeb, res->d_eb_krot, res->d_eb_area,
                res->d_reduce_partials, res->reduce_capacity,
                res->d_mtj_scalars + 1, res->d_mtj_max_fields + 1,
                res->eb_facet_count, n, stream, reason)) {
            return false;
        }
    }
    if (ctx.interfacial_anisotropy.enabled) {
        const auto &view = ctx.interfacial_anisotropy.barrier_voltage_view;
        if (!fullmag_cuda_mtj_ipma_energy_and_max_reduce(
                gpu.magnetization.m.x, gpu.magnetization.m.y, gpu.magnetization.m.z,
                res->d_h_ipma_x, res->d_h_ipma_y, res->d_h_ipma_z,
                res->d_ipma_n0, res->d_ipma_n1, res->d_ipma_n2,
                res->d_ipma_nx, res->d_ipma_ny, res->d_ipma_nz,
                res->d_ipma_ks0, res->d_ipma_xi_over_t,
                res->d_ipma_static_delta_phi,
                view.device_delta_phi,
                view.facet_count,
                res->ipma_dynamic_facet_count,
                res->d_ipma_dyn_v_idx,
                res->d_ipma_area,
                res->d_reduce_partials, res->reduce_capacity,
                res->d_mtj_scalars + 2, res->d_mtj_max_fields + 2,
                res->ipma_facet_count, n, stream, reason)) {
            return false;
        }
    }

    double *slot31 = gpu.reductions.scalar_result != nullptr
        ? gpu.reductions.scalar_result + kGpuMtjVariationalEnergySlot
        : nullptr;
    finalize_mtj_variational_energy_kernel<<<1, 1, 0, stream>>>(
        res->d_mtj_scalars,
        ctx.interlayer_exchange.enabled,
        ctx.exchange_bias.enabled,
        ctx.interfacial_anisotropy.enabled && !ctx.interfacial_anisotropy.m_dependent_nonvariational,
        gpu.reductions.scalar_result != nullptr ? gpu.reductions.scalar_result + kGpuMtjIecEnergySlot : nullptr,
        slot31);
    return cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ finalize variational energy kernel", reason);
}

bool gpu_mtj_reduce_total_energy_inplace(
    Context &ctx,
    cudaStream_t stream,
    double *output,
    std::string &reason)
{
    if (!gpu_mtj_any_variational_active(ctx)) {
        return true;
    }
    const auto &res = active_mtj_gpu_resources(ctx);
    if (res == nullptr || res->d_mtj_scalars == nullptr || output == nullptr) {
        reason = "GPU MTJ total energy addition requires initialized scalar storage";
        return false;
    }
    add_mtj_variational_to_output_kernel<<<1, 1, 0, stream>>>(res->d_mtj_scalars, output);
    return cuda_ok(cudaPeekAtLastError(), "launch GPU MTJ total energy addition kernel", reason);
}

bool gpu_mtj_direct_energy_difference(
    Context &ctx,
    cudaStream_t stream,
    const FemGpuComponentField &base_m,
    const FemGpuComponentField &trial_m,
    double *out_delta_slot,
    double *out_abs_slot,
    std::string &reason)
{
    if (!gpu_mtj_any_enabled(ctx)) {
        return true;
    }
    if (ctx.interfacial_anisotropy.enabled &&
        ctx.interfacial_anisotropy.m_dependent_nonvariational) {
        reason = "GPU direct energy minimization refuses m-dependent non-variational BarrierVoltageView";
        return false;
    }
    if (gpu_mtj_host_only_voltage_blocks_gpu(ctx)) {
        reason = "GPU interfacial anisotropy with dynamic BarrierVoltageView requires device_delta_phi_per_facet (zero warm host->device transfers)";
        return false;
    }
    const auto &res = active_mtj_gpu_resources(ctx);
    if (res == nullptr || out_delta_slot == nullptr || out_abs_slot == nullptr) {
        reason = "GPU MTJ direct energy difference requires initialized device resources";
        return false;
    }
    if (ctx.interlayer_exchange.enabled) {
        if (!fullmag_cuda_mtj_iec_direct_diff_reduce(
                base_m.x, base_m.y, base_m.z,
                trial_m.x, trial_m.y, trial_m.z,
                res->d_iec_m0, res->d_iec_m1, res->d_iec_m2,
                res->d_iec_p0, res->d_iec_p1, res->d_iec_p2,
                res->d_iec_j1, res->d_iec_j2, res->d_iec_area,
                res->d_reduce_partials, res->reduce_capacity,
                out_delta_slot, out_abs_slot,
                res->iec_pair_count, stream, reason)) {
            return false;
        }
    }
    if (ctx.exchange_bias.enabled) {
        if (!fullmag_cuda_mtj_eb_direct_diff_reduce(
                base_m.x, base_m.y, base_m.z,
                trial_m.x, trial_m.y, trial_m.z,
                res->d_eb_n0, res->d_eb_n1, res->d_eb_n2,
                res->d_eb_ux, res->d_eb_uy, res->d_eb_uz,
                res->d_eb_jeb, res->d_eb_krot, res->d_eb_area,
                res->d_reduce_partials, res->reduce_capacity,
                out_delta_slot, out_abs_slot,
                res->eb_facet_count, stream, reason)) {
            return false;
        }
    }
    if (ctx.interfacial_anisotropy.enabled) {
        const auto &view = ctx.interfacial_anisotropy.barrier_voltage_view;
        if (!fullmag_cuda_mtj_ipma_direct_diff_reduce(
                base_m.x, base_m.y, base_m.z,
                trial_m.x, trial_m.y, trial_m.z,
                res->d_ipma_n0, res->d_ipma_n1, res->d_ipma_n2,
                res->d_ipma_nx, res->d_ipma_ny, res->d_ipma_nz,
                res->d_ipma_ks0, res->d_ipma_xi_over_t,
                res->d_ipma_static_delta_phi,
                view.device_delta_phi,
                view.facet_count,
                res->ipma_dynamic_facet_count,
                res->d_ipma_dyn_v_idx,
                res->d_ipma_area,
                res->d_reduce_partials, res->reduce_capacity,
                out_delta_slot, out_abs_slot,
                res->ipma_facet_count, stream, reason)) {
            return false;
        }
    }
    return true;
}

bool gpu_mtj_query_state(
    Context &ctx,
    fullmag_fem_mtj_interfaces_state_v1 &out_state,
    std::string &error)
{
    out_state.iec_enabled = ctx.interlayer_exchange.enabled ? 1 : 0;
    out_state.eb_enabled = ctx.exchange_bias.enabled ? 1 : 0;
    out_state.ipma_enabled = ctx.interfacial_anisotropy.enabled ? 1 : 0;
    out_state.ipma_m_dependent_nonvariational =
        (ctx.interfacial_anisotropy.enabled && ctx.interfacial_anisotropy.m_dependent_nonvariational)
            ? 1
            : 0;
    out_state.iec_pair_count = static_cast<uint64_t>(ctx.interlayer_exchange.facet_pairs.size());
    out_state.eb_facet_count = static_cast<uint64_t>(ctx.exchange_bias.facets.size());
    out_state.ipma_facet_count = static_cast<uint64_t>(ctx.interfacial_anisotropy.facets.size());

    const auto &res = active_mtj_gpu_resources(ctx);
    if (!gpu_mtj_any_enabled(ctx)) {
        out_state.gpu_ready = ctx.gpu_state.device.lifecycle.allocated ? 1 : 0;
        out_state.iec_energy_j = 0.0;
        out_state.eb_energy_j = 0.0;
        out_state.ipma_energy_j = 0.0;
        out_state.variational_energy_j = 0.0;
        out_state.max_iec_field_apm = 0.0;
        out_state.max_eb_field_apm = 0.0;
        out_state.max_ipma_field_apm = 0.0;
        return true;
    }
    if (res == nullptr || res->d_mtj_scalars == nullptr || res->d_mtj_max_fields == nullptr) {
        error = "GPU MTJ scalar state queried before GPU upload";
        return false;
    }

    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    double scalars[4] = {0.0, 0.0, 0.0, 0.0};
    double max_fields[3] = {0.0, 0.0, 0.0};
    if (!cuda_ok(
            cudaMemcpyAsync(
                scalars,
                res->d_mtj_scalars,
                sizeof(scalars),
                cudaMemcpyDeviceToHost,
                stream),
            "cudaMemcpyAsync GPU MTJ scalars device->host",
            error) ||
        !cuda_ok(
            cudaMemcpyAsync(
                max_fields,
                res->d_mtj_max_fields,
                sizeof(max_fields),
                cudaMemcpyDeviceToHost,
                stream),
            "cudaMemcpyAsync GPU MTJ max fields device->host",
            error) ||
        !cuda_ok(
            cudaStreamSynchronize(stream),
            "cudaStreamSynchronize GPU MTJ scalar query",
            error)) {
        return false;
    }
    record_device_control_scalar_to_host(
        ctx.transfer_audit.audit,
        sizeof(scalars) + sizeof(max_fields));

    out_state.gpu_ready = 1;
    out_state.iec_energy_j = ctx.interlayer_exchange.enabled ? scalars[0] : 0.0;
    out_state.eb_energy_j = ctx.exchange_bias.enabled ? scalars[1] : 0.0;
    out_state.ipma_energy_j = ctx.interfacial_anisotropy.enabled ? scalars[2] : 0.0;
    out_state.variational_energy_j = scalars[3];
    out_state.max_iec_field_apm = ctx.interlayer_exchange.enabled ? max_fields[0] : 0.0;
    out_state.max_eb_field_apm = ctx.exchange_bias.enabled ? max_fields[1] : 0.0;
    out_state.max_ipma_field_apm = ctx.interfacial_anisotropy.enabled ? max_fields[2] : 0.0;

    ctx.interlayer_exchange.energy_joules = out_state.iec_energy_j;
    ctx.exchange_bias.energy_joules = out_state.eb_energy_j;
    ctx.interfacial_anisotropy.energy_joules = out_state.ipma_energy_j;
    ctx.interlayer_exchange.max_field_apm = out_state.max_iec_field_apm;
    ctx.exchange_bias.max_field_apm = out_state.max_eb_field_apm;
    ctx.interfacial_anisotropy.max_field_apm = out_state.max_ipma_field_apm;
    return true;
}

bool gpu_mtj_copy_transaction_scalars(
    Context &ctx,
    bool restore,
    void *cuda_stream,
    std::string &error)
{
    if (!gpu_mtj_any_enabled(ctx)) {
        return true;
    }
    const auto &res = active_mtj_gpu_resources(ctx);
    if (res == nullptr) {
        return true;
    }
    if (res->d_mtj_scalars == nullptr || res->d_mtj_max_fields == nullptr ||
        res->d_mtj_scalars_backup == nullptr || res->d_mtj_max_fields_backup == nullptr) {
        error = "GPU MTJ transaction scalar backup buffers not initialized";
        return false;
    }
    auto stream = static_cast<cudaStream_t>(cuda_stream);
    const double *src_scalars = restore ? res->d_mtj_scalars_backup : res->d_mtj_scalars;
    double *dst_scalars = restore ? res->d_mtj_scalars : res->d_mtj_scalars_backup;
    const double *src_max = restore ? res->d_mtj_max_fields_backup : res->d_mtj_max_fields;
    double *dst_max = restore ? res->d_mtj_max_fields : res->d_mtj_max_fields_backup;
    if (!cuda_ok(
            cudaMemcpyAsync(
                dst_scalars,
                src_scalars,
                4u * sizeof(double),
                cudaMemcpyDeviceToDevice,
                stream),
            "GPU RK transaction MTJ scalars copy",
            error) ||
        !cuda_ok(
            cudaMemcpyAsync(
                dst_max,
                src_max,
                3u * sizeof(double),
                cudaMemcpyDeviceToDevice,
                stream),
            "GPU RK transaction MTJ max fields copy",
            error)) {
        return false;
    }
    if (restore && ctx.gpu_state.device.reductions.scalar_result != nullptr) {
        double *slot31 =
            ctx.gpu_state.device.reductions.scalar_result + kGpuMtjVariationalEnergySlot;
        finalize_mtj_variational_energy_kernel<<<1, 1, 0, stream>>>(
            res->d_mtj_scalars,
            ctx.interlayer_exchange.enabled,
            ctx.exchange_bias.enabled,
            ctx.interfacial_anisotropy.enabled &&
                !ctx.interfacial_anisotropy.m_dependent_nonvariational,
            ctx.gpu_state.device.reductions.scalar_result + kGpuMtjIecEnergySlot,
            slot31);
        if (!cuda_ok(
                cudaPeekAtLastError(),
                "restore GPU MTJ slot31 variational energy kernel",
                error)) {
            return false;
        }
    }
    return true;
}

} // namespace fullmag::fem
