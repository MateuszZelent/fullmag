/*
 * Host-side policy parsing and HYPRE 3.1.0 BoomerAMG hierarchy extraction for
 * the GPU-resident CUDA-Graph batched PCG/AMG solver (Issue #584 Finding 4).
 *
 * Kept in a plain C++ translation unit so nvcc never parses internal HYPRE/MPI
 * headers, while host-only builds can still link and unit-test environment
 * parsing contracts cleanly.
 */

#include "gpu/cuda/demag_poisson/hypre_pcg_graph_solver.hpp"

#include <algorithm>
#include <cctype>
#include <cerrno>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <string>

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI) && FULLMAG_HAS_CUDA_RUNTIME
#include <mfem.hpp>
#include <HYPRE_config.h>
#include <HYPRE_utilities.h>
#include <_hypre_parcsr_ls.h>
#include <_hypre_parcsr_mv.h>
#include <_hypre_seq_mv.h>
#include <_hypre_utilities.h>

static_assert(HYPRE_RELEASE_NUMBER == 30100,
              "GpuDemagHyprePcgGraphSolver requires HYPRE 3.1.0 (HYPRE_RELEASE_NUMBER == 30100) "
              "for version-pinned hypre_ParAMGData hierarchy extraction.");
#endif

namespace fullmag::fem {

namespace {

std::string trim_ascii(const char *raw)
{
    if (raw == nullptr) {
        return {};
    }
    const char *begin = raw;
    while (*begin != '\0' && std::isspace(static_cast<unsigned char>(*begin)) != 0) {
        ++begin;
    }
    const char *end = begin;
    while (*end != '\0') {
        ++end;
    }
    while (end > begin && std::isspace(static_cast<unsigned char>(*(end - 1))) != 0) {
        --end;
    }
    return std::string(begin, end);
}

std::string to_lower_ascii(std::string value)
{
    for (char &c : value) {
        c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    }
    return value;
}

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI) && FULLMAG_HAS_CUDA_RUNTIME
bool extract_device_csr_view(
    hypre_CSRMatrix *csr,
    int expected_rows,
    int expected_cols,
    const char *label,
    GpuDemagAmgCsrView &view,
    std::string &ineligible_reason)
{
    view = GpuDemagAmgCsrView{};
    if (csr == nullptr) {
        ineligible_reason = std::string(label) + " CSR matrix is null";
        return false;
    }
    if (hypre_CSRMatrixMemoryLocation(csr) != HYPRE_MEMORY_DEVICE) {
        ineligible_reason = std::string(label) + " CSR matrix is not in HYPRE_MEMORY_DEVICE";
        return false;
    }
    const HYPRE_Int rows = hypre_CSRMatrixNumRows(csr);
    const HYPRE_Int cols = hypre_CSRMatrixNumCols(csr);
    const HYPRE_Int nnz = hypre_CSRMatrixNumNonzeros(csr);
    if (rows <= 0 || cols <= 0 || rows != expected_rows ||
        (expected_cols > 0 && cols != expected_cols)) {
        ineligible_reason = std::string(label) + " CSR dimensions mismatch";
        return false;
    }
    const HYPRE_Int *d_i = hypre_CSRMatrixI(csr);
    const HYPRE_Int *d_j = hypre_CSRMatrixJ(csr);
    const HYPRE_Complex *d_a = hypre_CSRMatrixData(csr);
    if (d_i == nullptr || (nnz > 0 && (d_j == nullptr || d_a == nullptr))) {
        ineligible_reason = std::string(label) + " CSR device arrays are null";
        return false;
    }
    view.rows = static_cast<int>(rows);
    view.cols = static_cast<int>(cols);
    view.d_i = reinterpret_cast<const int *>(d_i);
    view.d_j = reinterpret_cast<const int *>(d_j);
    view.d_a = reinterpret_cast<const double *>(d_a);
    return true;
}

bool parcsr_has_empty_offd(hypre_ParCSRMatrix *mat, const char *label, std::string &ineligible_reason)
{
    if (mat == nullptr) {
        ineligible_reason = std::string(label) + " ParCSR matrix is null";
        return false;
    }
    hypre_CSRMatrix *offd = hypre_ParCSRMatrixOffd(mat);
    if (offd != nullptr && hypre_CSRMatrixNumCols(offd) != 0) {
        ineligible_reason = std::string(label) + " has non-empty off-diagonal block";
        return false;
    }
    return true;
}
#endif

} // namespace

