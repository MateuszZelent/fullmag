// ── GPU CUDA FP64 Brillouin-Landau LLB kernels source contract ────────
// This source owns device-resident FP64 kernels for Brillouin-Landau LLB
// longitudinal field accumulation and singularity-free R^3 LLB RHS evaluation
// (including optional Evans FDT stochastic noise) sharing core/llb_math.hpp
// verbatim with FEM CPU. It does not own RK orchestration, Context setup,
// or C ABI entrypoints.

#include "gpu/cuda/integrators/rk/rk_llb_fp64.hpp"

#include "core/llb_math.hpp"

#include <cub/cub.cuh>

namespace fullmag::fem {

namespace {

constexpr int kBlockSize = 256;

__global__ void llb_add_longitudinal_field_kernel(
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    double *__restrict__ h_eff_x,
    double *__restrict__ h_eff_y,
    double *__restrict__ h_eff_z,
    const uint8_t *__restrict__ magnetic_node_mask,
    const double *__restrict__ ms_field,
    const double *__restrict__ tc_field,
    double uniform_tc_k,
    double temperature_k,
    double spin_s,
    double mu_at_j_per_t,
    bool mask_zero_ms,
    int N)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= N) {
        return;
    }
    if (magnetic_node_mask != nullptr && magnetic_node_mask[i] == 0u) {
        return;
    }
    if (mask_zero_ms && ms_field != nullptr && !(ms_field[i] > 0.0)) {
        return;
    }
    const double lmx = mx[i];
    const double lmy = my[i];
    const double lmz = mz[i];
    const double m_norm = sqrt(lmx * lmx + lmy * lmy + lmz * lmz);
    const double tc_i = (tc_field != nullptr) ? tc_field[i] : uniform_tc_k;
    const double coeff = llb_math::longitudinal_field_coeff(
        spin_s,
        mu_at_j_per_t,
        temperature_k,
        tc_i,
        m_norm);
    h_eff_x[i] += coeff * lmx;
    h_eff_y[i] += coeff * lmy;
    h_eff_z[i] += coeff * lmz;
}

__global__ void llb_rhs_fused_kernel(
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ hx,
    const double *__restrict__ hy,
    const double *__restrict__ hz,
    double *__restrict__ dmx,
    double *__restrict__ dmy,
    double *__restrict__ dmz,
    double *__restrict__ block_max_rhs,
    const uint8_t *__restrict__ magnetic_node_mask,
    const double *__restrict__ ms_field,
    const double *__restrict__ tc_field,
    const double *__restrict__ node_volumes,
    const uint32_t *__restrict__ periodic_reduced_node,
    double uniform_tc_k,
    double gamma0,
    double lambda_damp,
    double temperature_k,
    double m_reg,
    double dt_seconds,
    uint64_t thermal_seed,
    uint64_t step_index,
    bool precession_enabled,
    bool enable_thermal_noise,
    bool mask_zero_ms,
    int N)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    double local_norm = 0.0;

    if (i < N) {
        const double ms_i = (ms_field != nullptr) ? ms_field[i] : 0.0;
        if ((magnetic_node_mask != nullptr && magnetic_node_mask[i] == 0u) ||
            (mask_zero_ms && ms_field != nullptr && !(ms_i > 0.0))) {
            dmx[i] = 0.0;
            dmy[i] = 0.0;
            dmz[i] = 0.0;
        } else {
            const double tc_i = (tc_field != nullptr) ? tc_field[i] : uniform_tc_k;
            const double vol_i = (node_volumes != nullptr) ? node_volumes[i] : 0.0;
            const uint64_t noise_key = (periodic_reduced_node != nullptr)
                ? static_cast<uint64_t>(periodic_reduced_node[i])
                : static_cast<uint64_t>(i);
            double rx = 0.0;
            double ry = 0.0;
            double rz = 0.0;
            llb_math::evaluate_llb_node_rhs(
                mx[i], my[i], mz[i],
                hx[i], hy[i], hz[i],
                gamma0,
                lambda_damp,
                temperature_k,
                tc_i,
                m_reg,
                precession_enabled,
                enable_thermal_noise,
                ms_i,
                vol_i,
                dt_seconds,
                thermal_seed,
                step_index,
                noise_key,
                rx, ry, rz);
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
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;
    const double block_max = BlockReduce(temp_storage).Reduce(local_norm, cub::Max());
    if (threadIdx.x == 0) {
        block_max_rhs[blockIdx.x] = block_max;
    }
}

} // namespace

void fullmag_cuda_llb_add_longitudinal_field(
    const double *mx,
    const double *my,
    const double *mz,
    double *h_eff_x,
    double *h_eff_y,
    double *h_eff_z,
    const uint8_t *magnetic_node_mask,
    const double *ms_field,
    const double *tc_field,
    double uniform_tc_k,
    double temperature_k,
    double spin_s,
    double mu_at_j_per_t,
    bool mask_zero_ms,
    int N,
    cudaStream_t stream)
{
    if (N <= 0) {
        return;
    }
    const int num_blocks = (N + kBlockSize - 1) / kBlockSize;
    llb_add_longitudinal_field_kernel<<<num_blocks, kBlockSize, 0, stream>>>(
        mx, my, mz,
        h_eff_x, h_eff_y, h_eff_z,
        magnetic_node_mask,
        ms_field,
        tc_field,
        uniform_tc_k,
        temperature_k,
        spin_s,
        mu_at_j_per_t,
        mask_zero_ms,
        N);
}

void fullmag_cuda_llb_rhs_fused(
    const double *mx,
    const double *my,
    const double *mz,
    const double *hx,
    const double *hy,
    const double *hz,
    double *dmx,
    double *dmy,
    double *dmz,
    double *block_max_rhs,
    const uint8_t *magnetic_node_mask,
    const double *ms_field,
    const double *tc_field,
    const double *node_volumes,
    const uint32_t *periodic_reduced_node,
    double uniform_tc_k,
    double gamma0,
    double lambda_damp,
    double temperature_k,
    double m_reg,
    double dt_seconds,
    uint64_t thermal_seed,
    uint64_t step_index,
    bool precession_enabled,
    bool enable_thermal_noise,
    bool mask_zero_ms,
    int N,
    cudaStream_t stream)
{
    if (N <= 0) {
        return;
    }
    const int num_blocks = (N + kBlockSize - 1) / kBlockSize;
    llb_rhs_fused_kernel<<<num_blocks, kBlockSize, 0, stream>>>(
        mx, my, mz,
        hx, hy, hz,
        dmx, dmy, dmz,
        block_max_rhs,
        magnetic_node_mask,
        ms_field,
        tc_field,
        node_volumes,
        periodic_reduced_node,
        uniform_tc_k,
        gamma0,
        lambda_damp,
        temperature_k,
        m_reg,
        dt_seconds,
        thermal_seed,
        step_index,
        precession_enabled,
        enable_thermal_noise,
        mask_zero_ms,
        N);
}

} // namespace fullmag::fem
