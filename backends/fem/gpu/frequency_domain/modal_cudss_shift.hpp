#pragma once

#include "frequency_domain/cudss_memory_observation.hpp"

#include <cuda_runtime_api.h>

#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>

namespace fullmag::fem::frequency_domain::gpu {

struct OpenAirboxAugmentedPencil;

// Owns a persistent cuDSS symbolic analysis, numeric CUDA factor, CSR device
// buffers, and column-major block input/output buffers.
// The caller owns the non-default stream and must keep it alive through destruction.
class CudssModalShift {
public:
    static std::unique_ptr<CudssModalShift> create(
        const OpenAirboxAugmentedPencil &pencil, int block_columns, cudaStream_t stream,
        const char **failure,
        std::optional<std::size_t> device_budget_cap_bytes = std::nullopt,
        bool prepare_for_solve = true,
        bool force_general = false);
    ~CudssModalShift();

    CudssModalShift(const CudssModalShift &) = delete;
    CudssModalShift &operator=(const CudssModalShift &) = delete;

    // Update CSR values in-place on GPU and re-factorize while reusing the
    // persistent cudssHandle and CUDSS_PHASE_ANALYSIS whenever the sparsity
    // pattern is unchanged. Set prepare_for_solve=false for inertia-only probes
    // to skip the warm-solve workspace capture.
    bool refactor_for_shift(
        const OpenAirboxAugmentedPencil &pencil, int block_columns,
        const char **failure,
        std::optional<std::size_t> device_budget_cap_bytes = std::nullopt,
        bool prepare_for_solve = true,
        bool force_general = false);

    std::uint32_t cudss_matrix_type_code() const noexcept;
    std::uint32_t cudss_matrix_view_code() const noexcept;
    CudssSymbolicMemoryObservation symbolic_memory_observation() const noexcept;

    double2 *rhs() noexcept;
    const double2 *solution() const noexcept;
    // Non-owning device CSR pointers valid until the next refactor/close.
    const std::uint32_t *device_row_offsets() const noexcept;
    const std::uint32_t *device_columns() const noexcept;
    const double2 *device_entries() const noexcept;
    std::uint64_t dimension() const noexcept;
    std::size_t nnz() const noexcept;
    int block_columns() const noexcept;

    std::size_t analysis_count() const noexcept;
    std::size_t factorization_count() const noexcept;
    std::size_t warm_solve_count() const noexcept;
    std::size_t last_csr_upload_count() const noexcept;
    std::size_t last_csr_upload_bytes() const noexcept;

    // Unavailable when factorization perturbed a pivot or was numerically singular.
    std::optional<int> negative_inertia() const noexcept;
    std::int32_t last_perturbed_pivots() const noexcept;
    bool enqueue() noexcept;

    // Setup-only capture and qualification. This resets the RHS block.
    bool prepare_device_replay(const char **failure);
    bool enqueue_device_replay() noexcept;
    std::size_t device_replay_nodes() const noexcept;
    bool close() noexcept;

private:
    struct Impl;
    CudssModalShift();
    std::unique_ptr<Impl> state_;
};

} // namespace fullmag::fem::frequency_domain::gpu
