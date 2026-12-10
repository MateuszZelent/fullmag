#pragma once

#include "gpu/cuda/runtime/cuda_activity_trace.hpp"
#include "frequency_domain/cudss_memory_observation.hpp"

#include <complex>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <vector>

namespace fullmag::fem::frequency_domain {

struct PoissonAirboxEigenBlockProblem;

namespace gpu {

inline constexpr int max_augmented_projected_dimension = 512;

struct FloquetAirboxAugmentedPencilView;
struct OpenAirboxAugmentedPencil;

struct AugmentedRitzCandidate {
    double inverse_scaled_eigenvalue;
    double magnetic_relative_residual;
    double poisson_relative_residual;
    double magnetic_residual_l2;
    double poisson_residual_l2;
    double gauge_mean_abs = 0.0;
};

struct AugmentedRitzDeviceMeasurements {
    std::uint64_t setup_host_upload_count = 0;
    std::uint64_t setup_host_upload_bytes = 0;
    std::uint64_t vector_export_count = 0;
    std::uint64_t vector_export_bytes = 0;
    std::uint64_t memory_at_setup_bytes = 0;
    std::uint64_t memory_before_iteration_bytes = 0;
    std::uint64_t memory_after_release_bytes = 0;
    std::uint64_t first_export_ns = 0;
    std::uint64_t last_export_ns = 0;
    std::uint64_t qualified_graph_nodes = 0;
    bool checked_release = false;
    bool memory_sampled = false;
    CudssSymbolicMemoryObservation cudss_symbolic_memory_observation{};
};

struct AugmentedRitzBlock {
    std::vector<AugmentedRitzCandidate> candidates;
    // Column major, q followed by phi in original coefficient units.
    std::vector<std::complex<double>> vectors;
    std::optional<int> negative_shift_inertia;
    cuda_trace::ModalEpsSolveTraceV1 native_trace{};
    AugmentedRitzDeviceMeasurements measurements{};
    int completed_sweeps = 0;
    bool converged_early = false;
};

struct AugmentedRitzEarlyStop {
    bool enabled = false;
    // When > 0, stop early once at least this many positive modes strictly inside
    // (lower_hz_guarded, upper_hz_guarded) satisfy residual_tolerance.
    // When == 0, stop early once all block columns satisfy residual_tolerance.
    int expected_in_window_count = 0;
    double lower_hz_guarded = 0.0;
    double upper_hz_guarded = 0.0;
    double angular_frequency_scale = 0.0;
    double residual_tolerance = 0.0;
};

// Persistent GPU modal session reusing CUDA stream, cuBLAS/cuSOLVER/cuSPARSE
// handles, cuDSS symbolic analysis & CSR buffers, and mass CSR pattern across
// all inertia probes, frequency shifts, and k-points with matching sparsity.
class AugmentedModalGpuSession {
public:
    static std::unique_ptr<AugmentedModalGpuSession> create(const char **failure);
    ~AugmentedModalGpuSession();

    AugmentedModalGpuSession(const AugmentedModalGpuSession &) = delete;
    AugmentedModalGpuSession &operator=(const AugmentedModalGpuSession &) = delete;

    // Inertia-only factorization probe: reuses CUDSS_PHASE_ANALYSIS and skips warm_solve.
    std::optional<int> factor_inertia_probe(
        const OpenAirboxAugmentedPencil &pencil,
        const char **failure,
        std::optional<std::size_t> device_budget_cap_bytes = std::nullopt);

    std::size_t analysis_count() const noexcept;
    std::size_t factorization_count() const noexcept;
    std::size_t warm_solve_count() const noexcept;

    bool close() noexcept;
    static bool sample_device_memory_bytes(std::uint64_t &bytes) noexcept;

    struct Impl;
    Impl &impl() noexcept { return *impl_; }
    const Impl &impl() const noexcept { return *impl_; }

private:
    AugmentedModalGpuSession();
    std::unique_ptr<Impl> impl_;
};

// One block at one real shift. The result is an unfiltered candidate pool.
// The caller owns frequency ordering, window cardinality and acceptance.
std::optional<AugmentedRitzBlock> solve_open_airbox_augmented_ritz(
    const PoissonAirboxEigenBlockProblem &problem, double operator_scale,
    double mass_scale, double shift, double mu0, int columns, const char **failure);

// The complex Floquet overload accepts the five original phase-reduced CSR
// blocks through a non-owning view. `shift` uses the same scaled angular
// frequency convention as the open-airbox entry above.
std::optional<AugmentedRitzBlock> solve_floquet_airbox_augmented_ritz(
    const PoissonAirboxEigenBlockProblem &controls,
    const FloquetAirboxAugmentedPencilView &blocks,
    double operator_scale,
    double mass_scale,
    double shift,
    double mu0,
    int columns,
    const char **failure);

// Session-backed variants supporting open_airbox_k0, eligible periodic_airbox_k0,
// and Floquet blocks with persistent cuDSS/cuBLAS/cuSPARSE reuse and early Ritz break.
std::optional<AugmentedRitzBlock> solve_k0_airbox_augmented_ritz_with_session(
    AugmentedModalGpuSession &session,
    const PoissonAirboxEigenBlockProblem &problem,
    double operator_scale,
    double mass_scale,
    double shift,
    double mu0,
    int columns,
    const AugmentedRitzEarlyStop &early_stop,
    const char **failure,
    bool allow_periodic_robin = true);

std::optional<AugmentedRitzBlock> solve_floquet_airbox_augmented_ritz_with_session(
    AugmentedModalGpuSession &session,
    const PoissonAirboxEigenBlockProblem &controls,
    const FloquetAirboxAugmentedPencilView &blocks,
    double operator_scale,
    double mass_scale,
    double shift,
    double mu0,
    int columns,
    const AugmentedRitzEarlyStop &early_stop,
    const char **failure);

} // namespace gpu
} // namespace fullmag::fem::frequency_domain
