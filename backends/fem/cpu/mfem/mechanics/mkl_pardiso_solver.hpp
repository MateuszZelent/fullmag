#pragma once

/*
 * FEM CPU Intel oneMKL PARDISO direct & Frozen-Factor PCG elastic solver.
 *
 * Implements 04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §5.1 and
 * 06-audyt-fizyczny-i-numeryczny.md §3.1 & §3.5:
 *   - Strictly linked against Fullmag::MklGnuThread (GNU libgomp.so ONLY,
 *     ZERO libiomp5.so in ldd and live /proc/self/maps).
 *   - Exact pardiso_64 (MKL_INT64, 0-based iparm[34]=1) iparm[64] contracts:
 *       * SPD mtype = 2 In-Core (iparm[59]=0):
 *           upper_triangle_csr_with_diagonal, iparm[23]=1, iparm[24]=2,
 *           iparm[10]=0, iparm[12]=0, iparm[1]=3, iparm[34]=1.
 *       * Symmetric indefinite mtype in {-2, 6, -4}:
 *           upper_triangle_csr_with_diagonal, iparm[23]=0, iparm[24]=0,
 *           iparm[10]=1, iparm[12]=1, iparm[20]=1.
 *       * Non-symmetric / complex general mtype in {11, 13} In-Core:
 *           full_csr_with_diagonal, iparm[23]=10, iparm[24]=0,
 *           iparm[10]=1, iparm[12]=1.
 *       * NVMe Out-Of-Core iparm[59] in {1, 2}:
 *           MUST zero iparm[23]=0 AND iparm[24]=0, thread-safe mutex + RAII
 *           ScopedOocEnvGuard, isolated /tmp scratch dir cleaned in release()/dtor,
 *           MKL_PARDISO_OOC_MAX_CORE_SIZE=16 ONLY when iparm[59]==2 (NOT Auto OOC 1!).
 *   - Persistent ia_mkl_ / ja_mkl_ / values_ / work buffers with NUMA First-Touch
 *     (ZERO heap allocations inside solve()).
 *   - Inspector-Executor Sparse BLAS (mkl_sparse_d_create_csr + mkl_sparse_set_mv_hint
 *     + mkl_sparse_optimize + mkl_sparse_d_mv) for symmetric upper-triangular SpMV.
 *   - Frozen-Factor PCG with explicitly recomputed Euclidean residual acceptance:
 *       ||b - K_tilde * x_k||_2 <= rel_tol * ||b||_2 + abs_tol
 *     (budgets 12 / 24, automatic phase=22 refactorization on window/budget exhaustion,
 *     truthful max_pcg_iters and dt_refactor_count telemetry).
 */

#include <array>
#include <cstdint>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
#include <mkl_spblas.h>
#endif

