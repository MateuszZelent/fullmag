#include "gpu/cuda/transport/interface_stt_gpu.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/interface_stt.hpp"
#include "fem_common.hpp"
#include "gpu/cuda/transport/tunnel_barrier_robin_gpu.hpp"

#include <cub/cub.cuh>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <vector>

namespace fullmag::fem::transport {
namespace {

constexpr int kBlockSize = 256;
constexpr double kMu0Gpu = 1.2566370614359172953850573533118e-6;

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
void free_dev(T *&ptr) noexcept
{
    if (ptr != nullptr) {
        cudaFree(ptr);
        ptr = nullptr;
    }
}

template <typename T>
bool alloc_upload(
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
    if (!cuda_ok(cudaMalloc(reinterpret_cast<void **>(&device_ptr), bytes), label, error) ||
        !cuda_ok(cudaMemcpy(device_ptr, host_vec.data(), bytes, cudaMemcpyHostToDevice),
                 label, error)) {
        return false;
    }
    bytes_counter += static_cast<uint64_t>(bytes);
    return true;
}

bool alloc_zero_d(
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
    if (!cuda_ok(cudaMalloc(reinterpret_cast<void **>(&device_ptr), bytes), label, error) ||
        !cuda_ok(cudaMemset(device_ptr, 0, bytes), label, error)) {
        return false;
    }
    bytes_counter += static_cast<uint64_t>(bytes);
    return true;
}

__global__ void interface_stt_rhs_csr_gather_kernel(
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ alpha_field,
    double uniform_alpha,
    const uint8_t *__restrict__ magnetic_node_mask,
    const double *__restrict__ ms_weighted_node_volumes,
    const uint32_t *__restrict__ node_offsets,
    const uint32_t *__restrict__ entry_facet,
    const uint8_t *__restrict__ entry_side_corner,
    const uint32_t *__restrict__ m0,
    const uint32_t *__restrict__ m1,
    const uint32_t *__restrict__ m2,
    const uint32_t *__restrict__ p0,
    const uint32_t *__restrict__ p1,
    const uint32_t *__restrict__ p2,
    const double *__restrict__ area_arr,
    const double *__restrict__ delta_phi_per_facet,
    double dl_a1,
    double dl_a2,
    double fl_b0,
    double fl_b1,
    double fl_b2,
    bool reaction_on_reference,
    double gamma_e,
    double *__restrict__ rhs_x,
    double *__restrict__ rhs_y,
    double *__restrict__ rhs_z,
    double *__restrict__ out_torque_g_sq,
    int N)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= N) {
        return;
    }

    const uint32_t begin = node_offsets[i];
    const uint32_t end = node_offsets[i + 1];
    const double w_i = ms_weighted_node_volumes[i];
    if (begin >= end || w_i <= 0.0) {
        if (out_torque_g_sq != nullptr) {
            out_torque_g_sq[i] = 0.0;
        }
        return;
    }

    double qp_x = 0.0, qp_y = 0.0, qp_z = 0.0;
    double pp_x = 0.0, pp_y = 0.0, pp_z = 0.0;
    double qm_x = 0.0, qm_y = 0.0, qm_z = 0.0;
    double pm_x = 0.0, pm_y = 0.0, pm_z = 0.0;

