#pragma once

/*
 * Opt-in factor-once direct solve of the strict GPU Poisson demag system (cuDSS).
 *
 * The FP32 factor only supplies corrections. The Poisson workspace checks
 * every iterate against its original FP64 operator (docs/physics/0997).
 */

#include <cstdint>
#include <memory>
#include <string>

namespace mfem {
class SparseMatrix;
}

namespace fullmag::fem {

struct GpuDemagCudssDirectSolver;

enum class GpuDemagSolverStrategy : uint32_t {
    Auto = 0,
    CgAmg = 1,
    Cudss = 2,
    CudssFp32 = 3,
};

enum class GpuDemagFallbackReason : uint32_t {
    None = 0,
    CudssUnavailable = 1,
    CudssFactorExceedsVramBudget = 2,
    CudssMemoryEstimateUnavailable = 3,
};

struct GpuDemagCudssResolution {
    GpuDemagSolverStrategy requested_strategy = GpuDemagSolverStrategy::Auto;
    GpuDemagSolverStrategy effective_strategy = GpuDemagSolverStrategy::Auto;
    bool resolved_direct = false;
    bool deterministic_mode = false;
    GpuDemagFallbackReason fallback_reason = GpuDemagFallbackReason::None;
    int64_t estimated_device_peak_bytes = 0;
    uint64_t device_budget_bytes = 0;
    int64_t factor_nnz = 0;
    uint64_t factor_device_bytes = 0;
};

/*
 * Device budget of the factorization (docs/physics/0997, eq-direct-memory-budget):
 * budget = min(free - max(512 MiB, total / 20), cap), where free and total come
 * from cudaMemGetInfo after the analysis phase and the optional cap from
 * FULLMAG_FEM_DEMAG_GPU_DIRECT_SOLVER_DEVICE_BUDGET_BYTES and/or
 * FULLMAG_FEM_DEMAG_CUDSS_MAX_VRAM_MIB.
 */
struct GpuDemagCudssDeviceBudget {
    uint64_t free_bytes = 0;
    uint64_t total_bytes = 0;
    uint64_t margin_bytes = 0;
    uint64_t cap_bytes = 0;  // 0 when no cap is set
    uint64_t budget_bytes = 0;
};

struct GpuDemagCudssDirectStats {
    int64_t rows = 0;
    int64_t lower_nnz = 0;
    int64_t factor_nnz = 0;
    uint64_t device_bytes = 0;
    double analysis_ms = 0.0;
    double factorization_ms = 0.0;
    // Memory preflight, filled after the analysis phase (also on rejection).
    int64_t estimated_device_peak_bytes = 0;
    int64_t estimated_device_stable_bytes = 0;
    GpuDemagCudssDeviceBudget budget{};
    bool factorization_started = false;
    bool fp32_factor = false;
    bool deterministic_mode = false;
};

/* Process environment override for GPU demag direct-solver strategy. */
inline constexpr const char *kDemagGpuDirectSolverEnv =
    "FULLMAG_FEM_DEMAG_GPU_DIRECT_SOLVER";

/* Diagnostic and test cap on the device budget, in bytes; it can only lower it. */
inline constexpr const char *kDemagCudssDeviceBudgetCapEnv =
    "FULLMAG_FEM_DEMAG_GPU_DIRECT_SOLVER_DEVICE_BUDGET_BYTES";

/* Optional cap on the device budget, in MiB; combined via min() with byte cap. */
inline constexpr const char *kDemagCudssMaxVramMibEnv =
    "FULLMAG_FEM_DEMAG_CUDSS_MAX_VRAM_MIB";

/* Optional cuDSS >= 0.7/0.8 bitwise deterministic mode (CUDSS_CONFIG_DETERMINISTIC_MODE). */
inline constexpr const char *kDemagCudssDeterministicEnv =
    "FULLMAG_FEM_DEMAG_CUDSS_DETERMINISTIC";

/* Diagnostic: GPU RK steps never keep the current demagnetizing field (docs/physics/0998). */
inline constexpr const char *kDemagAlwaysSolveEnv =
    "FULLMAG_FEM_DEMAG_ALWAYS_SOLVE";

/* True when the process environment requests the cuDSS direct realization. */
bool demag_gpu_direct_solver_requested();

/*
 * Resolves a boolean demag diagnostic variable (default false). Accepts
 * 1/true/on/yes or 0/false/off/no (empty/unset -> false); malformed values fail
 * closed naming the environment variable.
 */
bool resolve_demag_diagnostic_flag(
    const char *env_name,
    const char *env_value,
    bool &enabled,
    std::string &error);

/* resolve_demag_diagnostic_flag for FULLMAG_FEM_DEMAG_CUDSS_DETERMINISTIC. */
bool resolve_demag_cudss_deterministic_mode(
    const char *env_value,
    bool &deterministic_mode,
    std::string &error);

/* True when built against cuDSS >= 0.7 headers supporting CUDSS_CONFIG_DETERMINISTIC_MODE. */
bool demag_cudss_deterministic_mode_supported() noexcept;

/*
 * Resolves the effective GPU demag solver strategy from the requested plan
 * strategy and optional process environment override. Malformed overrides fail
 * closed.
 */
bool resolve_demag_gpu_solver_strategy(
    GpuDemagSolverStrategy requested,
    const char *env_value,
    GpuDemagSolverStrategy &effective,
    std::string &error);

/*
 * Evaluates the device budget. `cap_value` is the raw cap variable (null when
 * unset); a cap that is not a positive decimal integer is an error.
 */
bool resolve_demag_cudss_device_budget(
    uint64_t free_bytes,
    uint64_t total_bytes,
    const char *cap_value,
    GpuDemagCudssDeviceBudget &budget,
    std::string &error);

/*
 * Evaluates the device budget combining optional byte and MiB caps via min().
 * Any malformed non-empty cap fails closed.
 */
bool resolve_demag_cudss_device_budget(
    uint64_t free_bytes,
    uint64_t total_bytes,
    const char *cap_bytes_value,
    const char *cap_mib_value,
    GpuDemagCudssDeviceBudget &budget,
    std::string &error);

/*
 * Fails, with a message naming the estimate and the budget, when the estimated
 * device peak is not positive or exceeds the budget.
 */
bool check_demag_cudss_factor_fits(
    int64_t estimated_device_peak_bytes,
    const GpuDemagCudssDeviceBudget &budget,
    int64_t rows,
    int64_t estimated_factor_nnz,
    std::string &error);

/*
 * Factors the boundary-conditioned host CSR matrix once. Fails closed on a
 * build without cuDSS, a malformed matrix, a cuDSS or CUDA error, an estimated
 * device peak above the device budget (checked between analysis and
 * factorization), or a factorization that reports the matrix is not positive
 * definite.
 */
bool create_demag_cudss_direct_solver(
    const mfem::SparseMatrix &matrix,
    std::shared_ptr<GpuDemagCudssDirectSolver> &solver,
    GpuDemagCudssDirectStats &stats,
    std::string &error);

/*
 * Strategy resolver for a single SPD matrix (open or PBC-reduced
 * Poisson). Under `Auto`, availability or VRAM budget rejection cleanly yields
 * `solver = nullptr` and returns true with an explicit fallback reason; under
 * `Cudss` or `CudssFp32` it fails hard. Non-SPD (`CUDSS_DATA_INFO != 0`) and malformed budget
 * caps always fail hard even under `Auto`.
 */
bool try_initialize_demag_cudss_direct(
    GpuDemagSolverStrategy requested_strategy,
    const mfem::SparseMatrix &matrix,
    std::shared_ptr<GpuDemagCudssDirectSolver> &solver,
    GpuDemagCudssDirectStats &stats,
    GpuDemagCudssResolution &resolution,
    std::string &error);

/*
 * Context-free atomic two-factor cuDSS resolver for GPU FEM/BEM (u1 Neumann +
 * u2 Dirichlet). Analyzes both matrices first and checks
 * max(peak_1, stable_1 + peak_2) <= budget before starting either
 * factorization so u1 and u2 never split solver families.
 */
bool try_initialize_fem_bem_cudss_pair(
    GpuDemagSolverStrategy requested_strategy,
    const mfem::SparseMatrix &u1_matrix,
    const mfem::SparseMatrix &u2_matrix,
    std::shared_ptr<GpuDemagCudssDirectSolver> &u1_solver,
    std::shared_ptr<GpuDemagCudssDirectSolver> &u2_solver,
    GpuDemagCudssDirectStats &u1_stats,
    GpuDemagCudssDirectStats &u2_stats,
    GpuDemagCudssResolution &resolution,
    std::string &error);

// The device residual is K*x - b. Update x in FP64 on the borrowed stream.
bool apply_demag_cudss_fp32_correction(
    GpuDemagCudssDirectSolver &solver,
    void *raw_stream,
    const double *residual,
    double residual_norm,
    double *solution,
    std::string &error);

/* Enqueues the solve phase on `raw_stream`: solution = matrix^-1 * rhs. */
bool solve_demag_cudss_direct(
    GpuDemagCudssDirectSolver &solver,
    void *raw_stream,
    const double *rhs,
    double *solution,
    std::string &error);

} // namespace fullmag::fem
