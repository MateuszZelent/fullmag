#pragma once

/*
 * Distributed MPI MUMPS elastic direct & BLR solver (MUMPS 5.8.1 via dmumps_c).
 *
 * Implements 04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §5.2.2–5.2.3:
 *   - Supports SYM = 1 (SPD), SYM = 2 (symmetric indefinite), SYM = 0 (unsymmetric).
 *   - Distributed assembled input (ICNTL(5) = 0, ICNTL(18) = 3) extracted directly
 *     from mfem::HypreParMatrix local row slices (diag + offd, upper triangle gj >= gi
 *     for symmetric matrices) WITHOUT gathering the matrix onto rank 0!
 *   - Parallel symbolic analysis & ParMETIS ordering:
 *       ICNTL(28) = 2, ICNTL(29) = 2 (with METIS ICNTL(7) = 5 fallback on np = 1).
 *   - Block Low-Rank (BLR) compression mode:
 *       ICNTL(35) = 1, CNTL(7) = 1e-9 (configurable tolerance) + optional distributed
 *       iterative refinement steps to certify <= 1e-11 residual.
 *   - Explicit lossless Sylvester inertia mode (for Task 13 HBAR spectrum slicing!):
 *       SYM = 2, ICNTL(13) = 1, ICNTL(24) = 1, ICNTL(35) = 0,
 *       reporting exact (n_neg, n_zero, n_pos) from INFOG(12) / INFOG(28) with INFOG(1) == 0.
 *   - Works across np = 1, 2, 4, ... MPI ranks, verifying distributed Euclidean residual
 *     and global force balance across MPI_Comm.
 */

#include <cstdint>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#if defined(MFEM_USE_MPI)
#include <mpi.h>
#endif

#if defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
#include <dmumps_c.h>
#endif

namespace fullmag::fem {

enum class MumpsSymmetryKind : uint8_t {
    Unsymmetric = 0u,        // SYM = 0
    Spd = 1u,                // SYM = 1
    SymmetricIndefinite = 2u // SYM = 2
};

struct MumpsElasticConfig {
    MumpsSymmetryKind symmetry = MumpsSymmetryKind::Spd;
    bool use_blr = true;
    double blr_tol = 1.0e-9; // CNTL(7)
    // Explicit lossless Sylvester inertia mode (Task 13 HBAR):
    // Forces SYM = 2, ICNTL(13) = 1, ICNTL(24) = 1, ICNTL(35) = 0!
    bool exact_sylvester_inertia = false;
    int max_refinement_steps = 2;
    double rel_tol = 1.0e-10;
    int workspace_relaxation_pct = 40; // ICNTL(14)
};

struct MumpsSylvesterInertia {
    bool valid = false;
    int64_t n_neg = 0;  // INFOG(12)
    int64_t n_zero = 0; // INFOG(28)
    int64_t n_pos = 0;  // N - n_neg - n_zero
    int infog_status = 0;
};

struct MumpsSolveDiagnostics {
    bool converged = false;
    int64_t global_ndofs = 0;
    int mpi_size = 1;
    double rel_residual = 0.0;
    double force_balance_rel = 0.0;
    int refinement_steps = 0;
    int icntl13 = 0;
    int icntl24 = 0;
    int icntl28 = 0;
    int icntl29 = 0;
    int icntl35 = 0;
    double cntl7 = 0.0;
    MumpsSylvesterInertia inertia{};
};

class MpiMumpsElasticSolver {
public:
    MpiMumpsElasticSolver() = default;
    ~MpiMumpsElasticSolver() { release(); }
    MpiMumpsElasticSolver(const MpiMumpsElasticSolver &) = delete;
    MpiMumpsElasticSolver &operator=(const MpiMumpsElasticSolver &) = delete;

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
    /// Factorize a distributed mfem::HypreParMatrix across its MPI communicator.
    bool factorize_hypre_par_matrix(
        const mfem::HypreParMatrix &a_par,
        const MumpsElasticConfig &config,
        std::string &error);