    for (uint32_t idx = begin; idx < end; ++idx) {
        const uint8_t sc = entry_side_corner[idx];
        const uint32_t side = static_cast<uint32_t>(sc >> 2u);
        if (side == 0u && !reaction_on_reference) {
            continue;
        }
        const uint32_t corner = static_cast<uint32_t>(sc & 3u);
        const uint32_t f = entry_facet[idx];
        const double v = delta_phi_per_facet[f];
        const double tau_dl = dl_a1 * v + dl_a2 * v * v;
        const double tau_fl = fl_b0 + fl_b1 * v + fl_b2 * v * v;
        if (tau_dl == 0.0 && tau_fl == 0.0) {
            continue;
        }

        const uint32_t u0 = m0[f], u1 = m1[f], u2 = m2[f];
        const uint32_t v0 = p0[f], v1 = p1[f], v2 = p2[f];
        const double area = area_arr[f];

        for (int q = 0; q < 6; ++q) {
            double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
            dunavant6_bary(q, l0, l1, l2, wt);
            const double wq_area = wt * area;
            const double lam_c = (corner == 0u) ? l0 : ((corner == 1u) ? l1 : l2);
            const double la_dl = lam_c * (wq_area * tau_dl);
            const double la_fl = lam_c * (wq_area * tau_fl);

            if (side == 1u) {
                const double m1x = l0 * mx[u0] + l1 * mx[u1] + l2 * mx[u2];
                const double m1y = l0 * my[u0] + l1 * my[u1] + l2 * my[u2];
                const double m1z = l0 * mz[u0] + l1 * mz[u1] + l2 * mz[u2];
                qp_x += la_dl * m1x;
                qp_y += la_dl * m1y;
                qp_z += la_dl * m1z;
                pp_x += la_fl * m1x;
                pp_y += la_fl * m1y;
                pp_z += la_fl * m1z;
            } else {
                const double m2x = l0 * mx[v0] + l1 * mx[v1] + l2 * mx[v2];
                const double m2y = l0 * my[v0] + l1 * my[v1] + l2 * my[v2];
                const double m2z = l0 * mz[v0] + l1 * mz[v1] + l2 * mz[v2];
                qm_x += la_dl * m2x;
                qm_y += la_dl * m2y;
                qm_z += la_dl * m2z;
                pm_x += la_fl * m2x;
                pm_y += la_fl * m2y;
                pm_z += la_fl * m2z;
            }
        }
    }

    const bool has_plus = (qp_x != 0.0 || qp_y != 0.0 || qp_z != 0.0 ||
                           pp_x != 0.0 || pp_y != 0.0 || pp_z != 0.0);
    const bool has_minus = reaction_on_reference &&
        (qm_x != 0.0 || qm_y != 0.0 || qm_z != 0.0 ||
         pm_x != 0.0 || pm_y != 0.0 || pm_z != 0.0);
    if (!has_plus && !has_minus) {
        if (out_torque_g_sq != nullptr) {
            out_torque_g_sq[i] = 0.0;
        }
        return;
    }

    double mix = mx[i], miy = my[i], miz = mz[i];
    const double m_norm = sqrt(mix * mix + miy * miy + miz * miz);
    if (m_norm <= 1.0e-15 || !isfinite(m_norm)) {
        mix = 0.0;
        miy = 0.0;
        miz = 0.0;
    } else {
        const double inv = 1.0 / m_norm;
        mix *= inv;
        miy *= inv;
        miz *= inv;
    }

    const double scale = gamma_e / w_i;
    double tgx = 0.0, tgy = 0.0, tgz = 0.0;
    if (has_plus) {
        const double mxq_x = miy * qp_z - miz * qp_y;
        const double mxq_y = miz * qp_x - mix * qp_z;
        const double mxq_z = mix * qp_y - miy * qp_x;
        const double mxmxq_x = miy * mxq_z - miz * mxq_y;
        const double mxmxq_y = miz * mxq_x - mix * mxq_z;
        const double mxmxq_z = mix * mxq_y - miy * mxq_x;
        const double mxp_x = miy * pp_z - miz * pp_y;
        const double mxp_y = miz * pp_x - mix * pp_z;
        const double mxp_z = mix * pp_y - miy * pp_x;
        tgx += scale * (mxmxq_x + mxp_x);
        tgy += scale * (mxmxq_y + mxp_y);
        tgz += scale * (mxmxq_z + mxp_z);
    }
    if (has_minus) {
        const double mxq_x = miy * qm_z - miz * qm_y;
        const double mxq_y = miz * qm_x - mix * qm_z;
        const double mxq_z = mix * qm_y - miy * qm_x;
        const double mxmxq_x = miy * mxq_z - miz * mxq_y;
        const double mxmxq_y = miz * mxq_x - mix * mxq_z;
        const double mxmxq_z = mix * mxq_y - miy * mxq_x;
        const double mxp_x = miy * pm_z - miz * pm_y;
        const double mxp_y = miz * pm_x - mix * pm_z;
        const double mxp_z = mix * pm_y - miy * pm_x;
        tgx += scale * (-mxmxq_x + mxp_x);
        tgy += scale * (-mxmxq_y + mxp_y);
        tgz += scale * (-mxmxq_z + mxp_z);
    }

    if (out_torque_g_sq != nullptr) {
        out_torque_g_sq[i] = tgx * tgx + tgy * tgy + tgz * tgz;
    }

    if (rhs_x == nullptr || rhs_y == nullptr || rhs_z == nullptr) {
        return;
    }
    if (magnetic_node_mask != nullptr && magnetic_node_mask[i] == 0u) {
        return;
    }
    if (tgx == 0.0 && tgy == 0.0 && tgz == 0.0) {
        return;
    }

