// ── GPU CUDA STT kernels source contract ──────────────────────────────
// This source owns Slonczewski CPP and Zhang-Li CIP spin-transfer torque CUDA
// wrappers. It does not own RK orchestration, Context construction, plan import,
// exchange, demag, DMI, thermal, magnetoelastic, or C ABI entrypoints.

#include "gpu/cuda/interactions/stt/stt_kernels.hpp"

#include "gpu/cuda/state/device_memory.hpp"

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cub/cub.cuh>
#include <mutex>
#include <string>
#include <vector>

namespace fullmag::fem {

static constexpr int kBlockSize = 256;
static constexpr double kSttMu0 = 1.2566370614359172953850573533118e-6;
static constexpr double kSttHbar = 1.054571817e-34;
static constexpr double kLegacyElectronCharge = 1.60217662e-19;
static constexpr double kExactElectronCharge = 1.602176634e-19;
static constexpr double kSttMuB = 9.274009994e-24;
static constexpr double kSttGeomEps = 1.0e-30;

namespace {

struct ZhangLiStencilRegistryEntry {
    const FemGpuZhangLiStencilState *owner = nullptr;
    const double *key_nodes_xyz = nullptr;
    const uint32_t *key_elements = nullptr;
    const uint8_t *key_magnetic_element_mask = nullptr;
    const uint8_t *key_active_element_mask = nullptr;
    const double *key_ms = nullptr;
    const double *ignored_rk_scalar_workspace = nullptr;
    uint64_t node_count = 0;
    uint64_t element_count = 0;
    const uint32_t *row_offsets = nullptr;
    const uint32_t *col_indices = nullptr;
    const double *grad_x = nullptr;
    const double *grad_y = nullptr;
    const double *grad_z = nullptr;
};

struct HostStencilTerm {
    uint32_t col;
    double gx;
    double gy;
    double gz;
};

std::mutex g_zhang_li_stencil_mutex;
std::vector<ZhangLiStencilRegistryEntry> g_zhang_li_stencils;
std::atomic<uint64_t> g_zhang_li_csr_launches{0};

bool stt_tetra_gradients_host(
    const double *nodes_xyz,
    uint32_t n0,
    uint32_t n1,
    uint32_t n2,
    uint32_t n3,
    double grads[4][3],
    double &volume)
{
    const double p0x = nodes_xyz[static_cast<size_t>(n0) * 3u + 0u];
    const double p0y = nodes_xyz[static_cast<size_t>(n0) * 3u + 1u];
    const double p0z = nodes_xyz[static_cast<size_t>(n0) * 3u + 2u];
    const double d1x = nodes_xyz[static_cast<size_t>(n1) * 3u + 0u] - p0x;
    const double d1y = nodes_xyz[static_cast<size_t>(n1) * 3u + 1u] - p0y;
    const double d1z = nodes_xyz[static_cast<size_t>(n1) * 3u + 2u] - p0z;
    const double d2x = nodes_xyz[static_cast<size_t>(n2) * 3u + 0u] - p0x;
    const double d2y = nodes_xyz[static_cast<size_t>(n2) * 3u + 1u] - p0y;
    const double d2z = nodes_xyz[static_cast<size_t>(n2) * 3u + 2u] - p0z;
    const double d3x = nodes_xyz[static_cast<size_t>(n3) * 3u + 0u] - p0x;
    const double d3y = nodes_xyz[static_cast<size_t>(n3) * 3u + 1u] - p0y;
    const double d3z = nodes_xyz[static_cast<size_t>(n3) * 3u + 2u] - p0z;

    const double c23x = d2y * d3z - d2z * d3y;
    const double c23y = d2z * d3x - d2x * d3z;
    const double c23z = d2x * d3y - d2y * d3x;
    const double det = d1x * c23x + d1y * c23y + d1z * c23z;
    if (!(std::fabs(det) > kSttGeomEps) || !std::isfinite(det)) {
        volume = 0.0;
        return false;
    }
    volume = std::fabs(det) / 6.0;
    const double inv_det = 1.0 / det;
    grads[1][0] =  (d2y * d3z - d2z * d3y) * inv_det;
    grads[1][1] = -(d2x * d3z - d2z * d3x) * inv_det;
    grads[1][2] =  (d2x * d3y - d2y * d3x) * inv_det;
    grads[2][0] = -(d1y * d3z - d1z * d3y) * inv_det;
    grads[2][1] =  (d1x * d3z - d1z * d3x) * inv_det;
    grads[2][2] = -(d1x * d3y - d1y * d3x) * inv_det;
    grads[3][0] =  (d1y * d2z - d1z * d2y) * inv_det;
    grads[3][1] = -(d1x * d2z - d1z * d2x) * inv_det;
    grads[3][2] =  (d1x * d2y - d1y * d2x) * inv_det;
    for (int dir = 0; dir < 3; ++dir) {
        grads[0][dir] = -(grads[1][dir] + grads[2][dir] + grads[3][dir]);
    }
    return true;
}

void unregister_zhang_li_stencil(const FemGpuZhangLiStencilState *owner)
{
    std::lock_guard<std::mutex> lock(g_zhang_li_stencil_mutex);
    g_zhang_li_stencils.erase(
        std::remove_if(
            g_zhang_li_stencils.begin(),
            g_zhang_li_stencils.end(),
            [owner](const ZhangLiStencilRegistryEntry &entry) {
                return entry.owner == owner;
            }),
        g_zhang_li_stencils.end());
}

bool lookup_zhang_li_stencil(
    const double *nodes_xyz,
    const uint32_t *elements,
    const uint8_t *magnetic_element_mask,
    const uint8_t *active_element_mask,
    const double *ms,
    uint64_t node_count,
    uint64_t element_count,
    ZhangLiStencilRegistryEntry &out)
{
    std::lock_guard<std::mutex> lock(g_zhang_li_stencil_mutex);
    for (const auto &entry : g_zhang_li_stencils) {
        if (entry.key_nodes_xyz == nodes_xyz &&
            entry.key_elements == elements &&
            entry.key_magnetic_element_mask == magnetic_element_mask &&
            entry.key_active_element_mask == active_element_mask &&
            entry.key_ms == ms &&
            entry.node_count == node_count &&
            entry.element_count == element_count) {
            out = entry;
            return true;
        }
    }
    return false;
}

bool cuda_copy_ok(cudaError_t rc, const char *label, std::string &error)
{
    if (rc == cudaSuccess) {
        return true;
    }
    error = std::string(label) + " failed: " + cudaGetErrorString(rc);
    return false;
}

} // namespace

static __device__ double stt_atomic_add_double(double *address, double value)
{
#if __CUDA_ARCH__ < 600
    auto *address_as_ull = reinterpret_cast<unsigned long long int *>(address);
    unsigned long long int old = *address_as_ull;
    unsigned long long int assumed = 0u;
    do {
        assumed = old;
        old = atomicCAS(
            address_as_ull,
            assumed,
            __double_as_longlong(value + __longlong_as_double(assumed)));
    } while (assumed != old);
    return __longlong_as_double(old);
#else
    return atomicAdd(address, value);
#endif
}

static __device__ bool stt_tetra_gradients_device(
    const double *nodes_xyz,
    uint32_t n0,
    uint32_t n1,
    uint32_t n2,
    uint32_t n3,
    double grads[4][3],
    double &volume)
{
    constexpr double kGeomEpsDevice = 1.0e-30;
    const double p0x = nodes_xyz[static_cast<size_t>(n0) * 3u + 0u];
    const double p0y = nodes_xyz[static_cast<size_t>(n0) * 3u + 1u];
    const double p0z = nodes_xyz[static_cast<size_t>(n0) * 3u + 2u];
    const double d1x = nodes_xyz[static_cast<size_t>(n1) * 3u + 0u] - p0x;
    const double d1y = nodes_xyz[static_cast<size_t>(n1) * 3u + 1u] - p0y;
    const double d1z = nodes_xyz[static_cast<size_t>(n1) * 3u + 2u] - p0z;
    const double d2x = nodes_xyz[static_cast<size_t>(n2) * 3u + 0u] - p0x;
    const double d2y = nodes_xyz[static_cast<size_t>(n2) * 3u + 1u] - p0y;
    const double d2z = nodes_xyz[static_cast<size_t>(n2) * 3u + 2u] - p0z;
    const double d3x = nodes_xyz[static_cast<size_t>(n3) * 3u + 0u] - p0x;
    const double d3y = nodes_xyz[static_cast<size_t>(n3) * 3u + 1u] - p0y;
    const double d3z = nodes_xyz[static_cast<size_t>(n3) * 3u + 2u] - p0z;

    const double c23x = d2y * d3z - d2z * d3y;
    const double c23y = d2z * d3x - d2x * d3z;
    const double c23z = d2x * d3y - d2y * d3x;
    const double det = d1x * c23x + d1y * c23y + d1z * c23z;
    if (!(fabs(det) > kGeomEpsDevice) || !isfinite(det)) {
        volume = 0.0;
        return false;
    }
    volume = fabs(det) / 6.0;
    const double inv_det = 1.0 / det;
    grads[1][0] =  (d2y * d3z - d2z * d3y) * inv_det;
    grads[1][1] = -(d2x * d3z - d2z * d3x) * inv_det;
    grads[1][2] =  (d2x * d3y - d2y * d3x) * inv_det;
    grads[2][0] = -(d1y * d3z - d1z * d3y) * inv_det;
    grads[2][1] =  (d1x * d3z - d1z * d3x) * inv_det;
    grads[2][2] = -(d1x * d3y - d1y * d3x) * inv_det;
    grads[3][0] =  (d1y * d2z - d1z * d2y) * inv_det;
    grads[3][1] = -(d1x * d2z - d1z * d2x) * inv_det;
    grads[3][2] =  (d1x * d2y - d1y * d2x) * inv_det;
    for (int dir = 0; dir < 3; ++dir) {
        grads[0][dir] = -(grads[1][dir] + grads[2][dir] + grads[3][dir]);
    }
    return true;
}

template <bool ComputeBlockMax>
__global__ void slonczewski_stt_rhs_kernel(
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ ms,
    const double *__restrict__ alpha,
    const uint8_t *__restrict__ magnetic_node_mask,
    const uint8_t *__restrict__ active_node_mask,
    double *__restrict__ dmx,
    double *__restrict__ dmy,
    double *__restrict__ dmz,
    double *__restrict__ block_max_rhs,
    double prefactor_num,
    double uniform_alpha,
    double degree_lambda_sq,
    double denom_const,
    double denom_slope,
    double epsilon_prime,
    double px,
    double py,
    double pz,
    bool canonical_v2,
    bool torque_active,
    int N)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    const bool active_node = i < N &&
        (magnetic_node_mask == nullptr || magnetic_node_mask[i] != 0u) &&
        (active_node_mask == nullptr || active_node_mask[i] != 0u);
    if constexpr (!ComputeBlockMax) {
        if (!active_node) {
            return;
        }
    }
    double rhs_norm = 0.0;
    if (active_node) {
        const double ms_i = ms[i];
        if (torque_active && ms_i > 0.0) {
            const double alpha_i = alpha != nullptr ? alpha[i] : uniform_alpha;
            const double lmx = mx[i], lmy = my[i], lmz = mz[i];
            const double m_dot_p = lmx * px + lmy * py + lmz * pz;
            const double denominator = denom_const + denom_slope * m_dot_p;
            const double g = denominator != 0.0 ? (degree_lambda_sq / denominator) : 0.0;
            const double prefactor = prefactor_num / ms_i;
            const double inv_gilbert = 1.0 / (1.0 + alpha_i * alpha_i);
            const double damping_like = canonical_v2
                ? prefactor * (g + alpha_i * epsilon_prime) * inv_gilbert
                : prefactor * g * (1.0 + alpha_i * epsilon_prime) * inv_gilbert;
            const double field_like = canonical_v2
                ? prefactor * (epsilon_prime - alpha_i * g) * inv_gilbert
                : prefactor * g * (epsilon_prime - alpha_i) * inv_gilbert;

            const double mxp_x = lmy * pz - lmz * py;
            const double mxp_y = lmz * px - lmx * pz;
            const double mxp_z = lmx * py - lmy * px;
            const double mxmxp_x = lmy * mxp_z - lmz * mxp_y;
            const double mxmxp_y = lmz * mxp_x - lmx * mxp_z;
            const double mxmxp_z = lmx * mxp_y - lmy * mxp_x;

            dmx[i] += damping_like * mxmxp_x + field_like * mxp_x;
            dmy[i] += damping_like * mxmxp_y + field_like * mxp_y;
            dmz[i] += damping_like * mxmxp_z + field_like * mxp_z;
        }
        if constexpr (ComputeBlockMax) {
            const double rx = dmx[i], ry = dmy[i], rz = dmz[i];
            rhs_norm = sqrt(rx * rx + ry * ry + rz * rz);
        }
    }
    if constexpr (ComputeBlockMax) {
        typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
        __shared__ typename BlockReduce::TempStorage temp_storage;
        const double block_max = BlockReduce(temp_storage).Reduce(rhs_norm, cub::Max());
        if (threadIdx.x == 0 && block_max_rhs != nullptr) {
            block_max_rhs[blockIdx.x] = block_max;
        }
    }
}