bool resolve_demag_gpu_hypre_pcg_graph_mode(
    const char *env_value,
    bool &enabled,
    std::string &error)
{
    const std::string value = to_lower_ascii(trim_ascii(env_value));
    if (value.empty() || value == "auto" || value == "on" ||
        value == "1" || value == "true" || value == "yes") {
        enabled = true;
        return true;
    }
    if (value == "off" || value == "0" || value == "false" || value == "no") {
        enabled = false;
        return true;
    }
    error = std::string(kDemagGpuHyprePcgGraphEnv) +
            " must be one of 'auto', 'on', 'off', '1', '0', 'true', 'false', 'yes', or 'no', got '" +
            env_value + "'";
    return false;
}

bool resolve_demag_gpu_hypre_pcg_graph_batch_size(
    const char *env_value,
    int &batch_size,
    std::string &error)
{
    const std::string trimmed = trim_ascii(env_value);
    if (trimmed.empty()) {
        batch_size = kDefaultDemagGpuPcgGraphBatchSize;
        return true;
    }
    const bool digits_only = std::all_of(trimmed.begin(), trimmed.end(), [](char c) {
        return std::isdigit(static_cast<unsigned char>(c)) != 0;
    });
    errno = 0;
    char *endptr = nullptr;
    const long parsed = digits_only ? std::strtol(trimmed.c_str(), &endptr, 10) : 0;
    if (!digits_only || endptr == nullptr || *endptr != '\0' || errno == ERANGE ||
        parsed < 1 || parsed > kMaxDemagGpuPcgGraphBatchSize) {
        error = std::string(kDemagGpuPcgGraphBatchEnv) +
                " must be an integer in [1, " +
                std::to_string(kMaxDemagGpuPcgGraphBatchSize) + "], got '" +
                env_value + "'";
        return false;
    }
    batch_size = static_cast<int>(parsed);
    return true;
}

bool demag_gpu_pcg_diag_requested() noexcept
{
    const std::string value = to_lower_ascii(trim_ascii(std::getenv(kDemagGpuPcgDiagEnv)));
    return value == "1" || value == "true" || value == "yes" || value == "on";
}

#if !(FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI) && FULLMAG_HAS_CUDA_RUNTIME)
struct GpuDemagHyprePcgGraphSolver {};

bool create_demag_hypre_pcg_graph_solver_from_hierarchy(
    const GpuDemagAmgHierarchyView &hierarchy,
    int batch_size,
    std::shared_ptr<GpuDemagHyprePcgGraphSolver> &solver,
    GpuDemagHyprePcgGraphStats &stats,
    std::string &error)
{
    (void)hierarchy;
    (void)batch_size;
    solver.reset();
    stats = GpuDemagHyprePcgGraphStats{};
    error = "GPU HYPRE PCG graph solver requires MFEM MPI and CUDA runtime support";
    return false;
}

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
    std::string &error)
{
    (void)solver;
    (void)raw_stream;
    (void)d_b;
    (void)d_x;
    (void)rtol;
    (void)atol;
    (void)max_iter;
    (void)zero_initial_guess;
    result = GpuDemagHyprePcgGraphSolveResult{};
    error = "GPU HYPRE PCG graph solver requires MFEM MPI and CUDA runtime support";
    return false;
}

GpuDemagHyprePcgGraphStats read_demag_hypre_pcg_graph_stats(
    const GpuDemagHyprePcgGraphSolver &solver)
{
    (void)solver;
    return GpuDemagHyprePcgGraphStats{};
}
#endif