    /// Factorize distributed 0-based triplets across MPI_Comm.
    /// For symmetric modes (SYM = 1 or 2), entries with col < row are ignored automatically
    /// so callers may pass either full symmetric rows or upper-triangular rows safely.
    bool factorize_distributed_triplets(
        MPI_Comm comm,
        int64_t global_n,
        int64_t local_row_start,
        int64_t local_num_rows,
        const std::vector<int> &rows_0based,
        const std::vector<int> &cols_0based,
        const std::vector<double> &vals,
        const MumpsElasticConfig &config,
        std::string &error);

    /// Factorize a serial mfem::SparseMatrix (replicated or on MPI_COMM_SELF).
    /// When comm has size > 1, splits rows cleanly across ranks so MUMPS executes in parallel!
    bool factorize_sparse_matrix(
        MPI_Comm comm,
        const mfem::SparseMatrix &a_mat,
        const MumpsElasticConfig &config,
        std::string &error);

    /// Solve A * x = b for distributed mfem::HypreParVector, certifying true distributed
    /// residual norm and global force balance via a_par.Mult and MPI_Allreduce.
    bool solve_hypre_par_vector(
        const mfem::HypreParMatrix &a_par,
        const mfem::HypreParVector &b_par,
        mfem::HypreParVector &x_par,
        MumpsSolveDiagnostics &out_diag,
        std::string &error);

    /// Solve A * x = b for a full/replicated mfem::Vector across comm (broadcasting exact solution
    /// to all ranks and verifying true residual).
    bool solve_replicated_vector(
        const mfem::SparseMatrix &a_mat,
        const mfem::Vector &b,
        mfem::Vector &x,
        MumpsSolveDiagnostics &out_diag,
        std::string &error);
#endif

    void release() noexcept;

    bool is_factorized() const noexcept { return factorized_; }
    int64_t global_ndofs() const noexcept { return global_n_; }
    const MumpsSylvesterInertia &inertia() const noexcept { return inertia_; }
    int applied_icntl13() const noexcept { return applied_icntl13_; }
    int applied_icntl24() const noexcept { return applied_icntl24_; }
    int applied_icntl28() const noexcept { return applied_icntl28_; }
    int applied_icntl29() const noexcept { return applied_icntl29_; }
    int applied_icntl35() const noexcept { return applied_icntl35_; }
    double applied_cntl7() const noexcept { return applied_cntl7_; }
    std::string resolved_linear_solver_label() const {
        if (config_.exact_sylvester_inertia) {
            return "mumps_exact_inertia";
        }
        return config_.use_blr ? "mumps_blr" : "mumps_direct";
    }

private:
#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
    bool run_mumps_solve_gather_scatter(
        const double *b_local,
        double *x_local,
        std::string &error);
#endif

    bool factorized_ = false;
    MumpsElasticConfig config_{};
    int64_t global_n_ = 0;
    int64_t local_row_start_ = 0;
    int64_t local_num_rows_ = 0;
    int mpi_rank_ = 0;
    int mpi_size_ = 1;

    int applied_icntl13_ = 0;
    int applied_icntl24_ = 0;
    int applied_icntl28_ = 0;
    int applied_icntl29_ = 0;
    int applied_icntl35_ = 0;
    double applied_cntl7_ = 0.0;
    MumpsSylvesterInertia inertia_{};

#if defined(MFEM_USE_MPI)
    MPI_Comm comm_ = MPI_COMM_NULL;
    std::vector<int> recv_counts_;
    std::vector<int> displs_;
    std::vector<double> rhs_global_rank0_;
#endif

#if defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
    DMUMPS_STRUC_C id_{};
    bool mumps_initialized_ = false;
    std::vector<MUMPS_INT> irn_loc_;
    std::vector<MUMPS_INT> jcn_loc_;
    std::vector<double> a_loc_;
#endif
};

} // namespace fullmag::fem
