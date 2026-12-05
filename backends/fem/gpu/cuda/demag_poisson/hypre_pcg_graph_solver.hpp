#pragma once

/*
 * GPU-resident CUDA-Graph batched PCG + BoomerAMG V-cycle fast path for strict
 * FEM GPU Poisson demag (Issue #584 Finding 4).
 *
 * Eliminates the ~16k-18k/step host-submitted CUDA API launches, legacy
 * default-stream D2D cudaMemcpy calls, per-call cuSPARSE descriptor churn, and
 * ~450/step blocking cublasDdot host syncs inside HYPRE 3.1.0's host-paced
 * PCG/BoomerAMG solve loop (~60 MB/step NVML PCIe RX on RTX 4080 SUPER).
 *
 * The MFEM/HYPRE BoomerAMG setup and coarse-relax-18 policy remain authoritative:
 * this solver extracts non-owning device CSR views from the completed HYPRE
 * hierarchy (pinned to HYPRE 3.1.0) and runs deterministic FP64 CUDA kernels
 * captured into CUDA Graphs (init + K-iteration batched PCG). Any ineligible
 * configuration or FULLMAG_FEM_DEMAG_GPU_HYPRE_PCG_GRAPH=off falls back cleanly
 * to mfem::HyprePCG::Mult.
 */

#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace mfem {
class HypreBoomerAMG;
class HypreParMatrix;
} // namespace mfem

namespace fullmag::fem {

struct GpuDemagHyprePcgGraphSolver;

/* Process environment toggle: auto/on/1/true/yes (default on) or off/0/false/no. */
inline constexpr const char *kDemagGpuHyprePcgGraphEnv =
    "FULLMAG_FEM_DEMAG_GPU_HYPRE_PCG_GRAPH";

/* Optional diagnostic logging of setup hierarchy and per-solve graph/sync counts. */
inline constexpr const char *kDemagGpuPcgDiagEnv =
    "FULLMAG_FEM_DEMAG_GPU_PCG_DIAG";

/* Optional batch size K in [1, 32] (PCG iterations per CUDA Graph launch; default 8). */
inline constexpr const char *kDemagGpuPcgGraphBatchEnv =
    "FULLMAG_FEM_DEMAG_GPU_HYPRE_PCG_GRAPH_BATCH";

inline constexpr int kDefaultDemagGpuPcgGraphBatchSize = 8;
inline constexpr int kMaxDemagGpuPcgGraphBatchSize = 32;

struct GpuDemagAmgCsrView {
    int rows = 0;
    int cols = 0;
    const int *d_i = nullptr;
    const int *d_j = nullptr;
    const double *d_a = nullptr;
};

struct GpuDemagAmgLevelView {
    GpuDemagAmgCsrView A{};
    GpuDemagAmgCsrView P{};
    GpuDemagAmgCsrView R{};
    const double *d_l1_norms = nullptr;
    double relax_weight = 1.0;
};

struct GpuDemagAmgHierarchyView {
    int fine_rows = 0;
    int down_sweeps = 1;
    int up_sweeps = 1;
    int coarse_sweeps = 1;
    std::vector<GpuDemagAmgLevelView> levels;
};

struct GpuDemagHyprePcgGraphSolveResult {
    int iterations = 0;
    double relative_residual = 0.0;
    bool converged = false;
    bool breakdown = false;
    uint64_t graph_launches = 0;
    uint64_t host_syncs = 0;
    uint64_t control_h2d_bytes = 0;
    uint64_t control_d2h_bytes = 0;
};

struct GpuDemagHyprePcgGraphStats {
    int num_levels = 0;
    int fine_rows = 0;
    int coarse_rows = 0;
    int batch_size = kDefaultDemagGpuPcgGraphBatchSize;
    bool graph_captured = false;
    uint64_t device_bytes = 0;
    uint64_t total_solves = 0;
    uint64_t total_iterations = 0;
    uint64_t total_graph_launches = 0;
    uint64_t total_host_syncs = 0;
};

/*
 * Parses FULLMAG_FEM_DEMAG_GPU_HYPRE_PCG_GRAPH. Unset/empty/auto/on/1/true/yes
 * enables the graph fast path; off/0/false/no disables it. Malformed values fail
 * closed with an error naming the environment variable.
 */
bool resolve_demag_gpu_hypre_pcg_graph_mode(
    const char *env_value,
    bool &enabled,
    std::string &error);

/*
 * Parses FULLMAG_FEM_DEMAG_GPU_HYPRE_PCG_GRAPH_BATCH. Unset/empty selects the
 * default batch size (8). Values outside [1, 32] or non-integers fail closed.
 */
bool resolve_demag_gpu_hypre_pcg_graph_batch_size(
    const char *env_value,
    int &batch_size,
    std::string &error);

/* True when FULLMAG_FEM_DEMAG_GPU_PCG_DIAG requests setup/solve stderr diagnostics. */
bool demag_gpu_pcg_diag_requested() noexcept;

/*
 * Builds the GPU-resident batched PCG + BoomerAMG V-cycle solver from an
 * explicit device CSR hierarchy view. Defined in hypre_pcg_graph_solver.cu when
 * CUDA is enabled.
 */
bool create_demag_hypre_pcg_graph_solver_from_hierarchy(
    const GpuDemagAmgHierarchyView &hierarchy,
    int batch_size,
    std::shared_ptr<GpuDemagHyprePcgGraphSolver> &solver,
    GpuDemagHyprePcgGraphStats &stats,
    std::string &error);

/*
 * Inspects a completed MFEM/HYPRE BoomerAMG hierarchy and, when enabled and
 * strictly eligible (serial HYPRE 3.1.0 device l1-Jacobi V-cycle with device
 * matrices and l1_norms), creates a persistent GPU-resident graph PCG solver.
 *
 * Returns true with solver == nullptr (and populates ineligible_reason) when
 * disabled by environment or when the hierarchy uses an unsupported AMG option;
 * returns false only on malformed environment values or hard CUDA allocation
 * errors.
 */
bool try_create_demag_hypre_pcg_graph_solver(
    const mfem::HypreParMatrix &A_par,
    const mfem::HypreBoomerAMG &amg,
    std::shared_ptr<GpuDemagHyprePcgGraphSolver> &solver,
    GpuDemagHyprePcgGraphStats &stats,
    std::string &ineligible_reason,
    std::string &error);

/*
 * Solves A * x = b on `raw_stream` using Euclidean 2-norm stopping criterion
 * ||r||_2 <= max(rtol * ||b||_2, atol). Mirrors HYPRE_PCGSetTwoNorm(1).
 */
bool solve_demag_hypre_pcg_graph(
    GpuDemagHyprePcgGraphSolver &solver,
    void *raw_stream,
    const double *d_b,
    double *d_x,
    double rtol,
    double atol,
    int max_iter,
    bool zero_initial_guess,
    GpuDemagHyprePcgGraphSolveResult &result,
    std::string &error);

GpuDemagHyprePcgGraphStats read_demag_hypre_pcg_graph_stats(
    const GpuDemagHyprePcgGraphSolver &solver);

} // namespace fullmag::fem
