/*
 * GPU CUDA STT kernels module header.
 *
 * Declares exported FEM CUDA wrappers for Slonczewski CPP and Zhang-Li CIP
 * spin-transfer torque contributions to the device-resident RK RHS.
 */
#pragma once

#include <cstdint>
#include <string>

#if FULLMAG_HAS_CUDA_RUNTIME
#include "fullmag_fem.h"
#if defined(__has_include)
#if __has_include(<cuda_runtime.h>)
#define FULLMAG_STT_KERNELS_HAS_CUDA_HEADER 1
#include <cuda_runtime.h>
#else
#define FULLMAG_STT_KERNELS_HAS_CUDA_HEADER 0
#endif
#else
#define FULLMAG_STT_KERNELS_HAS_CUDA_HEADER 1
#include <cuda_runtime.h>
#endif
#else
#define FULLMAG_STT_KERNELS_HAS_CUDA_HEADER 0
#endif

namespace fullmag::fem {

/// Precomputed device-resident nodal CSR gradient stencil for Zhang-Li CIP STT.
/// Eliminates per-stage tetrahedral Jacobian recomputation, nodal weight
/// clearing/accumulation, and element scatter atomics.
struct FemGpuZhangLiStencilState {
    uint32_t *row_offsets = nullptr;
    uint32_t *col_indices = nullptr;
    double *grad_x = nullptr;
    double *grad_y = nullptr;
    double *grad_z = nullptr;
    uint64_t node_count = 0;
    uint64_t element_count = 0;
    uint64_t nnz = 0;
    uint64_t device_bytes = 0;
    bool ready = false;
    const double *key_nodes_xyz = nullptr;
    const uint32_t *key_elements = nullptr;
    const uint8_t *key_magnetic_element_mask = nullptr;
    const uint8_t *key_active_element_mask = nullptr;
    const double *key_ms = nullptr;
    const double *ignored_rk_scalar_workspace = nullptr;
};

#if FULLMAG_HAS_CUDA_RUNTIME

/// Build (or rebuild) the precomputed device nodal CSR stencil for Zhang-Li STT
/// from uploaded device mesh geometry, masks, and Ms buffers.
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
    std::string &error);

/// Release device buffers and unregister a precomputed Zhang-Li CSR stencil.
void fullmag_cuda_zhang_li_stencil_destroy(
    FemGpuZhangLiStencilState &stencil,
    uint64_t &lifecycle_device_bytes);

/// Diagnostic counter of single-launch zero-atomic Zhang-Li CSR kernel launches.
uint64_t fullmag_cuda_zhang_li_csr_launch_count();
void fullmag_cuda_zhang_li_reset_csr_launch_count();

#if FULLMAG_STT_KERNELS_HAS_CUDA_HEADER

/// Add Slonczewski spin-transfer torque to an already assembled RHS.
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
    cudaStream_t stream = nullptr);

/// Add Zhang-Li spin-transfer torque using tetrahedral element gradients.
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
    cudaStream_t stream = nullptr);

#endif // FULLMAG_STT_KERNELS_HAS_CUDA_HEADER

#endif // FULLMAG_HAS_CUDA_RUNTIME

} // namespace fullmag::fem
