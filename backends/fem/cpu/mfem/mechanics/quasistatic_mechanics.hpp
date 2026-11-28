#pragma once

/*
 * FEM CPU quasistatic mechanics solver:
 *   - Baseline single-process CPU SPD solver: HyprePCG + HypreBoomerAMG
 *     (SetElasticityOptions on MPI_COMM_SELF) and exact sparse/dense Cholesky/LDL^T
 *     direct fallback for small-to-medium systems,
 *   - Strict per-component Fredholm compatibility check before RBM projection,
 *   - Exact 3-2-1 Q_s-rotated isostatic pin solve for d_null == 6 free bodies,
 *   - Exact zero-penalty M-orthogonal nullspace augmentation for 1 <= d_null < 6
 *     (RollerSymmetry d=3, easy-axis K_rot d=4),
 *   - 2-pass M_s-orthogonal post-projection achieving ||R_M^T M U|| / ||U||_M <= 1e-14,
 *   - Strict fail-closed on non-convergence or indefinite static Hessian,
 *   - Cancellation-free projected primal-dual energy increment Delta E_mech* for PGBB/NCG.
 */

#include "core/fem_mechanical_mesh.hpp"
#include "core/fem_mechanical_solver_policy.hpp"
#include "cpu/mfem/mechanics/elastic_operators.hpp"

#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK

struct QuasistaticSolveDiagnostics {
    double relative_residual = 0.0;
    double max_fredholm_defect = 0.0;
    double max_rbm_orthogonality = 0.0;
    int linear_iterations = 0;
    int total_rbm_nullspace_dim = 0;
    double e_el_j = 0.0;
    double e_mel_j = 0.0;
    bool converged = false;
};

/// Reusable baseline CPU SPD linear solver (HyprePCG + HypreBoomerAMG SetElasticityOptions
/// on MPI_COMM_SELF, or exact dense/banded Cholesky/LDL^T direct solve for small-to-medium systems).
/// Strictly verifies true unpreconditioned residual and fails closed on non-convergence or non-SPD.
bool solve_cpu_spd_linear_system(
    const mfem::SparseMatrix &a_mat,
    const mfem::Vector &rhs,
    const std::vector<int> &ess_dofs,
    const std::vector<double> &ess_vals,
    const FemMechanicalSolverPolicy &policy,
    const mfem::FiniteElementSpace *u_fespace_for_amg,
    mfem::Vector &out_x,
    double &out_rel_residual,
    int &out_iterations,
    std::string &error);

/// Exact Cholesky / symmetric indefinite LDL^T solver for a dense N x N system (row-major).
/// Fails closed if singular or (when require_spd == true) non-positive-definite.
bool solve_dense_symmetric_system(
    int n,
    std::vector<double> a_row_major,
    const std::vector<double> &b,
    bool require_spd,
    std::vector<double> &out_x,
    std::string &error);

class QuasistaticMechanicsSolver {
public:
    bool initialize(
        MechanicalSubMeshSpace &mesh_space,
        FemElasticOperators &ops,
        const MechanicalConstraintSet &constraints,
        const FemMechanicalSolverPolicy &policy,
        std::string &error);

    /// Solve static equilibrium (K + K_rot(m)) U = f_mel(m) + f_ext
    /// with strict per-component Fredholm check, 3-2-1 Q_s pin (d=6) / exact M-orthogonal
    /// augmentation (1<=d<6), and 2-pass M_s-orthogonal post-projection.
    bool solve_equilibrium(
        const double *m_parent_soa,
        uint32_t n_parent_nodes,
        const mfem::Vector *f_ext_opt,
        mfem::Vector &out_u_mech,
        mfem::Vector &out_f_total,
        QuasistaticSolveDiagnostics &out_diag,
        std::string &error);

    /// Solve static equilibrium for a given total nodal load vector f_total (without reassembling f_mel).
    bool solve_for_load(
        const mfem::Vector &f_total,
        const mfem::SparseMatrix *k_rot_opt,
        mfem::Vector &out_u_mech,
        QuasistaticSolveDiagnostics &out_diag,
        std::string &error);

    /// Projected primal-dual energy increment Delta E_mech*(m1, m0) for PGBB / NCG line search
    /// (04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §1.5):
    ///   Delta E_mech* = -0.5*(f1 - f0)^T (U1 + U0) - 0.5*(r1 + r0)^T (U1 - U0) + delta_e_mel0
    /// where r_k = K_stat U_k - f_k on unconstrained DOFs.
    double compute_primal_dual_energy_increment(
        const mfem::Vector &u0,
        const mfem::Vector &f0,
        const mfem::Vector &u1,
        const mfem::Vector &f1,
        const mfem::SparseMatrix *k_rot_opt = nullptr,
        double delta_e_mel0_j = 0.0) const;

    /// Project U_mech orthogonal to every component's M_s-orthonormal RBM basis (2-pass MGS)
    /// and return max_s ||R_{M,s}^T M_s U_s||_2 / (||U_s||_{M_s} + eps_min).
    double project_rbm_m_orthogonal(mfem::Vector &in_out_u_mech) const;

    const MechanicalSubMeshSpace *mesh_space() const noexcept { return mesh_space_; }

private:
    MechanicalSubMeshSpace *mesh_space_ = nullptr;
    FemElasticOperators *ops_ = nullptr;
    MechanicalConstraintSet constraints_{};
    FemMechanicalSolverPolicy policy_{};
    bool rbms_initialized_ = false;
};

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem
