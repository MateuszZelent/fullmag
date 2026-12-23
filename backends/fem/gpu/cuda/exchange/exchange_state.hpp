#pragma once

/*
 * GPU CUDA legacy sparse exchange device-state module header.
 *
 * Owns the device-side CSR, dimensions, readiness flag, and byte accounting
 * for the legacy sparse GPU exchange path. Shared integration metrics such as
 * lumped mass live in the GPU mesh metrics state.
 */

#include <cstdint>

namespace fullmag::fem {

struct LegacyGpuExchangeDeviceState {
    bool uploaded = false;
    bool row_scale_ready = false;
    uint64_t rows = 0;
    uint64_t cols = 0;
    uint64_t nnz = 0;
    uint64_t device_bytes = 0;
    uint32_t *csr_row_offsets = nullptr;
    uint32_t *csr_col_indices = nullptr;
    double *csr_values = nullptr;
    double *row_scale = nullptr;
    // Optional class-level P^T K P representation for periodic exchange.
    bool periodic_reduced_ready = false;
    uint64_t periodic_reduced_rows = 0;
    uint64_t periodic_reduced_nnz = 0;
    uint64_t periodic_reduced_device_bytes = 0;
    uint32_t *periodic_reduced_row_offsets = nullptr;
    uint32_t *periodic_reduced_col_indices = nullptr;
    double *periodic_reduced_values = nullptr;
    // Class sums of the lumped magnetic moment [A m^2], not of the volume: a
    // class at a material interface mixes nodes with different effective Ms.
    double *periodic_reduced_moment = nullptr;
    double *periodic_reduced_hx = nullptr;
    double *periodic_reduced_hy = nullptr;
    double *periodic_reduced_hz = nullptr;
};

} // namespace fullmag::fem