template <bool ComputeBlockMax>
__global__ void zhang_li_csr_rhs_kernel(
    const uint32_t *__restrict__ row_offsets,
    const uint32_t *__restrict__ col_indices,
    const double *__restrict__ grad_x,
    const double *__restrict__ grad_y,
    const double *__restrict__ grad_z,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ alpha,
    const uint8_t *__restrict__ magnetic_node_mask,
    double *__restrict__ dmx,
    double *__restrict__ dmy,
    double *__restrict__ dmz,
    double *__restrict__ block_max_rhs,
    double jx_scaled,
    double jy_scaled,
    double jz_scaled,
    double beta,
    double direction,
    double uniform_alpha,
    bool torque_active,
    int node_count)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    const bool active_node = i < node_count &&
        (magnetic_node_mask == nullptr || magnetic_node_mask[i] != 0u);
    if constexpr (!ComputeBlockMax) {
        if (!active_node) {
            return;
        }
    }
    double rhs_norm = 0.0;
    if (active_node) {
        if (torque_active) {
            const uint32_t begin = row_offsets[i];
            const uint32_t end = row_offsets[i + 1];
            if (begin < end) {
                double dm_x = 0.0, dm_y = 0.0, dm_z = 0.0;
                for (uint32_t p = begin; p < end; ++p) {
                    const double w =
                        jx_scaled * grad_x[p] + jy_scaled * grad_y[p] + jz_scaled * grad_z[p];
                    const uint32_t col = col_indices[p];
                    dm_x += w * mx[col];
                    dm_y += w * my[col];
                    dm_z += w * mz[col];
                }
                const double lmx = mx[i], lmy = my[i], lmz = mz[i];
                const double alpha_i = alpha != nullptr ? alpha[i] : uniform_alpha;
                const double c_x = lmy * dm_z - lmz * dm_y;
                const double c_y = lmz * dm_x - lmx * dm_z;
                const double c_z = lmx * dm_y - lmy * dm_x;
                const double dc_x = lmy * c_z - lmz * c_y;
                const double dc_y = lmz * c_x - lmx * c_z;
                const double dc_z = lmx * c_y - lmy * c_x;
                const double inv_gilbert = 1.0 / (1.0 + alpha_i * alpha_i);
                const double adiabatic_scale = direction * (1.0 + alpha_i * beta) * inv_gilbert;
                const double cross_scale = direction * (alpha_i - beta) * inv_gilbert;
                dmx[i] += adiabatic_scale * (-dc_x) + cross_scale * c_x;
                dmy[i] += adiabatic_scale * (-dc_y) + cross_scale * c_y;
                dmz[i] += adiabatic_scale * (-dc_z) + cross_scale * c_z;
            }
        }
        if constexpr (ComputeBlockMax) {
            const double rx = dmx[i], ry = dmy[i], rz = dmz[i];
            rhs_norm = sqrt(rx * rx + ry * ry + rz * rz);
        }
    }
    if constexpr (ComputeBlockMax) {
        typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
        __shared__ typename BlockReduce::TempStorage temp_storage;
        const double block_max = BlockReduce(temp_storage).Reduce(rhs_norm, cub::Max());
        if (threadIdx.x == 0 && block_max_rhs != nullptr) {
            block_max_rhs[blockIdx.x] = block_max;
        }
    }
}