    const double alpha = (alpha_field != nullptr) ? alpha_field[i] : uniform_alpha;
    const double inv_gilbert = 1.0 / (1.0 + alpha * alpha);
    const double mxtg_x = miy * tgz - miz * tgy;
    const double mxtg_y = miz * tgx - mix * tgz;
    const double mxtg_z = mix * tgy - miy * tgx;

    rhs_x[i] += (tgx + alpha * mxtg_x) * inv_gilbert;
    rhs_y[i] += (tgy + alpha * mxtg_y) * inv_gilbert;
    rhs_z[i] += (tgz + alpha * mxtg_z) * inv_gilbert;
}

__global__ void reduce_max_d_stage1_kernel(
    const double *__restrict__ vals,
    double *__restrict__ block_max,
    int N)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    const double v = (i < N) ? vals[i] : 0.0;
    const double bmax = BlockReduce(temp_storage).Reduce(v, cub::Max());
    if (threadIdx.x == 0) {
        block_max[blockIdx.x] = bmax;
    }
}

__global__ void reduce_max_d_stage2_kernel(
    const double *__restrict__ partials,
    int count,
    double *__restrict__ out)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;
    double v = 0.0;
    for (int i = threadIdx.x; i < count; i += kBlockSize) {
        v = fmax(v, partials[i]);
    }
    const double total = BlockReduce(temp_storage).Reduce(v, cub::Max());
    if (threadIdx.x == 0) {
        *out = total;
    }
}

} // namespace

GpuInterfaceSttState::~GpuInterfaceSttState()
{
    release();
}

void GpuInterfaceSttState::release() noexcept
{
    free_dev(d_ms_weighted_node_volumes);
    free_dev(d_node_offsets);
    free_dev(d_entry_facet);
    free_dev(d_entry_side_corner);
    free_dev(d_m0);
    free_dev(d_m1);
    free_dev(d_m2);
    free_dev(d_p0);
    free_dev(d_p1);
    free_dev(d_p2);
    free_dev(d_area);
    free_dev(d_torque_g_sq);
    free_dev(d_reduce_partials);
    free_dev(d_max_torque_sq);
    node_count = 0u;
    facet_count = 0;
    reduce_capacity = 0u;
    total_device_bytes = 0u;
}

