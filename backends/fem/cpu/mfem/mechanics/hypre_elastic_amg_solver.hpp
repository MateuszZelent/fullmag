#pragma once

/*
 * Distributed MPI HyprePCG + HypreBoomerAMG elastic solver.
 *
 * Implements 04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §5.2.2:
 *   - Distributed mfem::HypreBoomerAMG configured with
 *       amg.SetElasticityOptions(&par_fespace_mech)
 *     (6 distributed geometric RBM vectors on ParFiniteElementSpace in Ordering::byVDIM),
 *     PMIS coarsening (SetCoarsening(8)), aggressive coarsening on level 0
 *     (SetAggressiveCoarsening(1)), and hybrid l1-Gauss-Seidel smoother (SetRelaxType(8)).
 *   - Supports both elastodynamics (cM > 0, strictly SPD, NEVER pinning/projecting RBMs)
 *     and quasistatics (clamped OR free-body with distributed Fredholm check, distributed
 *     6-DOF pivoted isostatic pinning via HypreParMatrix::EliminateRowsCols, and 2-pass
 *     distributed M-orthogonal RBM projection via MPI_Allreduce).
 *   - Certifies true distributed unpreconditioned Euclidean residual ||B - A X||_2 / ||B||_2.
 */

#include <cstdint>
#include <memory>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#if defined(MFEM_USE_MPI)
#include <mpi.h>
#endif

namespace fullmag::fem {

struct MpiHypreElasticAmgConfig {
    double rtol = 1.0e-11;
    double atol = 1.0e-30;
    int max_iterations = 2000;
    bool use_elasticity_options = true;
    int coarsen_type = 8;          // PMIS
    int aggressive_coarsening = 1; // Level-0 aggressive coarsening (reduces 3D C_op)
    int relax_type = 8;            // Symmetric hybrid l1-Gauss-Seidel
    double fredholm_tol = 1.0e-11;
};

struct MpiHypreElasticAmgDiagnostics {
    bool converged = false;
    bool used_elasticity_options = false;
    int iterations = 0;
    int mpi_size = 1;
    int num_rbms = 0;
    int64_t global_ndofs = 0;
    double rel_residual = 0.0;
    double fredholm_defect = 0.0;
    double rbm_orthogonality = 0.0;
};

class MpiHypreElasticAmgSolver {
public:
    MpiHypreElasticAmgSolver() = default;
    ~MpiHypreElasticAmgSolver() = default;
    MpiHypreElasticAmgSolver(const MpiHypreElasticAmgSolver &) = delete;
    MpiHypreElasticAmgSolver &operator=(const MpiHypreElasticAmgSolver &) = delete;

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
    /// Solve a distributed SPD elastic system A_par * x_par = b_par (elastodynamics cM > 0
    /// or clamped quasistatics where essential BCs are already eliminated in A_par and b_par).
    /// NEVER pins or projects RBMs!
    bool solve_spd(
        mfem::HypreParMatrix &a_par,
        const mfem::HypreParVector &b_par,
        mfem::ParFiniteElementSpace &par_fespace_mech,
        const MpiHypreElasticAmgConfig &config,
        mfem::HypreParVector &x_par,
        MpiHypreElasticAmgDiagnostics &out_diag,
        std::string &error) const;

    /// Build 6 distributed M-orthonormal geometric rigid-body mode vectors on a free
    /// ParFiniteElementSpace (Ordering::byVDIM) using M_par.Mult + MPI_Allreduce.
    static bool build_distributed_rbm_basis(
        mfem::ParFiniteElementSpace &par_fespace_mech,
        const mfem::HypreParMatrix &m_par,
        std::vector<std::unique_ptr<mfem::HypreParVector>> &out_rbms,
        std::string &error);

    /// Select 6 globally well-conditioned true DOFs via distributed row-pivoted Gram-Schmidt
    /// on the 6 RBM vectors (returning only the local true-DOF indices owned by this rank).
    static bool select_distributed_rbm_pin_tdofs(
        MPI_Comm comm,
        const std::vector<std::unique_ptr<mfem::HypreParVector>> &rbms,
        mfem::Array<int> &out_local_pin_tdofs,
        std::string &error);

    /// Two-pass distributed M-orthogonal RBM projection:
    ///   x <- x - sum_m R_m * (R_m^T M x)
    /// Returns ||R^T M x||_2 / (||x||_M + 1e-30).
    static double project_distributed_rbms_m_orthogonal(
        MPI_Comm comm,
        const mfem::HypreParMatrix &m_par,
        const std::vector<std::unique_ptr<mfem::HypreParVector>> &rbms,
        mfem::HypreParVector &in_out_x);

    /// Solve a distributed free-body quasistatic elastic system K_par * x = b_par
    /// with strict distributed Fredholm compatibility check, distributed 6-DOF isostatic
    /// pinning, HyprePCG + HypreBoomerAMG(SetElasticityOptions), 2-pass distributed
    /// M-orthogonal RBM projection, and true distributed residual certification!
    bool solve_free_body_quasistatic(
        const mfem::HypreParMatrix &k_par,
        const mfem::HypreParMatrix &m_par,
        const mfem::HypreParVector &b_par,
        mfem::ParFiniteElementSpace &par_fespace_mech,
        const MpiHypreElasticAmgConfig &config,
        mfem::HypreParVector &x_par,
        MpiHypreElasticAmgDiagnostics &out_diag,
        std::string &error) const;
#endif
};

} // namespace fullmag::fem