__global__ void clear_zhang_li_workspace_kernel(
    double *work_x,
    double *work_y,
    double *work_z,
    double *node_weight,
    int N)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < N) {
        work_x[i] = 0.0;
        work_y[i] = 0.0;
        work_z[i] = 0.0;
        node_weight[i] = 0.0;
    }
}

__global__ void zhang_li_element_rhs_kernel(
    const double *__restrict__ nodes_xyz,
    const uint32_t *__restrict__ elements,
    const uint8_t *__restrict__ magnetic_element_mask,
    const uint8_t *__restrict__ active_element_mask,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ ms,
    const double *__restrict__ alpha,
    double *__restrict__ work_x,
    double *__restrict__ work_y,
    double *__restrict__ work_z,
    double *__restrict__ node_weight,
    double jx_scaled,
    double jy_scaled,
    double jz_scaled,
    double beta,
    double direction,
    double uniform_alpha,
    int element_count)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= element_count ||
        (magnetic_element_mask != nullptr && magnetic_element_mask[e] == 0u) ||
        (active_element_mask != nullptr && active_element_mask[e] == 0u)) {
        return;
    }
    const size_t base = static_cast<size_t>(e) * 4u;
    const uint32_t nodes[4] = {
        elements[base + 0u],
        elements[base + 1u],
        elements[base + 2u],
        elements[base + 3u],
    };
    double grads[4][3];
    double volume = 0.0;
    if (!stt_tetra_gradients_device(nodes_xyz, nodes[0], nodes[1], nodes[2], nodes[3], grads, volume)) {
        return;
    }
    double elem_ms = 0.0;
    for (int local = 0; local < 4; ++local) {
        elem_ms += ms[nodes[local]];
    }
    elem_ms *= 0.25;
    if (!(elem_ms > 0.0)) {
        return;
    }
    const double inv_elem_ms = 1.0 / elem_ms;
    const double ux = jx_scaled * inv_elem_ms;
    const double uy = jy_scaled * inv_elem_ms;
    const double uz = jz_scaled * inv_elem_ms;

    double grad_m[3][3] = {};
    for (int local = 0; local < 4; ++local) {
        const uint32_t node = nodes[local];
        const double m[3] = {mx[node], my[node], mz[node]};
        for (int component = 0; component < 3; ++component) {
            grad_m[component][0] += m[component] * grads[local][0];
            grad_m[component][1] += m[component] * grads[local][1];
            grad_m[component][2] += m[component] * grads[local][2];
        }
    }
    const double dm_x = ux * grad_m[0][0] + uy * grad_m[0][1] + uz * grad_m[0][2];
    const double dm_y = ux * grad_m[1][0] + uy * grad_m[1][1] + uz * grad_m[1][2];
    const double dm_z = ux * grad_m[2][0] + uy * grad_m[2][1] + uz * grad_m[2][2];
    const double nodal_weight = volume * 0.25;
    for (int local = 0; local < 4; ++local) {
        const uint32_t node = nodes[local];
        const double lmx = mx[node];
        const double lmy = my[node];
        const double lmz = mz[node];
        const double alpha_i = alpha != nullptr ? alpha[node] : uniform_alpha;
        const double c_x = lmy * dm_z - lmz * dm_y;
        const double c_y = lmz * dm_x - lmx * dm_z;
        const double c_z = lmx * dm_y - lmy * dm_x;
        const double dc_x = lmy * c_z - lmz * c_y;
        const double dc_y = lmz * c_x - lmx * c_z;
        const double dc_z = lmx * c_y - lmy * c_x;
        const double inv_gilbert = 1.0 / (1.0 + alpha_i * alpha_i);
        const double adiabatic_scale =
            direction * (1.0 + alpha_i * beta) * inv_gilbert;
        const double cross_scale =
            direction * (alpha_i - beta) * inv_gilbert;
        stt_atomic_add_double(
            &work_x[node],
            nodal_weight * (adiabatic_scale * (-dc_x) + cross_scale * c_x));
        stt_atomic_add_double(
            &work_y[node],
            nodal_weight * (adiabatic_scale * (-dc_y) + cross_scale * c_y));
        stt_atomic_add_double(
            &work_z[node],
            nodal_weight * (adiabatic_scale * (-dc_z) + cross_scale * c_z));
        stt_atomic_add_double(&node_weight[node], nodal_weight);
    }
}