namespace fullmag::fem {

enum class MklCsrStorageKind : uint8_t {
    UpperTriangleWithDiagonal = 0u,
    FullWithDiagonal = 1u,
};

struct FemOmpRuntimeMapsReport {
    bool has_libgomp = false;
    bool has_libiomp5 = false;
    bool has_mkl_gnu_thread = false;
    bool has_mkl_intel_thread = false;
    std::string libgomp_path;
};

/// Inspect live /proc/self/maps inside the running process to certify GNU libgomp.so
/// and absence of Intel libiomp5.so / libmkl_intel_thread.so.
FemOmpRuntimeMapsReport inspect_fem_proc_self_maps_omp_hygiene();

/// Parse FULLMAG_FEM_MKL_PARDISO_OOC_MODE environment variable:
///   unset / "0" / "incore" => 0 (In-Core)
///   "1" / "auto"           => 1 (Auto OOC)
///   "2" / "forced" / "ooc" => 2 (Forced NVMe OOC)
int64_t parse_fem_mkl_ooc_mode_env();

/// Real/complex CSR container for MKL PARDISO (0-based indexing).
struct MklCsrMatrixData {
    int64_t n = 0;
    MklCsrStorageKind storage = MklCsrStorageKind::UpperTriangleWithDiagonal;
    bool is_complex = false;
    std::vector<int64_t> ia;
    std::vector<int64_t> ja;
    std::vector<double> values; // length ja.size() (real) or 2*ja.size() (interleaved re,im)
};

/// Union upper-triangular CSR (with explicit diagonal in every row) for elastodynamics
/// K_tilde(dt) = cM*M + cD*D + cK*(K + use_krot*K_rot).
struct MklUnionUpperCsrTriple {
    int64_t n = 0;
    std::vector<int64_t> ia;
    std::vector<int64_t> ja;
    std::vector<double> m_val;
    std::vector<double> d_val;
    std::vector<double> k_val;
    std::vector<double> krot_val; // empty if no K_rot
};

#if FULLMAG_HAS_MFEM_STACK

/// Convert a symmetric mfem::SparseMatrix into MKL upper-triangular CSR (j >= i),
/// sorted ascending by column per row, with an explicit diagonal entry j == i in every row.
/// If ess_mask is non-empty, performs symmetric essential elimination setting diagonal = diag_scale.
bool upper_triangle_csr_with_diagonal(
    const mfem::SparseMatrix &mat,
    const std::vector<uint8_t> *ess_mask,
    double diag_scale,
    MklCsrMatrixData &out,
    std::string &error);

/// Convert a general (potentially non-symmetric) mfem::SparseMatrix into full CSR,
/// sorted ascending by column per row, with an explicit diagonal entry j == i in every row.
bool full_csr_with_diagonal(
    const mfem::SparseMatrix &mat,
    MklCsrMatrixData &out,
    std::string &error);

/// Build the union upper-triangular CSR pattern covering M, D, K (and optional K_rot)
/// with sorted ascending columns, explicit diagonal in every row, and symmetric essential
/// elimination (setting M(ess,ess) = diag_scale_m, D(ess,ess) = 0, K(ess,ess) = 0 so
/// K_tilde(ess,ess) = cM * diag_scale_m > 0).
bool build_union_upper_csr_triple(
    const mfem::SparseMatrix &m_mat,
    const mfem::SparseMatrix &d_mat,
    const mfem::SparseMatrix &k_mat,
    const mfem::SparseMatrix *k_rot_opt,
    const std::vector<uint8_t> &ess_mask,
    MklUnionUpperCsrTriple &out,
    double &out_ess_diag_m,
    std::string &error);

/// Select d_null well-conditioned free DOFs (using pivoted QR / Gram-Schmidt on rows of R)
/// so that pinning those d_null DOFs removes the exact rigid-body nullspace span(R) while
/// preserving strict SPD (mtype = 2) with zero extra fill-in!
bool select_pivoted_rbm_pin_dofs(
    int n_vdofs,
    const std::vector<int> &comp_dofs,
    const std::vector<std::vector<double>> &rbm_basis_rotated,
    const std::vector<uint8_t> &ess_mask,
    std::vector<int> &out_pin_dofs,
    std::string &error);

#endif // FULLMAG_HAS_MFEM_STACK

/// Configuration for Frozen-Factor PCG and OOC RAM budget.
struct CpuMklPardisoConfig {
    int64_t ooc_mode = 0; // 0 = In-Core, 1 = Auto OOC, 2 = Forced NVMe OOC
    double rel_tol = 1.0e-11;
    double abs_tol = 1.0e-30;
    double dt_refactor_min_ratio = 0.80;
    double dt_refactor_max_ratio = 1.25;
    uint32_t max_frozen_pcg_iters = 12u;
    uint64_t ram_budget_mb = 0u; // 0 => auto (or env FULLMAG_FEM_MKL_PARDISO_RAM_BUDGET_MB)
};

struct CpuMklFrozenPcgResult {
    bool converged = false;
    bool used_frozen_pcg = false;
    bool triggered_refactor = false;
    uint32_t pcg_iters = 0u;
    double true_rel_residual = 0.0;
    double true_abs_residual = 0.0;
    std::vector<double> iter_rel_residual_history;
};

/// Wrapper around Intel oneMKL Inspector-Executor Sparse BLAS (`mkl_sparse_d_mv`)
/// for symmetric upper-triangular or general CSR matrices.
class MklInspectorExecutorSpMV {
public:
    MklInspectorExecutorSpMV() = default;
    ~MklInspectorExecutorSpMV() { release(); }
    MklInspectorExecutorSpMV(const MklInspectorExecutorSpMV &) = delete;
    MklInspectorExecutorSpMV &operator=(const MklInspectorExecutorSpMV &) = delete;

    /// Bind CSR arrays (copies indices into 32-bit MKL_INT and values with NUMA First-Touch)
    /// and invokes mkl_sparse_set_mv_hint + mkl_sparse_optimize.
    bool initialize(
        int64_t n,
        MklCsrStorageKind storage,
        const std::vector<int64_t> &ia,
        const std::vector<int64_t> &ja,
        const std::vector<double> &values,
        int expected_calls,
        std::string &error);

