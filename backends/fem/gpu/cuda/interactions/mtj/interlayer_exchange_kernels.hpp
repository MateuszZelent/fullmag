/*
 * GPU CUDA MTJ interlayer exchange (RKKY J1/J2) kernels module header.
 *
 * Owns shared device-resident MTJ facet SoA and deterministic node-to-facet
 * CSR gather resources (zero atomicAdd, zero warm H2D/D2H transfers), plus
 * RKKY IEC field, energy reduction, H_eff accumulation, and direct Armijo
 * energy-difference CUDA entrypoints.
 */
#pragma once

#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "fullmag_fem_mtj_interfaces.h"
#include "gpu/cuda/reductions/reduction_workspace_state.hpp"
#include "gpu/cuda/state/component_field.hpp"

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

namespace fullmag::fem {

struct Context;

// Keep IEC separate from aggregate MTJ energy for exchange statistics.
static constexpr size_t kGpuMtjIecEnergySlot = FEM_GPU_SCALAR_RESULT_SLOTS - 2u;
static constexpr size_t kGpuMtjVariationalEnergySlot = FEM_GPU_SCALAR_RESULT_SLOTS - 1u;
static_assert(
    kGpuMtjIecEnergySlot == 30u && kGpuMtjIecEnergySlot + 1u == kGpuMtjVariationalEnergySlot,
    "MTJ IEC energy slot must occupy dedicated unused scalar slot 30");
static_assert(
    kGpuMtjVariationalEnergySlot == 31u,
    "MTJ variational energy slot must occupy dedicated unused scalar slot 31");

struct MtjSharedGpuResources {
    uint64_t node_count = 0;
    uint64_t total_device_bytes = 0;

    double *d_ms_weighted_node_volumes = nullptr;
    double *d_h_iec_x = nullptr;
    double *d_h_iec_y = nullptr;
    double *d_h_iec_z = nullptr;
    double *d_h_eb_x = nullptr;
    double *d_h_eb_y = nullptr;
    double *d_h_eb_z = nullptr;
    double *d_h_ipma_x = nullptr;
    double *d_h_ipma_y = nullptr;
    double *d_h_ipma_z = nullptr;

    // [0] = E_iec, [1] = E_eb, [2] = E_ipma, [3] = variational_energy_j
    double *d_mtj_scalars = nullptr;
    // [0] = max|H_iec|, [1] = max|H_eb|, [2] = max|H_ipma|
    double *d_mtj_max_fields = nullptr;
    double *d_mtj_scalars_backup = nullptr;
    double *d_mtj_max_fields_backup = nullptr;
    double *d_reduce_partials = nullptr;
    size_t reduce_capacity = 0;

    int iec_pair_count = 0;
    uint32_t *d_iec_m0 = nullptr;
    uint32_t *d_iec_m1 = nullptr;
    uint32_t *d_iec_m2 = nullptr;
    uint32_t *d_iec_p0 = nullptr;
    uint32_t *d_iec_p1 = nullptr;
    uint32_t *d_iec_p2 = nullptr;
    // Six coefficients per pair, in Dunavant quadrature order.
    double *d_iec_j1 = nullptr;
    double *d_iec_j2 = nullptr;
    double *d_iec_area = nullptr;
    uint32_t *d_iec_node_offsets = nullptr;
    uint32_t *d_iec_entry_pair = nullptr;
    uint8_t *d_iec_entry_side_corner = nullptr;

    int eb_facet_count = 0;
    uint32_t *d_eb_n0 = nullptr;
    uint32_t *d_eb_n1 = nullptr;
    uint32_t *d_eb_n2 = nullptr;
    double *d_eb_ux = nullptr;
    double *d_eb_uy = nullptr;
    double *d_eb_uz = nullptr;
    double *d_eb_jeb = nullptr;
    double *d_eb_krot = nullptr;
    double *d_eb_area = nullptr;
    uint32_t *d_eb_node_offsets = nullptr;
    uint32_t *d_eb_entry_facet = nullptr;
    uint8_t *d_eb_entry_corner = nullptr;