template <bool ComputeBlockMax>
__global__ void zhang_li_normalize_add_rhs_kernel(
    const uint8_t *__restrict__ magnetic_node_mask,
    const double *__restrict__ work_x,
    const double *__restrict__ work_y,
    const double *__restrict__ work_z,
    const double *__restrict__ node_weight,
    double *__restrict__ dmx,
    double *__restrict__ dmy,
    double *__restrict__ dmz,
    double *__restrict__ block_max_rhs,
    int N)
{
    constexpr double kGeomEpsDevice = 1.0e-30;
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    const bool active_node = i < N && (magnetic_node_mask == nullptr || magnetic_node_mask[i] != 0u);
    if constexpr (!ComputeBlockMax) {
        if (!active_node) {
            return;
        }
    }
    double rhs_norm = 0.0;
    if (active_node) {
        const double weight = node_weight != nullptr ? node_weight[i] : 0.0;
        if (weight > kGeomEpsDevice) {
            const double inv_weight = 1.0 / weight;
            dmx[i] += work_x[i] * inv_weight;
            dmy[i] += work_y[i] * inv_weight;
            dmz[i] += work_z[i] * inv_weight;
        }
        if constexpr (ComputeBlockMax) {
            const double rx = dmx[i], ry = dmy[i], rz = dmz[i];
            rhs_norm = sqrt(rx * rx + ry * ry + rz * rz);
        }
    }
    if constexpr (ComputeBlockMax) {
        typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
        __shared__ typename BlockReduce::TempStorage temp_storage;
        const double block_max = BlockReduce(temp_storage).Reduce(rhs_norm, cub::Max());
        if (threadIdx.x == 0 && block_max_rhs != nullptr) {
            block_max_rhs[blockIdx.x] = block_max;
        }
    }
}

