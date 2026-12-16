// ── GPU CUDA LLG RHS kernels source contract ──────────────────────────
// This source owns exported FEM CUDA wrappers for the fused LLG RHS and
// per-block RHS max reductions. It does not own RK orchestration, AoS/SoA
// transfer wrappers, Context construction, MFEM runtime lifecycle, interaction
// physics, or C ABI entrypoints.

#include "gpu/cuda/integrators/llg/llg_rhs_kernels.hpp"

#include <cub/cub.cuh>

namespace fullmag::fem {

static constexpr int kBlockSize = 256;

// ── LLG RHS fused kernel ──────────────────────────────────────────────
// Computes dm/dt = -gamma_bar (p m x H + alpha m x (m x H)) per node.
// p=0 when pure damping relaxation disables precession.
// Nonmagnetic nodes receive a zero RHS and are excluded from the metric.
// Also stores per-block max |dm/dt| for later device-side reduction.
__global__ void llg_rhs_fused_kernel(
    const double *__restrict__ mx, const double *__restrict__ my, const double *__restrict__ mz,
    const double *__restrict__ hx, const double *__restrict__ hy, const double *__restrict__ hz,
    double *__restrict__ dmx, double *__restrict__ dmy, double *__restrict__ dmz,
    double *__restrict__ block_max_rhs,
    const uint8_t *__restrict__ magnetic_node_mask,
    const double *__restrict__ alpha_field,
    const double *__restrict__ ms_field,
    double gamma, double uniform_alpha,
    bool use_alpha_field,
    bool precession_enabled,
    bool mask_zero_ms,
    int N)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;

    double local_norm = 0.0;

    if (i < N) {
        if ((magnetic_node_mask != nullptr && magnetic_node_mask[i] == 0u) ||
            (mask_zero_ms && ms_field != nullptr && !(ms_field[i] > 0.0))) {
            dmx[i] = 0.0;
            dmy[i] = 0.0;
            dmz[i] = 0.0;
        } else {
            const double lmx = mx[i], lmy = my[i], lmz = mz[i];
            const double lhx = hx[i], lhy = hy[i], lhz = hz[i];
            const double alpha = use_alpha_field ? alpha_field[i] : uniform_alpha;
            const double gamma_bar = gamma / (1.0 + alpha * alpha);

            // p = m x H
            const double px = lmy * lhz - lmz * lhy;
            const double py = lmz * lhx - lmx * lhz;
            const double pz = lmx * lhy - lmy * lhx;

            // d = m x p = m x (m x H)
            const double dx = lmy * pz - lmz * py;
            const double dy = lmz * px - lmx * pz;
            const double dz = lmx * py - lmy * px;

            const double precession_scale = precession_enabled ? 1.0 : 0.0;
            const double rx = -gamma_bar * (precession_scale * px + alpha * dx);
            const double ry = -gamma_bar * (precession_scale * py + alpha * dy);
            const double rz = -gamma_bar * (precession_scale * pz + alpha * dz);

            dmx[i] = rx;
            dmy[i] = ry;
            dmz[i] = rz;

            if (block_max_rhs != nullptr) {
                local_norm = sqrt(rx * rx + ry * ry + rz * rz);
            }
        }
    }

    if (block_max_rhs == nullptr) {
        return;
    }
    typedef cub::BlockReduce<double, 256> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;
    double block_max = BlockReduce(temp_storage).Reduce(local_norm, cub::Max());

    if (threadIdx.x == 0 && block_max_rhs != nullptr) {
        block_max_rhs[blockIdx.x] = block_max;
    }
}

void fullmag_cuda_llg_rhs_fused(
    const double *mx, const double *my, const double *mz,
    const double *hx, const double *hy, const double *hz,
    double *dmx, double *dmy, double *dmz,
    double *block_max_rhs,
    const uint8_t *magnetic_node_mask,
    const double *alpha_field,
    double gamma, double alpha,
    bool use_alpha_field,
    bool precession_enabled,
    int N, cudaStream_t stream,
    const double *ms_field,
    bool mask_zero_ms)
{
    const int num_blocks = (N + kBlockSize - 1) / kBlockSize;
    llg_rhs_fused_kernel<<<num_blocks, kBlockSize, 0, stream>>>(
        mx, my, mz, hx, hy, hz, dmx, dmy, dmz,
        block_max_rhs, magnetic_node_mask, alpha_field, ms_field,
        gamma, alpha, use_alpha_field, precession_enabled, mask_zero_ms, N);
}

__global__ void rhs_norm_blocks_kernel(
    const double *__restrict__ rx,
    const double *__restrict__ ry,
    const double *__restrict__ rz,
    const uint8_t *__restrict__ active_node_mask,
    double *__restrict__ block_max_rhs,
    int N)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    double local_norm = 0.0;
    if (i < N && (active_node_mask == nullptr || active_node_mask[i] != 0u)) {
        const double lx = rx[i];
        const double ly = ry[i];
        const double lz = rz[i];
        local_norm = sqrt(lx * lx + ly * ly + lz * lz);
    }

    typedef cub::BlockReduce<double, 256> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;
    const double block_max = BlockReduce(temp_storage).Reduce(local_norm, cub::Max());
    if (threadIdx.x == 0 && block_max_rhs != nullptr) {
        block_max_rhs[blockIdx.x] = block_max;
    }
}

void fullmag_cuda_rhs_norm_blocks(
    const double *rx, const double *ry, const double *rz,
    const uint8_t *active_node_mask,
    double *block_max_rhs,
    int N, cudaStream_t stream)
{
    if (block_max_rhs == nullptr) {
        return;
    }
    const int num_blocks = (N + kBlockSize - 1) / kBlockSize;
    rhs_norm_blocks_kernel<<<num_blocks, kBlockSize, 0, stream>>>(
        rx, ry, rz, active_node_mask, block_max_rhs, N);
}

} // namespace fullmag::fem