bool try_create_demag_hypre_pcg_graph_solver(
    const mfem::HypreParMatrix &A_par,
    const mfem::HypreBoomerAMG &amg,
    std::shared_ptr<GpuDemagHyprePcgGraphSolver> &solver,
    GpuDemagHyprePcgGraphStats &stats,
    std::string &ineligible_reason,
    std::string &error)
{
    solver.reset();
    stats = GpuDemagHyprePcgGraphStats{};
    ineligible_reason.clear();

    bool enabled = true;
    if (!resolve_demag_gpu_hypre_pcg_graph_mode(
            std::getenv(kDemagGpuHyprePcgGraphEnv), enabled, error)) {
        return false;
    }
    int batch_size = kDefaultDemagGpuPcgGraphBatchSize;
    if (!resolve_demag_gpu_hypre_pcg_graph_batch_size(
            std::getenv(kDemagGpuPcgGraphBatchEnv), batch_size, error)) {
        return false;
    }
    if (!enabled) {
        ineligible_reason = "disabled by " + std::string(kDemagGpuHyprePcgGraphEnv);
        return true;
    }

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI) && FULLMAG_HAS_CUDA_RUNTIME
    if constexpr (sizeof(HYPRE_Int) != sizeof(int) || sizeof(HYPRE_Complex) != sizeof(double)) {
        ineligible_reason = "HYPRE scalar/index ABI width is not 32-bit int / FP64 double";
        return true;
    }

    auto *par_A = static_cast<hypre_ParCSRMatrix *>(A_par);
    if (par_A == nullptr) {
        ineligible_reason = "A_par underlying hypre_ParCSRMatrix is null";
        return true;
    }
    int num_procs = 0;
    MPI_Comm_size(hypre_ParCSRMatrixComm(par_A), &num_procs);
    if (num_procs != 1) {
        ineligible_reason = "multi-rank MPI communicator (num_procs=" +
                            std::to_string(num_procs) + ")";
        return true;
    }

    const HYPRE_Solver amg_raw = static_cast<HYPRE_Solver>(amg);
    auto *amg_data = reinterpret_cast<hypre_ParAMGData *>(amg_raw);
    if (amg_data == nullptr) {
        ineligible_reason = "hypre_ParAMGData handle is null";
        return true;
    }
    if (hypre_ParAMGDataCycleType(amg_data) != 1) {
        ineligible_reason = "non-V-cycle BoomerAMG (cycle_type=" +
                            std::to_string(hypre_ParAMGDataCycleType(amg_data)) + ")";
        return true;
    }
    if (hypre_ParAMGDataMaxIter(amg_data) != 1 || hypre_ParAMGDataTol(amg_data) != 0.0) {
        ineligible_reason = "BoomerAMG preconditioner max_iter != 1 or tol != 0";
        return true;
    }
    if (hypre_ParAMGDataRelaxOrder(amg_data) != 0) {
        ineligible_reason = "CF relax_order != 0";
        return true;
    }
    if (hypre_ParAMGDataSmoothNumLevels(amg_data) != 0 ||
        hypre_ParAMGDataBlockMode(amg_data) != 0 ||
        hypre_ParAMGDataParticipate(amg_data) != 0 ||
        hypre_ParAMGDataAdditive(amg_data) >= 0 ||
        hypre_ParAMGDataMultAdditive(amg_data) >= 0 ||
        hypre_ParAMGDataSimple(amg_data) >= 0) {
        ineligible_reason = "unsupported BoomerAMG smooth/block/additive/participate mode";
        return true;
    }
    if (hypre_ParAMGDataPrintLevel(amg_data) != 0 || hypre_ParAMGDataLogging(amg_data) != 0) {
        ineligible_reason = "BoomerAMG diagnostic print_level/logging enabled";
        return true;
    }

    const HYPRE_Int num_levels = hypre_ParAMGDataNumLevels(amg_data);
    if (num_levels <= 0) {
        ineligible_reason = "invalid BoomerAMG num_levels=" + std::to_string(num_levels);
        return true;
    }

    const HYPRE_Int *grid_relax_type = hypre_ParAMGDataGridRelaxType(amg_data);
    const HYPRE_Int *num_grid_sweeps = hypre_ParAMGDataNumGridSweeps(amg_data);
    const HYPRE_Real *relax_weight = hypre_ParAMGDataRelaxWeight(amg_data);
    if (grid_relax_type == nullptr || num_grid_sweeps == nullptr) {
        ineligible_reason = "BoomerAMG grid_relax_type or num_grid_sweeps is null";
        return true;
    }
    if (grid_relax_type[1] != 18 || grid_relax_type[2] != 18 || grid_relax_type[3] != 18) {
        ineligible_reason = "BoomerAMG relax types are not l1-Jacobi (18): down=" +
                            std::to_string(grid_relax_type[1]) +
                            " up=" + std::to_string(grid_relax_type[2]) +
                            " coarse=" + std::to_string(grid_relax_type[3]);
        return true;
    }
    if (num_grid_sweeps[1] < 0 || num_grid_sweeps[2] < 0 || num_grid_sweeps[3] < 1) {
        ineligible_reason = "invalid BoomerAMG num_grid_sweeps";
        return true;
    }

    auto **A_array = hypre_ParAMGDataAArray(amg_data);
    auto **P_array = hypre_ParAMGDataPArray(amg_data);
    auto **R_array = hypre_ParAMGDataRArray(amg_data);
    auto **l1_norms = hypre_ParAMGDataL1Norms(amg_data);
    if (A_array == nullptr || l1_norms == nullptr) {
        ineligible_reason = "BoomerAMG A_array or l1_norms is null";
        return true;
    }
    if (num_levels > 1 && P_array == nullptr) {
        ineligible_reason = "BoomerAMG P_array is null for multi-level hierarchy";
        return true;
    }

    const int fine_rows = static_cast<int>(hypre_ParCSRMatrixNumRows(par_A));
    if (fine_rows <= 0 || !parcsr_has_empty_offd(par_A, "A_par", ineligible_reason)) {
        return true;
    }

    const HYPRE_Int restr_par = hypre_ParAMGDataRestriction(amg_data);
    GpuDemagAmgHierarchyView hierarchy;
    hierarchy.fine_rows = fine_rows;
    hierarchy.down_sweeps = static_cast<int>(num_grid_sweeps[1]);
    hierarchy.up_sweeps = static_cast<int>(num_grid_sweeps[2]);
    hierarchy.coarse_sweeps = static_cast<int>(num_grid_sweeps[3]);
    hierarchy.levels.resize(static_cast<size_t>(num_levels));

    // Pass 1: validate and extract A[l] and l1_norms[l] for every level.
    for (HYPRE_Int lvl = 0; lvl < num_levels; ++lvl) {
        if (!parcsr_has_empty_offd(A_array[lvl], "A_array", ineligible_reason)) {
            return true;
        }
        hypre_CSRMatrix *A_diag = hypre_ParCSRMatrixDiag(A_array[lvl]);
        const int level_rows = static_cast<int>(hypre_CSRMatrixNumRows(A_diag));
        if (lvl == 0 && level_rows != fine_rows) {
            ineligible_reason = "A_array[0] row count does not match A_par";
            return true;
        }
        auto &dst = hierarchy.levels[static_cast<size_t>(lvl)];
        if (!extract_device_csr_view(
                A_diag, level_rows, level_rows, "A_array", dst.A, ineligible_reason)) {
            return true;
        }
        hypre_Vector *l1_vec = l1_norms[lvl];
        if (l1_vec == nullptr ||
            hypre_VectorMemoryLocation(l1_vec) != HYPRE_MEMORY_DEVICE ||
            hypre_VectorSize(l1_vec) != level_rows ||
            hypre_VectorData(l1_vec) == nullptr) {
            ineligible_reason = "BoomerAMG l1_norms[" + std::to_string(lvl) +
                                "] is missing or not in HYPRE_MEMORY_DEVICE";
            return true;
        }
        dst.d_l1_norms = reinterpret_cast<const double *>(hypre_VectorData(l1_vec));
        dst.relax_weight = (relax_weight != nullptr && std::isfinite(relax_weight[lvl]))
            ? static_cast<double>(relax_weight[lvl])
            : 1.0;
    }

    // Pass 2: validate and extract P[l] and R[l] (P^T when restr_par == 0).
    for (HYPRE_Int lvl = 0; lvl + 1 < num_levels; ++lvl) {
        const int n_fine = hierarchy.levels[static_cast<size_t>(lvl)].A.rows;
        const int n_coarse = hierarchy.levels[static_cast<size_t>(lvl + 1)].A.rows;
        hypre_ParCSRMatrix *P_mat = P_array[lvl];
        hypre_ParCSRMatrix *R_mat = (R_array != nullptr && R_array[lvl] != nullptr)
            ? R_array[lvl]
            : P_mat;
        if (!parcsr_has_empty_offd(P_mat, "P_array", ineligible_reason) ||
            !parcsr_has_empty_offd(R_mat, "R_array", ineligible_reason)) {
            return true;
        }
        auto &dst = hierarchy.levels[static_cast<size_t>(lvl)];
        if (!extract_device_csr_view(
                hypre_ParCSRMatrixDiag(P_mat),
                n_fine,
                n_coarse,
                "P_array",
                dst.P,
                ineligible_reason)) {
            return true;
        }
        hypre_CSRMatrix *R_csr = (restr_par == 0)
            ? hypre_ParCSRMatrixDiagT(R_mat)
            : hypre_ParCSRMatrixDiag(R_mat);
        if (!extract_device_csr_view(
                R_csr,
                n_coarse,
                n_fine,
                restr_par == 0 ? "R_array.diagT" : "R_array.diag",
                dst.R,
                ineligible_reason)) {
            return true;
        }
    }

    if (!create_demag_hypre_pcg_graph_solver_from_hierarchy(
            hierarchy, batch_size, solver, stats, error)) {
        return false;
    }
    if (demag_gpu_pcg_diag_requested()) {
        std::fprintf(
            stderr,
            "fullmag: FEM GPU Poisson demag PCG graph fast path ready: "
            "levels=%d fine_rows=%d coarse_rows=%d batch=%d captured=%d "
            "sweeps=(%d,%d,%d) workspace_bytes=%llu\n",
            stats.num_levels,
            stats.fine_rows,
            stats.coarse_rows,
            stats.batch_size,
            stats.graph_captured ? 1 : 0,
            hierarchy.down_sweeps,
            hierarchy.up_sweeps,
            hierarchy.coarse_sweeps,
            static_cast<unsigned long long>(stats.device_bytes));
    }
    return true;
#else
    (void)A_par;
    (void)amg;
    ineligible_reason = "CUDA/MFEM MPI runtime unavailable";
    return true;
#endif
}

} // namespace fullmag::fem