bool fullmag_cuda_zhang_li_stencil_build(
    FemGpuZhangLiStencilState &stencil,
    uint64_t &lifecycle_device_bytes,
    const double *d_nodes_xyz,
    const uint32_t *d_elements,
    const uint8_t *d_magnetic_element_mask,
    const uint8_t *d_active_element_mask,
    const double *d_ms,
    const double *ignored_rk_scalar_workspace,
    uint64_t node_count,
    uint64_t element_count,
    std::string &error)
{
    fullmag_cuda_zhang_li_stencil_destroy(stencil, lifecycle_device_bytes);
    if (node_count == 0 || element_count == 0 ||
        d_nodes_xyz == nullptr || d_elements == nullptr || d_ms == nullptr) {
        return true;
    }

    std::vector<double> h_nodes_xyz(static_cast<size_t>(node_count) * 3u);
    std::vector<uint32_t> h_elements(static_cast<size_t>(element_count) * 4u);
    std::vector<uint8_t> h_mag_mask;
    std::vector<uint8_t> h_active_mask;
    std::vector<double> h_ms(static_cast<size_t>(node_count));

    if (!cuda_copy_ok(
            cudaMemcpy(
                h_nodes_xyz.data(),
                d_nodes_xyz,
                h_nodes_xyz.size() * sizeof(double),
                cudaMemcpyDeviceToHost),
            "copy Zhang-Li stencil nodes_xyz",
            error) ||
        !cuda_copy_ok(
            cudaMemcpy(
                h_elements.data(),
                d_elements,
                h_elements.size() * sizeof(uint32_t),
                cudaMemcpyDeviceToHost),
            "copy Zhang-Li stencil elements",
            error) ||
        !cuda_copy_ok(
            cudaMemcpy(
                h_ms.data(),
                d_ms,
                h_ms.size() * sizeof(double),
                cudaMemcpyDeviceToHost),
            "copy Zhang-Li stencil Ms",
            error)) {
        return false;
    }
    if (d_magnetic_element_mask != nullptr) {
        h_mag_mask.resize(static_cast<size_t>(element_count));
        if (!cuda_copy_ok(
                cudaMemcpy(
                    h_mag_mask.data(),
                    d_magnetic_element_mask,
                    h_mag_mask.size() * sizeof(uint8_t),
                    cudaMemcpyDeviceToHost),
                "copy Zhang-Li stencil magnetic_element_mask",
                error)) {
            return false;
        }
    }
    if (d_active_element_mask != nullptr) {
        h_active_mask.resize(static_cast<size_t>(element_count));
        if (!cuda_copy_ok(
                cudaMemcpy(
                    h_active_mask.data(),
                    d_active_element_mask,
                    h_active_mask.size() * sizeof(uint8_t),
                    cudaMemcpyDeviceToHost),
                "copy Zhang-Li stencil active_element_mask",
                error)) {
            return false;
        }
    }

    std::vector<double> h_node_weight(static_cast<size_t>(node_count), 0.0);
    std::vector<std::vector<HostStencilTerm>> rows(static_cast<size_t>(node_count));

    for (uint64_t e = 0; e < element_count; ++e) {
        if (!h_mag_mask.empty() && h_mag_mask[static_cast<size_t>(e)] == 0u) {
            continue;
        }
        if (!h_active_mask.empty() && h_active_mask[static_cast<size_t>(e)] == 0u) {
            continue;
        }
        const size_t base = static_cast<size_t>(e) * 4u;
        const uint32_t nodes[4] = {
            h_elements[base + 0u],
            h_elements[base + 1u],
            h_elements[base + 2u],
            h_elements[base + 3u],
        };
        if (nodes[0] >= node_count || nodes[1] >= node_count ||
            nodes[2] >= node_count || nodes[3] >= node_count) {
            error = "Zhang-Li stencil build encountered out-of-range element vertex index";
            return false;
        }
        double grads[4][3];
        double volume = 0.0;
        if (!stt_tetra_gradients_host(
                h_nodes_xyz.data(), nodes[0], nodes[1], nodes[2], nodes[3], grads, volume)) {
            continue;
        }
        double elem_ms = 0.0;
        for (int local = 0; local < 4; ++local) {
            elem_ms += h_ms[nodes[local]];
        }
        elem_ms *= 0.25;
        if (!(elem_ms > 0.0)) {
            continue;
        }
        const double nodal_weight = volume * 0.25;
        const double weight_over_ms = nodal_weight / elem_ms;
        for (int a = 0; a < 4; ++a) {
            const uint32_t row = nodes[a];
            h_node_weight[row] += nodal_weight;
            auto &entries = rows[row];
            for (int b = 0; b < 4; ++b) {
                entries.push_back({
                    nodes[b],
                    weight_over_ms * grads[b][0],
                    weight_over_ms * grads[b][1],
                    weight_over_ms * grads[b][2],
                });
            }
        }
    }

    std::vector<uint32_t> h_row_offsets(static_cast<size_t>(node_count) + 1u, 0u);
    std::vector<uint32_t> h_col_indices;
    std::vector<double> h_grad_x;
    std::vector<double> h_grad_y;
    std::vector<double> h_grad_z;
    for (size_t i = 0; i < static_cast<size_t>(node_count); ++i) {
        h_row_offsets[i] = static_cast<uint32_t>(h_col_indices.size());
        const double total_weight = h_node_weight[i];
        auto &entries = rows[i];
        if (!(total_weight > kSttGeomEps) || entries.empty()) {
            continue;
        }
        const double inv_w = 1.0 / total_weight;
        std::sort(
            entries.begin(),
            entries.end(),
            [](const HostStencilTerm &lhs, const HostStencilTerm &rhs) {
                return lhs.col < rhs.col;
            });
        size_t idx = 0;
        while (idx < entries.size()) {
            const uint32_t col = entries[idx].col;
            double gx = 0.0;
            double gy = 0.0;
            double gz = 0.0;
            while (idx < entries.size() && entries[idx].col == col) {
                gx += entries[idx].gx;
                gy += entries[idx].gy;
                gz += entries[idx].gz;
                ++idx;
            }
            h_col_indices.push_back(col);
            h_grad_x.push_back(gx * inv_w);
            h_grad_y.push_back(gy * inv_w);
            h_grad_z.push_back(gz * inv_w);
        }
    }
    h_row_offsets[static_cast<size_t>(node_count)] =
        static_cast<uint32_t>(h_col_indices.size());

    const uint64_t nnz = static_cast<uint64_t>(h_col_indices.size());
    uint32_t *d_row_offsets = nullptr;
    uint32_t *d_col_indices = nullptr;
    double *d_grad_x = nullptr;
    double *d_grad_y = nullptr;
    double *d_grad_z = nullptr;
    uint64_t stencil_bytes = 0;

    auto cleanup = [&]() {
        gpu_device_free_u32(d_row_offsets);
        gpu_device_free_u32(d_col_indices);
        gpu_device_free_double(d_grad_x);
        gpu_device_free_double(d_grad_y);
        gpu_device_free_double(d_grad_z);
    };

    if (!gpu_device_allocate_u32(
            d_row_offsets, node_count + 1u, stencil_bytes, error)) {
        cleanup();
        return false;
    }
    if (!cuda_copy_ok(
            cudaMemcpy(
                d_row_offsets,
                h_row_offsets.data(),
                h_row_offsets.size() * sizeof(uint32_t),
                cudaMemcpyHostToDevice),
            "upload Zhang-Li stencil row_offsets",
            error)) {
        cleanup();
        return false;
    }

    if (nnz > 0) {
        if (!gpu_device_allocate_u32(d_col_indices, nnz, stencil_bytes, error) ||
            !gpu_device_allocate_double(d_grad_x, nnz, stencil_bytes, error) ||
            !gpu_device_allocate_double(d_grad_y, nnz, stencil_bytes, error) ||
            !gpu_device_allocate_double(d_grad_z, nnz, stencil_bytes, error)) {
            cleanup();
            return false;
        }
        if (!cuda_copy_ok(
                cudaMemcpy(
                    d_col_indices,
                    h_col_indices.data(),
                    h_col_indices.size() * sizeof(uint32_t),
                    cudaMemcpyHostToDevice),
                "upload Zhang-Li stencil col_indices",
                error) ||
            !cuda_copy_ok(
                cudaMemcpy(
                    d_grad_x,
                    h_grad_x.data(),
                    h_grad_x.size() * sizeof(double),
                    cudaMemcpyHostToDevice),
                "upload Zhang-Li stencil grad_x",
                error) ||
            !cuda_copy_ok(
                cudaMemcpy(
                    d_grad_y,
                    h_grad_y.data(),
                    h_grad_y.size() * sizeof(double),
                    cudaMemcpyHostToDevice),
                "upload Zhang-Li stencil grad_y",
                error) ||
            !cuda_copy_ok(
                cudaMemcpy(
                    d_grad_z,
                    h_grad_z.data(),
                    h_grad_z.size() * sizeof(double),
                    cudaMemcpyHostToDevice),
                "upload Zhang-Li stencil grad_z",
                error)) {
            cleanup();
            return false;
        }
    }

    stencil.row_offsets = d_row_offsets;
    stencil.col_indices = d_col_indices;
    stencil.grad_x = d_grad_x;
    stencil.grad_y = d_grad_y;
    stencil.grad_z = d_grad_z;
    stencil.node_count = node_count;
    stencil.element_count = element_count;
    stencil.nnz = nnz;
    stencil.device_bytes = stencil_bytes;
    stencil.ready = true;
    stencil.key_nodes_xyz = d_nodes_xyz;
    stencil.key_elements = d_elements;
    stencil.key_magnetic_element_mask = d_magnetic_element_mask;
    stencil.key_active_element_mask = d_active_element_mask;
    stencil.key_ms = d_ms;
    stencil.ignored_rk_scalar_workspace = ignored_rk_scalar_workspace;
    lifecycle_device_bytes += stencil_bytes;

    ZhangLiStencilRegistryEntry entry{};
    entry.owner = &stencil;
    entry.key_nodes_xyz = d_nodes_xyz;
    entry.key_elements = d_elements;
    entry.key_magnetic_element_mask = d_magnetic_element_mask;
    entry.key_active_element_mask = d_active_element_mask;
    entry.key_ms = d_ms;
    entry.ignored_rk_scalar_workspace = ignored_rk_scalar_workspace;
    entry.node_count = node_count;
    entry.element_count = element_count;
    entry.row_offsets = d_row_offsets;
    entry.col_indices = d_col_indices;
    entry.grad_x = d_grad_x;
    entry.grad_y = d_grad_y;
    entry.grad_z = d_grad_z;

    {
        std::lock_guard<std::mutex> lock(g_zhang_li_stencil_mutex);
        g_zhang_li_stencils.erase(
            std::remove_if(
                g_zhang_li_stencils.begin(),
                g_zhang_li_stencils.end(),
                [&](const ZhangLiStencilRegistryEntry &existing) {
                    return existing.owner == &stencil ||
                        (existing.key_nodes_xyz == d_nodes_xyz &&
                         existing.key_elements == d_elements &&
                         existing.key_magnetic_element_mask == d_magnetic_element_mask &&
                         existing.key_active_element_mask == d_active_element_mask &&
                         existing.key_ms == d_ms &&
                         existing.node_count == node_count &&
                         existing.element_count == element_count);
                }),
            g_zhang_li_stencils.end());
        g_zhang_li_stencils.push_back(entry);
    }
    return true;
}