bool gpu_interface_stt_initialize(
    const Context &ctx,
    const InterfaceSttRuntimeState &stt,
    std::shared_ptr<GpuInterfaceSttState> &out_state,
    std::string &error)
{
    out_state.reset();
    if (!stt.enabled) {
        return true;
    }
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    const size_t n_facets = stt.plus_facets.size();
    if (n_nodes == 0u || n_facets == 0u ||
        stt.ms_weighted_node_volumes.size() != n_nodes ||
        stt.minus_facets.size() != n_facets ||
        stt.facet_areas_m2.size() != n_facets) {
        error = "GPU interface_stt initialize received inconsistent facet or nodal mass sizes";
        return false;
    }

    auto state = std::make_shared<GpuInterfaceSttState>();
    state->node_count = static_cast<uint64_t>(n_nodes);
    state->facet_count = static_cast<int>(n_facets);
    state->reaction_on_reference = stt.reaction_on_reference;
    state->dl_a1 = stt.dl_a1;
    state->dl_a2 = stt.dl_a2;
    state->fl_b0 = stt.fl_b0;
    state->fl_b1 = stt.fl_b1;
    state->fl_b2 = stt.fl_b2;

    std::vector<uint32_t> m0(n_facets), m1(n_facets), m2(n_facets);
    std::vector<uint32_t> p0(n_facets), p1(n_facets), p2(n_facets);
    std::vector<double> area(n_facets);
    std::vector<uint32_t> offsets(n_nodes + 1u, 0u);
    for (size_t f = 0u; f < n_facets; ++f) {
        m0[f] = stt.minus_facets[f][0];
        m1[f] = stt.minus_facets[f][1];
        m2[f] = stt.minus_facets[f][2];
        p0[f] = stt.plus_facets[f][0];
        p1[f] = stt.plus_facets[f][1];
        p2[f] = stt.plus_facets[f][2];
        area[f] = stt.facet_areas_m2[f];
        for (size_t c = 0u; c < 3u; ++c) {
            offsets[static_cast<size_t>(stt.minus_facets[f][c]) + 1u] += 1u;
            offsets[static_cast<size_t>(stt.plus_facets[f][c]) + 1u] += 1u;
        }
    }
    for (size_t i = 0u; i < n_nodes; ++i) {
        offsets[i + 1u] += offsets[i];
    }
    const size_t total_entries = static_cast<size_t>(offsets.back());
    std::vector<uint32_t> entry_facet(total_entries, 0u);
    std::vector<uint8_t> entry_sc(total_entries, 0u);
    std::vector<uint32_t> cursor = offsets;
    for (size_t f = 0u; f < n_facets; ++f) {
        for (size_t c = 0u; c < 3u; ++c) {
            const uint32_t mu = cursor[stt.minus_facets[f][c]]++;
            entry_facet[mu] = static_cast<uint32_t>(f);
            entry_sc[mu] = static_cast<uint8_t>(c); // side=0 (minus)
            const uint32_t pu = cursor[stt.plus_facets[f][c]]++;
            entry_facet[pu] = static_cast<uint32_t>(f);
            entry_sc[pu] = static_cast<uint8_t>((1u << 2u) | c); // side=1 (plus)
        }
    }

    const size_t blocks = std::max<size_t>(1u, (n_nodes + kBlockSize - 1u) / kBlockSize);
    state->reduce_capacity = blocks;

    if (!alloc_upload(stt.ms_weighted_node_volumes, state->d_ms_weighted_node_volumes,
                      state->total_device_bytes, "upload interface_stt w_ms", error) ||
        !alloc_upload(offsets, state->d_node_offsets,
                      state->total_device_bytes, "upload interface_stt node_offsets", error) ||
        !alloc_upload(entry_facet, state->d_entry_facet,
                      state->total_device_bytes, "upload interface_stt entry_facet", error) ||
        !alloc_upload(entry_sc, state->d_entry_side_corner,
                      state->total_device_bytes, "upload interface_stt entry_sc", error) ||
        !alloc_upload(m0, state->d_m0, state->total_device_bytes, "upload interface_stt m0", error) ||
        !alloc_upload(m1, state->d_m1, state->total_device_bytes, "upload interface_stt m1", error) ||
        !alloc_upload(m2, state->d_m2, state->total_device_bytes, "upload interface_stt m2", error) ||
        !alloc_upload(p0, state->d_p0, state->total_device_bytes, "upload interface_stt p0", error) ||
        !alloc_upload(p1, state->d_p1, state->total_device_bytes, "upload interface_stt p1", error) ||
        !alloc_upload(p2, state->d_p2, state->total_device_bytes, "upload interface_stt p2", error) ||
        !alloc_upload(area, state->d_area, state->total_device_bytes, "upload interface_stt area", error) ||
        !alloc_zero_d(n_nodes, state->d_torque_g_sq, state->total_device_bytes, "alloc interface_stt torque_g_sq", error) ||
        !alloc_zero_d(blocks, state->d_reduce_partials, state->total_device_bytes, "alloc interface_stt partials", error) ||
        !alloc_zero_d(1u, state->d_max_torque_sq, state->total_device_bytes, "alloc interface_stt max_sq", error)) {
        state->release();
        return false;
    }

    out_state = std::move(state);
    return true;
}

bool gpu_interface_stt_refresh_diagnostic(
    const Context &ctx,
    const GpuInterfaceSttState &state,
    const FemGpuComponentField &m,
    const double *d_delta_phi_per_facet,
    cudaStream_t stream,
    std::string &reason)
{
    const int n = static_cast<int>(state.node_count);
    if (n <= 0 || d_delta_phi_per_facet == nullptr) {
        return true;
    }
    const auto &gpu = ctx.gpu_state.device;
    const double gamma_e = ctx.material_fields.material.gyromagnetic_ratio / kMu0Gpu;
    const int blocks = (n + kBlockSize - 1) / kBlockSize;
    interface_stt_rhs_csr_gather_kernel<<<blocks, kBlockSize, 0, stream>>>(
        m.x, m.y, m.z,
        gpu.materials.alpha,
        ctx.material_fields.material.damping,
        gpu.mesh_regions.magnetic_node_mask,
        state.d_ms_weighted_node_volumes,
        state.d_node_offsets,
        state.d_entry_facet,
        state.d_entry_side_corner,
        state.d_m0, state.d_m1, state.d_m2,
        state.d_p0, state.d_p1, state.d_p2,
        state.d_area,
        d_delta_phi_per_facet,
        state.dl_a1, state.dl_a2,
        state.fl_b0, state.fl_b1, state.fl_b2,
        state.reaction_on_reference,
        gamma_e,
        nullptr, nullptr, nullptr,
        state.d_torque_g_sq,
        n);
    return cuda_ok(cudaPeekAtLastError(), "launch GPU interface_stt diagnostic kernel", reason);
}