    /// Update matrix values in-place (parallel OpenMP) and refresh MKL sparse handle.
    bool update_values(const std::vector<double> &values, std::string &error);

    /// Compute y = alpha * A * x + beta * y using mkl_sparse_d_mv.
    bool apply(
        const double *x,
        double *y,
        double alpha,
        double beta,
        std::string &error) const;

    void release() noexcept;
    bool ready() const noexcept { return ready_; }
    int64_t n() const noexcept { return n_; }

private:
    bool ready_ = false;
    int64_t n_ = 0;
    MklCsrStorageKind storage_ = MklCsrStorageKind::UpperTriangleWithDiagonal;
    int expected_calls_ = 10000;
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
    std::vector<MKL_INT> rows_start_;
    std::vector<MKL_INT> rows_end_;
    std::vector<MKL_INT> cols_;
    std::vector<double> vals_;
    sparse_matrix_t handle_ = nullptr;
    struct matrix_descr descr_{};
#endif
};

class CpuMklPardisoSolver {
public:
    CpuMklPardisoSolver();
    ~CpuMklPardisoSolver();
    CpuMklPardisoSolver(const CpuMklPardisoSolver &) = delete;
    CpuMklPardisoSolver &operator=(const CpuMklPardisoSolver &) = delete;

    // A fixed linear preconditioner must never spill to disk, perturb
    // pivots or apply a right-hand-side-dependent refinement.
    enum class FactorPolicy { Standard, FixedInCore };

    /// Factorize a general CSR matrix (phase = 11 analysis + phase = 22 numerical factorization).
    /// Automatically enforces exact iparm[64] contracts per mtype & ooc_mode and verifies
    /// RAM budget escalation to OOC if configured.
    bool factorize_csr(
        int64_t n,
        int64_t mtype,
        int64_t ooc_mode,
        const std::vector<int64_t> &ia,
        const std::vector<int64_t> &ja,
        const std::vector<double> &values,
        std::string &error,
        uint64_t ram_budget_mb = 0u,
        FactorPolicy policy = FactorPolicy::Standard);

    /// Factorize a real SPD or symmetric indefinite mfem::SparseMatrix (extracts upper triangle
    /// with explicit diagonal and runs phase = 11 + phase = 22).
#if FULLMAG_HAS_MFEM_STACK
    bool factorize_sparse_matrix(
        const mfem::SparseMatrix &mat,
        int64_t mtype,
        int64_t ooc_mode,
        const std::vector<uint8_t> *ess_mask,
        double diag_scale,
        std::string &error,
        uint64_t ram_budget_mb = 0u);
#endif

    /// Update numerical values (same sparsity pattern!) and run phase = 22 ONLY (skipping phase = 11!).
    bool refactorize_numeric(const std::vector<double> &new_values, std::string &error);

    /// Direct back-substitution (phase = 33) using persistent internal buffers (ZERO heap allocations!).
    bool solve_csr(const double *rhs, double *sol, std::string &error);

    /// Initialize elastodynamics union-pattern operators (M, D, K, optional K_rot), run initial
    /// phase = 11 + phase = 22 at (cM_ref, cD_ref, cK_ref, dt_ref), and pre-allocate ALL
    /// Frozen-Factor PCG work vectors with NUMA First-Touch.
    bool initialize_dynamic_operators(
        const MklUnionUpperCsrTriple &triple,
        const CpuMklPardisoConfig &config,
        double cM_ref,
        double cD_ref,
        double cK_ref,
        double dt_ref,
        bool use_krot,
        std::string &error);

    /// Update K_rot values in-place (same union sparsity pattern) for dynamic operators.
    bool update_dynamic_krot_values(const std::vector<double> &new_krot_val, std::string &error);

    /// Solve K_tilde(dt) * x = b using:
    ///   - Direct phase = 33 when dt == dt_ref (and K_rot unchanged) and !force_pcg,
    ///   - Frozen-Factor PCG (phase = 33 preconditioner + mkl_sparse_d_mv Inspector-Executor SpMV)
    ///     whose ONLY acceptance criterion is the explicitly recomputed Euclidean residual:
    ///         ||b - K_tilde * x_k||_2 <= rel_tol * ||b||_2 + abs_tol
    ///   - Automatic phase = 22 refactorization (skipping phase = 11!) upon window or budget exhaustion!
    bool solve_dynamic_frozen_pcg(
        const double *rhs,
        double *sol,
        bool has_initial_guess,
        double dt_s,
        double cM,
        double cD,
        double cK,
        bool use_krot,
        bool force_pcg,
        bool record_history,
        CpuMklFrozenPcgResult &out_result,
        std::string &error);