void fullmag_cuda_zhang_li_stencil_destroy(
    FemGpuZhangLiStencilState &stencil,
    uint64_t &lifecycle_device_bytes)
{
    unregister_zhang_li_stencil(&stencil);
    gpu_device_free_u32(stencil.row_offsets);
    gpu_device_free_u32(stencil.col_indices);
    gpu_device_free_double(stencil.grad_x);
    gpu_device_free_double(stencil.grad_y);
    gpu_device_free_double(stencil.grad_z);
    if (stencil.device_bytes <= lifecycle_device_bytes) {
        lifecycle_device_bytes -= stencil.device_bytes;
    } else {
        lifecycle_device_bytes = 0;
    }
    stencil = {};
}

uint64_t fullmag_cuda_zhang_li_csr_launch_count()
{
    return g_zhang_li_csr_launches.load(std::memory_order_relaxed);
}

void fullmag_cuda_zhang_li_reset_csr_launch_count()
{
    g_zhang_li_csr_launches.store(0u, std::memory_order_relaxed);
}

void fullmag_cuda_add_slonczewski_stt_rhs(
    const double *mx,
    const double *my,
    const double *mz,
    const double *ms,
    const double *alpha,
    const uint8_t *magnetic_node_mask,
    const uint8_t *active_node_mask,
    double *dmx,
    double *dmy,
    double *dmz,
    double *block_max_rhs,
    double current_density_x,
    double current_density_y,
    double current_density_z,
    double current_sign,
    double gamma_mu0,
    double uniform_alpha,
    double free_layer_thickness,
    double degree,
    double lambda,
    double epsilon_prime,
    double px,
    double py,
    double pz,
    double stack_normal_x,
    double stack_normal_y,
    double stack_normal_z,
    uint32_t formula_version,
    int N,
    cudaStream_t stream)
{
    if (N <= 0) {
        return;
    }
    const bool canonical_v2 =
        formula_version == FULLMAG_FEM_STT_FORMULA_SLONCZEWSKI_V2;
    const double current_density_mag = std::sqrt(
        current_density_x * current_density_x +
        current_density_y * current_density_y +
        current_density_z * current_density_z);
    const double signed_current = canonical_v2
        ? (current_density_x * stack_normal_x +
           current_density_y * stack_normal_y +
           current_density_z * stack_normal_z)
        : (current_sign * current_density_mag);
    const bool torque_active = (signed_current != 0.0 && free_layer_thickness > 0.0);
    if (!torque_active && block_max_rhs == nullptr) {
        return;
    }
    const double prefactor_num = torque_active
        ? (signed_current * kSttHbar * gamma_mu0) /
            ((canonical_v2 ? 1.0 : 2.0) *
             (canonical_v2 ? kExactElectronCharge : kLegacyElectronCharge) *
             kSttMu0 * free_layer_thickness)
        : 0.0;
    const double lambda_sq = lambda * lambda;
    const double degree_lambda_sq = degree * lambda_sq;
    const double denom_const = lambda_sq + 1.0;
    const double denom_slope = lambda_sq - 1.0;

    const int num_blocks = (N + kBlockSize - 1) / kBlockSize;
    if (block_max_rhs != nullptr) {
        slonczewski_stt_rhs_kernel<true><<<num_blocks, kBlockSize, 0, stream>>>(
            mx, my, mz, ms, alpha, magnetic_node_mask, active_node_mask,
            dmx, dmy, dmz, block_max_rhs, prefactor_num, uniform_alpha,
            degree_lambda_sq, denom_const, denom_slope, epsilon_prime,
            px, py, pz, canonical_v2, torque_active, N);
    } else {
        slonczewski_stt_rhs_kernel<false><<<num_blocks, kBlockSize, 0, stream>>>(
            mx, my, mz, ms, alpha, magnetic_node_mask, active_node_mask,
            dmx, dmy, dmz, nullptr, prefactor_num, uniform_alpha,
            degree_lambda_sq, denom_const, denom_slope, epsilon_prime,
            px, py, pz, canonical_v2, torque_active, N);
    }
}

