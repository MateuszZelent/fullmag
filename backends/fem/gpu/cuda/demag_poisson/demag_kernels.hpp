/*
 * GPU CUDA demag kernels module header.
 *
 * Declares exported FEM CUDA wrappers used by the strict device Poisson demag
 * stage for RHS assembly, scalar-potential recovery, and demag energy blocks.
 */
#pragma once

#include <cstdint>

namespace fullmag::fem {

inline constexpr int kDemagValidationNormMaxBlocks = 256;
inline constexpr int kDemagValidationNormBlockSize = 256;

/// Preallocated fixed-size device/host buffers for fused pair-norm certification.
struct GpuValidationNormScratch {
    void *d_partials = nullptr;
    double *d_out_norms = nullptr;
    double *h_norms = nullptr;
    bool host_pinned = false;
};

} // namespace fullmag::fem

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>

namespace fullmag::fem {

/// Allocates fixed-size device/host buffers for fused pair-norm certification.
cudaError_t fullmag_cuda_demag_validation_scratch_init(
    GpuValidationNormScratch &scratch);

/// Idempotently releases device/host buffers owned by `scratch`.
void fullmag_cuda_demag_validation_scratch_destroy(
    GpuValidationNormScratch &scratch);

/// Multi-block overflow-safe scaled L2 norm for `rhs_values` and optional
/// `residual_values` (when non-null) using one async D2H and one stream sync.
cudaError_t fullmag_cuda_demag_validation_norm_pair(
    const double *rhs_values,
    const double *residual_values,
    int rows,
    GpuValidationNormScratch &scratch,
    double &rhs_norm,
    double &residual_norm,
    cudaStream_t stream);

/// Scaled local L2 norm. The scalar scratch may alias values[0].
cudaError_t fullmag_cuda_demag_validation_norm(
    const double *values,
    int rows,
    double *device_scalar,
    double &norm,
    cudaStream_t stream);

cudaError_t demag_scale_residual_fp32(
    const double *residual, float *rhs, int rows, int exponent, cudaStream_t stream);

cudaError_t demag_subtract_correction_fp64(
    const float *correction, double *solution, int rows, int exponent, cudaStream_t stream);

/// Device Poisson demag RHS: b = Bx mx + By my + Bz mz.
void fullmag_cuda_demag_rhs_csr(
    const uint32_t *csr_row_offsets,
    const uint32_t *csr_col_indices,
    const double *csr_values_x,
    const double *csr_values_y,
    const double *csr_values_z,
    const double *mx,
    const double *my,
    const double *mz,
    double *rhs,
    int rows,
    cudaStream_t stream = nullptr);

/// Device Poisson demag recovery: h_component = G_component u.
void fullmag_cuda_demag_recovery_csr(
    const uint32_t *csr_row_offsets,
    const uint32_t *csr_col_indices,
    const double *csr_values,
    const double *u,
    const uint8_t *magnetic_node_mask,
    double *h_component,
    int rows,
    cudaStream_t stream = nullptr);

/// Device Poisson demag recovery for three components sharing one CSR pattern.
/// The value arrays may differ; only row offsets and column indices are shared.
void fullmag_cuda_demag_recovery_xyz_csr(
    const uint32_t *csr_row_offsets,
    const uint32_t *csr_col_indices,
    const double *csr_values_x,
    const double *csr_values_y,
    const double *csr_values_z,
    const double *u,
    const uint8_t *magnetic_node_mask,
    double *h_x,
    double *h_y,
    double *h_z,
    int rows,
    cudaStream_t stream = nullptr);

/// Lift reduced periodic scalar potential to full nodal scalar potential.
void fullmag_cuda_lift_periodic_reduced_scalar_to_full(
    const double *reduced_values,
    const uint32_t *periodic_reduced_node,
    double *full_values,
    int rows,
    cudaStream_t stream = nullptr);

/// Per-block demag energy partials:
/// -0.5 * mu0 * Ms_i * (m_i . H_demag_i) * lumped_mass_i.
void fullmag_cuda_demag_energy_blocks(
    const double *mx,
    const double *my,
    const double *mz,
    const double *h_demag_x,
    const double *h_demag_y,
    const double *h_demag_z,
    const double *ms,
    const double *lumped_mass,
    const uint8_t *magnetic_node_mask,
    double *block_sums,
    int N,
    cudaStream_t stream = nullptr);

/// Per-block Poisson-Robin boundary energy partials:
/// coefficient * u_i * sum_j M_ij u_j.
void fullmag_cuda_demag_robin_boundary_energy_blocks(
    const uint32_t *csr_row_offsets,
    const uint32_t *csr_col_indices,
    const double *csr_values,
    const double *u,
    double coefficient,
    double *block_sums,
    int rows,
    cudaStream_t stream = nullptr);

/// Per-block polarized Poisson-Robin boundary-energy increment and absolute terms.
void fullmag_cuda_demag_robin_boundary_difference_blocks(
    const uint32_t *csr_row_offsets,
    const uint32_t *csr_col_indices,
    const double *csr_values,
    const double *current_u,
    const double *trial_u,
    double coefficient,
    double *block_delta,
    double *block_absolute,
    int rows,
    cudaStream_t stream = nullptr);

} // namespace fullmag::fem
#endif