bool gpu_rk_add_interface_stt_torque(
    Context &ctx,
    const FemGpuComponentField &m,
    FemGpuComponentField &rhs,
    cudaStream_t stream,
    int n,
    std::string &reason)
{
    if (!ctx.tunnel_transport.enabled || !ctx.tunnel_transport.interface_stt_enabled) {
        return true;
    }
    if (n <= 0) {
        return true;
    }
    const auto stt_gpu = gpu_tunnel_transport_interface_stt_state(ctx);
    const double *d_delta_phi = gpu_tunnel_transport_device_delta_phi_ptr(ctx);
    if (stt_gpu == nullptr || d_delta_phi == nullptr) {
        reason = "GPU RK interface_stt requires initialized GPU tunnel transport resources";
        return false;
    }
    const auto &gpu = ctx.gpu_state.device;
    const double gamma_e = ctx.material_fields.material.gyromagnetic_ratio / kMu0Gpu;
    const int blocks = (n + kBlockSize - 1) / kBlockSize;
    interface_stt_rhs_csr_gather_kernel<<<blocks, kBlockSize, 0, stream>>>(
        m.x, m.y, m.z,
        gpu.materials.alpha,
        ctx.material_fields.material.damping,
        gpu.mesh_regions.magnetic_node_mask,
        stt_gpu->d_ms_weighted_node_volumes,
        stt_gpu->d_node_offsets,
        stt_gpu->d_entry_facet,
        stt_gpu->d_entry_side_corner,
        stt_gpu->d_m0, stt_gpu->d_m1, stt_gpu->d_m2,
        stt_gpu->d_p0, stt_gpu->d_p1, stt_gpu->d_p2,
        stt_gpu->d_area,
        d_delta_phi,
        stt_gpu->dl_a1, stt_gpu->dl_a2,
        stt_gpu->fl_b0, stt_gpu->fl_b1, stt_gpu->fl_b2,
        stt_gpu->reaction_on_reference,
        gamma_e,
        rhs.x, rhs.y, rhs.z,
        stt_gpu->d_torque_g_sq,
        n);
    return cuda_ok(cudaPeekAtLastError(), "launch GPU RK interface_stt torque kernel", reason);
}

bool gpu_interface_stt_download_max_torque(
    const GpuInterfaceSttState &state,
    cudaStream_t stream,
    double &out_max_torque_per_s,
    std::string &error)
{
    out_max_torque_per_s = 0.0;
    const int n = static_cast<int>(state.node_count);
    if (n <= 0 || state.d_torque_g_sq == nullptr || state.d_reduce_partials == nullptr ||
        state.d_max_torque_sq == nullptr) {
        return true;
    }
    const int blocks = std::max(1, (n + kBlockSize - 1) / kBlockSize);
    reduce_max_d_stage1_kernel<<<blocks, kBlockSize, 0, stream>>>(
        state.d_torque_g_sq, state.d_reduce_partials, n);
    if (!cuda_ok(cudaPeekAtLastError(), "launch interface_stt max torque stage 1", error)) {
        return false;
    }
    reduce_max_d_stage2_kernel<<<1, kBlockSize, 0, stream>>>(
        state.d_reduce_partials, blocks, state.d_max_torque_sq);
    if (!cuda_ok(cudaPeekAtLastError(), "launch interface_stt max torque stage 2", error)) {
        return false;
    }
    double host_sq = 0.0;
    if (!cuda_ok(cudaStreamSynchronize(stream), "sync interface_stt max torque", error) ||
        !cuda_ok(cudaMemcpy(&host_sq, state.d_max_torque_sq, sizeof(double), cudaMemcpyDeviceToHost),
                 "copy interface_stt max torque", error)) {
        return false;
    }
    out_max_torque_per_s = (host_sq > 0.0 && std::isfinite(host_sq)) ? std::sqrt(host_sq) : 0.0;
    return true;
}

} // namespace fullmag::fem::transport
