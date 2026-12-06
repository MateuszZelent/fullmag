/*
 * GPU CUDA MTJ interfacial anisotropy (iPMA + VCMA) kernels module header.
 *
 * Reads M2.2 device_delta_phi_per_facet without taking ownership of barrier
 * state and computes Ks_eff = Ks0 + xi_vcma * DeltaPhi / t_barrier via
 * deterministic CSR node-to-facet gather and 4-point Dunavant quadrature.
 */
#pragma once

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#include <cstddef>
#include <cstdint>
#include <string>

namespace fullmag::fem {

void fullmag_cuda_mtj_ipma_field_kernel_launch(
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
    const double *nx,
    const double *ny,
    const double *nz,
    const double *ks0,
    const double *xi_over_t,
    const double *static_delta_phi,
    const double *device_delta_phi_view,
    uint64_t view_facet_count,
    uint64_t dynamic_facet_count,
    const int32_t *dyn_v_idx,
    const double *area,
    int total_facets,
    double *h_ipma_x,
    double *h_ipma_y,
    double *h_ipma_z,
    int N,
    cudaStream_t stream);

bool fullmag_cuda_mtj_ipma_energy_and_max_reduce(
    const double *mx,
    const double *my,
    const double *mz,
    const double *h_ipma_x,
    const double *h_ipma_y,
    const double *h_ipma_z,
    const uint32_t *n0,
    const uint32_t *n1,
    const uint32_t *n2,
    const double *nx,
    const double *ny,
    const double *nz,
    const double *ks0,
    const double *xi_over_t,
    const double *static_delta_phi,
    const double *device_delta_phi_view,
    uint64_t view_facet_count,
    uint64_t dynamic_facet_count,
    const int32_t *dyn_v_idx,
    const double *area,
    double *d_partials,
    size_t partials_capacity,
    double *d_out_energy,
    double *d_out_max_h,
    int facet_count,
    int node_count,
    cudaStream_t stream,
    std::string &reason);

bool fullmag_cuda_mtj_ipma_direct_diff_reduce(
    const double *base_mx,
    const double *base_my,
    const double *base_mz,
    const double *trial_mx,
    const double *trial_my,
    const double *trial_mz,
    const uint32_t *n0,
    const uint32_t *n1,
    const uint32_t *n2,
    const double *nx,
    const double *ny,
    const double *nz,
    const double *ks0,
    const double *xi_over_t,
    const double *static_delta_phi,
    const double *device_delta_phi_view,
    uint64_t view_facet_count,
    uint64_t dynamic_facet_count,
    const int32_t *dyn_v_idx,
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
