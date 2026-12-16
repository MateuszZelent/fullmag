#pragma once

/*
 * GPU CUDA FP64 Brillouin-Landau LLB kernels module header.
 *
 * Declares exported FEM CUDA FP64 wrappers for:
 * 1) Brillouin-Landau longitudinal field accumulation H_parallel(m, T, Tc(r))
 * 2) Singularity-free R^3 LLB RHS evaluation (with optional Evans FDT thermal noise)
 *    and per-block max |dm/dt| reduction.
 */

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#include <cstdint>

namespace fullmag::fem {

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
    cudaStream_t stream = nullptr);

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
    cudaStream_t stream = nullptr);

} // namespace fullmag::fem
#endif