void fullmag_cuda_add_zhang_li_stt_rhs(
    const double *nodes_xyz,
    const uint32_t *elements,
    const uint8_t *magnetic_element_mask,
    const uint8_t *active_element_mask,
    const double *mx,
    const double *my,
    const double *mz,
    const double *ms,
    const double *alpha,
    const uint8_t *magnetic_node_mask,
    double *work_x,
    double *work_y,
    double *work_z,
    double *node_weight,
    double *dmx,
    double *dmy,
    double *dmz,
    double *block_max_rhs,
    double current_x,
    double current_y,
    double current_z,
    double degree,
    double beta,
    double lande_g,
    uint32_t formula_version,
    double uniform_alpha,
    int element_count,
    int node_count,
    cudaStream_t stream)
{
    if (node_count <= 0) {
        return;
    }
    const bool canonical_v1 =
        formula_version == FULLMAG_FEM_STT_FORMULA_ZHANG_LI_V1;
    const bool canonical_v2 =
        formula_version == FULLMAG_FEM_STT_FORMULA_ZHANG_LI_V2;
    const double drift_scalar = (canonical_v1 || canonical_v2)
        ? (lande_g * kSttMuB * degree) / (2.0 * kExactElectronCharge)
        : (degree * kSttMuB) / (kLegacyElectronCharge * (1.0 + beta * beta));
    const double jx_scaled = current_x * drift_scalar;
    const double jy_scaled = current_y * drift_scalar;
    const double jz_scaled = current_z * drift_scalar;
    const double direction = canonical_v1 ? -1.0 : 1.0;
    const bool torque_active =
        (jx_scaled != 0.0 || jy_scaled != 0.0 || jz_scaled != 0.0) &&
        element_count > 0;

    const int node_blocks = (node_count + kBlockSize - 1) / kBlockSize;

    ZhangLiStencilRegistryEntry stencil{};
    if (element_count > 0 &&
        lookup_zhang_li_stencil(
            nodes_xyz,
            elements,
            magnetic_element_mask,
            active_element_mask,
            ms,
            static_cast<uint64_t>(node_count),
            static_cast<uint64_t>(element_count),
            stencil)) {
        const bool compute_block_max =
            block_max_rhs != nullptr &&
            block_max_rhs != stencil.ignored_rk_scalar_workspace;
        if (!torque_active && !compute_block_max) {
            return;
        }
        g_zhang_li_csr_launches.fetch_add(1u, std::memory_order_relaxed);
        if (compute_block_max) {
            zhang_li_csr_rhs_kernel<true><<<node_blocks, kBlockSize, 0, stream>>>(
                stencil.row_offsets, stencil.col_indices,
                stencil.grad_x, stencil.grad_y, stencil.grad_z,
                mx, my, mz, alpha, magnetic_node_mask, dmx, dmy, dmz, block_max_rhs,
                jx_scaled, jy_scaled, jz_scaled, beta, direction, uniform_alpha,
                torque_active, node_count);
        } else {
            zhang_li_csr_rhs_kernel<false><<<node_blocks, kBlockSize, 0, stream>>>(
                stencil.row_offsets, stencil.col_indices,
                stencil.grad_x, stencil.grad_y, stencil.grad_z,
                mx, my, mz, alpha, magnetic_node_mask, dmx, dmy, dmz, nullptr,
                jx_scaled, jy_scaled, jz_scaled, beta, direction, uniform_alpha,
                torque_active, node_count);
        }
        return;
    }

    const bool compute_block_max = (block_max_rhs != nullptr);
    if (!torque_active && !compute_block_max) {
        return;
    }
    if (torque_active) {
        clear_zhang_li_workspace_kernel<<<node_blocks, kBlockSize, 0, stream>>>(
            work_x, work_y, work_z, node_weight, node_count);
        const int element_blocks = (element_count + kBlockSize - 1) / kBlockSize;
        zhang_li_element_rhs_kernel<<<element_blocks, kBlockSize, 0, stream>>>(
            nodes_xyz, elements, magnetic_element_mask, active_element_mask,
            mx, my, mz, ms, alpha, work_x, work_y, work_z, node_weight,
            jx_scaled, jy_scaled, jz_scaled, beta, direction, uniform_alpha,
            element_count);
    }
    const double *normalize_weight = torque_active ? node_weight : nullptr;
    if (compute_block_max) {
        zhang_li_normalize_add_rhs_kernel<true><<<node_blocks, kBlockSize, 0, stream>>>(
            magnetic_node_mask, work_x, work_y, work_z, normalize_weight,
            dmx, dmy, dmz, block_max_rhs, node_count);
    } else {
        zhang_li_normalize_add_rhs_kernel<false><<<node_blocks, kBlockSize, 0, stream>>>(
            magnetic_node_mask, work_x, work_y, work_z, normalize_weight,
            dmx, dmy, dmz, nullptr, node_count);
    }
}

} // namespace fullmag::fem