    int ipma_facet_count = 0;
    uint64_t ipma_dynamic_facet_count = 0;
    uint32_t *d_ipma_n0 = nullptr;
    uint32_t *d_ipma_n1 = nullptr;
    uint32_t *d_ipma_n2 = nullptr;
    double *d_ipma_nx = nullptr;
    double *d_ipma_ny = nullptr;
    double *d_ipma_nz = nullptr;
    double *d_ipma_ks0 = nullptr;
    double *d_ipma_xi_over_t = nullptr;
    double *d_ipma_static_delta_phi = nullptr;
    double *d_ipma_area = nullptr;
    int32_t *d_ipma_dyn_v_idx = nullptr;
    uint32_t *d_ipma_node_offsets = nullptr;
    uint32_t *d_ipma_entry_facet = nullptr;
    uint8_t *d_ipma_entry_corner = nullptr;

    void release() noexcept;

#if FULLMAG_HAS_CUDA_RUNTIME
    ~MtjSharedGpuResources() { release(); }
#else
    ~MtjSharedGpuResources() = default;
#endif
};

inline bool gpu_mtj_any_enabled_flags(
    bool iec_enabled,
    bool eb_enabled,
    bool ipma_enabled) noexcept
{
    return iec_enabled || eb_enabled || ipma_enabled;
}

inline uint64_t gpu_mtj_mix_bits(uint64_t seed, double value) noexcept
{
    if (value == 0.0) {
        value = 0.0;
    }
    uint64_t bits = 0;
    std::memcpy(&bits, &value, sizeof(bits));
    return seed ^ (bits + 0x9e3779b97f4a7c15ULL + (seed << 6u) + (seed >> 2u));
}

inline uint64_t gpu_mtj_mix_u64(uint64_t seed, uint64_t value) noexcept
{
    return seed ^ (value + 0x9e3779b97f4a7c15ULL + (seed << 6u) + (seed >> 2u));
}

bool gpu_mtj_any_enabled(const Context &ctx) noexcept;
bool gpu_mtj_any_variational_active(const Context &ctx) noexcept;
size_t gpu_mtj_direct_energy_term_count(const Context &ctx) noexcept;
uint64_t gpu_mtj_interfaces_signature(const Context &ctx) noexcept;
bool gpu_mtj_has_nonzero_vcma(const Context &ctx) noexcept;
bool gpu_mtj_host_only_voltage_blocks_gpu(const Context &ctx) noexcept;
bool gpu_mtj_upload_interfaces(Context &ctx, std::string &error);
bool gpu_mtj_copy_transaction_scalars(
    Context &ctx,
    bool restore,
    void *cuda_stream,
    std::string &error);

#if FULLMAG_HAS_CUDA_RUNTIME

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
    cudaStream_t stream);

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
    std::string &reason);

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
    std::string &reason);

bool gpu_mtj_compute_fields(
    Context &ctx,
    const FemGpuComponentField &m,
    cudaStream_t stream,
    int n,
    std::string &reason);

bool gpu_mtj_accumulate_effective_field_inplace(
    const Context &ctx,
    cudaStream_t stream,
    int n,
    std::string &reason);

bool gpu_mtj_reduce_energies(
    Context &ctx,
    cudaStream_t stream,
    int n,
    std::string &reason);

bool gpu_mtj_reduce_total_energy_inplace(
    Context &ctx,
    cudaStream_t stream,
    double *output,
    std::string &reason);

bool gpu_mtj_direct_energy_difference(
    Context &ctx,
    cudaStream_t stream,
    const FemGpuComponentField &base_m,
    const FemGpuComponentField &trial_m,
    double *out_delta_slot,
    double *out_abs_slot,
    std::string &reason);

bool gpu_mtj_query_state(
    Context &ctx,
    fullmag_fem_mtj_interfaces_state_v1 &out_state,
    std::string &error);

bool gpu_mtj_reduce_sum_two_stage(
    double *d_partials,
    int count,
    double *d_out,
    bool accumulate_into_out,
    cudaStream_t stream,
    std::string &reason);

bool gpu_mtj_reduce_max_field_magnitude(
    const double *hx,
    const double *hy,
    const double *hz,
    double *d_partials,
    double *d_out_max,
    int n,
    cudaStream_t stream,
    std::string &reason);

#endif // FULLMAG_HAS_CUDA_RUNTIME

} // namespace fullmag::fem