    /// Apply current K_tilde via Inspector-Executor mkl_sparse_d_mv.
    bool apply_current_spmv(const double *x, double *y, std::string &error) const;

    /// Release PARDISO handle (phase = -1), MKL SpMV handles, and remove any temp OOC scratch dir.
    void release() noexcept;

    // Inspection & provenance accessors
    bool is_factorized() const noexcept { return factorized_; }
    int64_t n() const noexcept { return n_; }
    int64_t mtype() const noexcept { return mtype_; }
    int64_t ooc_mode() const noexcept { return ooc_mode_; }
    MklCsrStorageKind storage_kind() const noexcept { return storage_kind_; }
    std::string storage_kind_label() const;
    std::string resolved_linear_solver_label() const;
    int64_t iparm(int index) const noexcept {
        return (index >= 0 && index < 64) ? iparm_[index] : 0;
    }
    int64_t nnz_factor() const noexcept { return iparm_[17]; }
    int64_t peak_memory_kib() const noexcept { return peak_memory_kib_; }
    const std::string &ooc_temp_dir() const noexcept { return ooc_temp_dir_; }
    const std::string &ooc_cfg_path() const noexcept { return ooc_cfg_path_; }
    bool ooc_cfg_had_16mb_cap() const noexcept { return ooc_cfg_had_16mb_cap_; }
    double dt_ref() const noexcept { return dt_ref_; }
    uint32_t max_pcg_iters_observed() const noexcept { return max_pcg_iters_observed_; }
    uint32_t dt_refactor_count() const noexcept { return dt_refactor_count_; }
    double max_rel_residual_observed() const noexcept { return max_rel_residual_observed_; }

private:
    bool configure_ooc_scratch(int64_t ooc_mode, std::string &error);
    void cleanup_ooc_scratch() noexcept;
    void populate_iparm_for_mode(int64_t mtype, int64_t ooc_mode);
    void assemble_ktilde_values(double cM, double cD, double cK, bool use_krot);

    void *pt_[64]{};
    int64_t iparm_[64]{};
    bool factorized_ = false;
    int64_t n_ = 0;
    int64_t mtype_ = 2;
    int64_t ooc_mode_ = 0;
    bool is_complex_ = false;
    MklCsrStorageKind storage_kind_ = MklCsrStorageKind::UpperTriangleWithDiagonal;
    int64_t peak_memory_kib_ = 0;
    double matrix_scale_ = 1.0; // Exact power-of-2 scale so max|A_scaled| in [1, 2) (zero IEEE-754 rounding!)

    // Persistent 0-based CSR arrays for pardiso_64 (ZERO heap allocation in solve!)
    std::vector<long long int> ia_mkl_;
    std::vector<long long int> ja_mkl_;
    std::vector<double> values_;
    std::vector<double> rhs_scratch_;

    // OOC scratch paths
    std::string ooc_temp_dir_;
    std::string ooc_data_prefix_;
    std::string ooc_cfg_path_;
    bool ooc_cfg_had_16mb_cap_ = false;

    // Dynamic Frozen-Factor PCG state & persistent work vectors (NUMA First-Touch)
    bool dynamic_ready_ = false;
    CpuMklPardisoConfig dyn_config_{};
    MklUnionUpperCsrTriple dyn_triple_{};
    std::vector<double> dyn_ktilde_val_;
    bool dyn_krot_dirty_ = false;
    double dt_ref_ = 0.0;
    double cM_ref_ = 0.0;
    double cD_ref_ = 0.0;
    double cK_ref_ = 0.0;
    double last_assembled_cM_ = -1.0;
    double last_assembled_cD_ = -1.0;
    double last_assembled_cK_ = -1.0;
    bool last_assembled_use_krot_ = false;

    MklInspectorExecutorSpMV spmv_;
    std::vector<double> pcg_r_;
    std::vector<double> pcg_r_true_;
    std::vector<double> pcg_z_;
    std::vector<double> pcg_p_;
    std::vector<double> pcg_q_;
    std::vector<double> pcg_ax_;

    uint32_t max_pcg_iters_observed_ = 0u;
    uint32_t dt_refactor_count_ = 0u;
    double max_rel_residual_observed_ = 0.0;
};

} // namespace fullmag::fem
