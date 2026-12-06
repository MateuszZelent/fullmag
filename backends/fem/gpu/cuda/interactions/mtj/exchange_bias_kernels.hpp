/*
 * GPU CUDA MTJ exchange bias (J_eb, K_rot) kernels module header.
 *
 * Owns deterministic node-to-facet CSR gather field evaluation, 4-point
 * Dunavant triangle energy reduction, and cancellation-free direct Armijo
 * energy difference kernels on GPU.
 */
#pragma once

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#include <cstddef>
#include <cstdint>
#include <string>

namespace fullmag::fem {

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
    cudaStream_t stream);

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
    std::string &reason);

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
    std::string &reason);

} // namespace fullmag::fem
#endif
