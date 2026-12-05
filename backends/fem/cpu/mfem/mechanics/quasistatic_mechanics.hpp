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
#include "cpu/mfem/mechanics/mkl_pardiso_solver.hpp"
#include "cpu/mfem/mechanics/mumps_elastic_solver.hpp"
#include "cpu/mfem/mechanics/piezo_operators.hpp"

#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK

/// Local nodal orthogonal rotation plan for enforcing arbitrary-normal oblique
/// RollerSymmetry constraints (n . u = 0) and/or 3-2-1 Q_s isostatic pins in
/// sparse O(nnz) matrix form compatible with HyprePCG + HypreBoomerAMG.
struct NodalRotationConstraintPlan {
    // Map scalar node index -> 3x3 proper orthogonal matrix Q (columns = local frame in lab coords,
    // u_lab = Q * u_local, A_local = Q^T * A_lab * Q, b_local = Q^T * b_lab).
    std::unordered_map<int, Mat3> node_rotations;
    std::vector<int> rotated_ess_dofs;
    std::vector<double> rotated_ess_vals;
    // All constrained unit normals per scalar node (for velocity/displacement tangent projection).
    std::unordered_map<int, std::vector<Vec3>> node_roller_normals;
};

/// Build a NodalRotationConstraintPlan from essential BCs and general oblique roller constraints.
/// Fails closed if a non-zero Dirichlet constraint conflicts with an oblique roller on the same node.
bool build_oblique_roller_rotation_plan(
    int n_vdofs,
    const MechanicalConstraintSet &constraints,
    NodalRotationConstraintPlan &out_plan,
    std::string &error);

/// Apply nodal orthogonal congruence A_local = Q^T * A_lab * Q to a byVDIM SparseMatrix in O(nnz).
void apply_nodal_rotations_to_sparse_matrix(
    const mfem::SparseMatrix &a_lab,
    const std::unordered_map<int, Mat3> &node_rotations,
    mfem::SparseMatrix &out_a_local);

/// Apply nodal orthogonal right-rotation B_local = B_lab * Q to a rectangular (N_p x N_u) SparseMatrix.
void apply_nodal_rotations_to_b_matrix(
    const mfem::SparseMatrix &b_lab,
    const std::unordered_map<int, Mat3> &node_rotations,
    mfem::SparseMatrix &out_b_local);

/// Rotate a byVDIM vector from lab frame to local rotated frame: v_local = Q^T * v_lab.
void rotate_vector_lab_to_local(
    const std::unordered_map<int, Mat3> &node_rotations,
    const mfem::Vector &v_lab,
    mfem::Vector &out_v_local);

/// Rotate a byVDIM vector from local rotated frame back to lab frame: v_lab = Q * v_local.
void rotate_vector_local_to_lab(
    const std::unordered_map<int, Mat3> &node_rotations,
    const mfem::Vector &v_local,
    mfem::Vector &out_v_lab);

/// Project a lab-frame byVDIM vector onto the tangent plane of all oblique roller constraints.
void project_vector_oblique_rollers(
    const NodalRotationConstraintPlan &plan,
    mfem::Vector &in_out_v_lab);

struct NonlinearMechanicsConfig {
    uint32_t max_iterations = 25u;
    uint32_t load_steps = 1u;
    double rtol = 1.0e-10;
    double atol = 1.0e-12;
};

struct QuasistaticSolveDiagnostics {
    double relative_residual = 0.0;
    double pressure_residual_rel = 0.0;
    double gauss_residual_norm = 0.0;
    double max_fredholm_defect = 0.0;
    double max_rbm_orthogonality = 0.0;
    int linear_iterations = 0;
    int total_rbm_nullspace_dim = 0;
    double e_el_j = 0.0;
    double e_mel_j = 0.0;
    double e_elec_j = 0.0;
    double h_piezo_j = 0.0;
    double max_abs_phi_e_v = 0.0;
    bool converged = false;
    std::string resolved_linear_solver;
    // v2.2 finite-strain & Schoenberg telemetry:
    uint32_t newton_iterations = 0u;
    double newton_rel_residual = 0.0;
    double interface_energy_j = 0.0;
    double min_deformation_jacobian = 1.0;
    double max_green_lagrange_strain = 0.0;
};

/// Symmetric linear solver supporting both SPD (allow_indefinite == false) and symmetric indefinite
/// (allow_indefinite == true: MKL PARDISO mtype=-2, MUMPS SymmetricIndefinite, dense LU, or HyprePCG).
bool solve_cpu_symmetric_linear_system(
    const mfem::SparseMatrix &a_mat,
    const mfem::Vector &rhs,
    const std::vector<int> &ess_dofs,
    const std::vector<double> &ess_vals,
    const FemMechanicalSolverPolicy &policy,
    const mfem::FiniteElementSpace *u_fespace_for_amg,
    bool allow_indefinite,
    mfem::Vector &out_x,
    double &out_rel_residual,
    int &out_iterations,
    std::string &error);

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
        std::string &error,
        const FemPiezoOperators *piezo_ops = nullptr);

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
        std::string &error,
        mfem::Vector *out_p_mech = nullptr,
        double eval_time_s = 0.0,
        mfem::Vector *out_phi_cond = nullptr);

    /// Solve static equilibrium for a given total nodal load vector f_total (without reassembling f_mel).
    bool solve_for_load(
        const mfem::Vector &f_total,
        const mfem::SparseMatrix *k_rot_opt,
        mfem::Vector &out_u_mech,
        QuasistaticSolveDiagnostics &out_diag,
        std::string &error,
        mfem::Vector *out_p_mech = nullptr,
        double eval_time_s = 0.0,
        mfem::Vector *out_phi_cond = nullptr);

    /// Exact cancellation-free primal-dual energy increment Delta E_mech*(m1, m0) for PGBB / NCG
    /// (04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §1.5):
    ///   Delta E_mech* = -0.5*(f1 - f0)^T (U1 + U0) + 0.5*(r1 + r0)^T (U1 - U0)
    ///                   + 0.5*(U0^T (k_rot1_u1 - k_rot0_u0) - (U1 - U0)^T k_rot0_u0)
    ///                   + delta_e_mel0_j
    /// where r_k = (K + K_rot(m_k)) U_k - f_k over ALL DOFs (preserving exact non-zero Dirichlet work!).
    /// For Taylor-Hood mixed u-p, pass p0_opt / p1_opt so r_u includes B^T p and exact pressure
    /// residual correction -0.5*(p1 + p0)^T (r_p1 - r_p0) is included.
    double compute_primal_dual_energy_increment(
        const mfem::Vector &u0,
        const mfem::Vector &f0,
        const mfem::Vector &u1,
        const mfem::Vector &f1,
        const mfem::SparseMatrix *k_rot_opt = nullptr,
        double delta_e_mel0_j = 0.0,
        const mfem::Vector *k_rot0_u0_opt = nullptr,
        const mfem::Vector *k_rot1_u1_opt = nullptr,
        const mfem::Vector *p0_opt = nullptr,
        const mfem::Vector *p1_opt = nullptr,
        const mfem::Vector *phi0_opt = nullptr,
        const mfem::Vector *phi1_opt = nullptr) const;

    /// Project U_mech orthogonal to every component's M_s-orthonormal RBM basis (2-pass MGS)
    /// and return max_s ||R_{M,s}^T M_s U_s||_2 / (||U_s||_{M_s} + eps_min).
    double project_rbm_m_orthogonal(mfem::Vector &in_out_u_mech) const;

    const MechanicalSubMeshSpace *mesh_space() const noexcept { return mesh_space_; }
    const std::string &resolved_linear_solver() const noexcept { return resolved_solver_label_; }
    const mfem::Vector &last_pressure() const noexcept { return last_p_mech_; }
    void set_nonlinear_config(const NonlinearMechanicsConfig &cfg) noexcept { nonlinear_cfg_ = cfg; }
    const NonlinearMechanicsConfig &nonlinear_config() const noexcept { return nonlinear_cfg_; }
    const mfem::Vector &last_phi() const noexcept { return last_phi_cond_; }

private:
    bool solve_for_load_green_lagrange(
        const mfem::Vector &f_total,
        const mfem::SparseMatrix *k_rot_opt,
        const NodalRotationConstraintPlan &roller_plan,
        const std::vector<uint8_t> &ess_mask,
        mfem::Vector &out_u_mech,
        QuasistaticSolveDiagnostics &out_diag,
        std::string &error);

    bool solve_for_load_taylor_hood(
        const mfem::Vector &f_total,
        const mfem::SparseMatrix *k_rot_opt,
        const mfem::SparseMatrix *k_stat,
        const NodalRotationConstraintPlan &roller_plan,
        const std::vector<uint8_t> &ess_mask,
        mfem::Vector &out_u_mech,
        mfem::Vector &out_p_mech,
        QuasistaticSolveDiagnostics &out_diag,
        std::string &error);

    bool solve_for_load_piezo(
        const mfem::Vector &f_total,
        const mfem::SparseMatrix *k_rot_opt,
        const mfem::SparseMatrix *k_stat,
        const NodalRotationConstraintPlan &roller_plan,
        const std::vector<uint8_t> &ess_mask,
        double eval_time_s,
        mfem::Vector &out_u_mech,
        mfem::Vector &out_phi_cond,
        QuasistaticSolveDiagnostics &out_diag,
        std::string &error);

    MechanicalSubMeshSpace *mesh_space_ = nullptr;
    FemElasticOperators *ops_ = nullptr;
    const FemPiezoOperators *piezo_ops_ = nullptr;
    MechanicalConstraintSet constraints_{};
    FemMechanicalSolverPolicy policy_{};
    bool rbms_initialized_ = false;

    // Persistent direct solver caches (reused across PGBB/NCG steps when K_rot is inactive).
    std::unique_ptr<CpuMklPardisoSolver> mkl_solver_;
    bool mkl_factor_valid_ = false;
    std::unique_ptr<MpiMumpsElasticSolver> mumps_solver_;
    bool mumps_factor_valid_ = false;
    std::unique_ptr<mfem::SparseMatrix> cached_a_elim_;
    std::unique_ptr<mfem::SparseMatrix> cached_k_phi_u_rot_;
    NodalRotationConstraintPlan cached_solve_plan_{};
    mfem::Vector cached_au_ess_;
    mfem::Vector cached_bu_ess_;
    double cached_diag_scale_ = 1.0;
    double cached_alpha_p_ = 1.0;
    double cached_s_phi_ = 1.0;
    mfem::Vector last_p_mech_;
    mfem::Vector last_phi_cond_;
    std::string resolved_solver_label_;
    NonlinearMechanicsConfig nonlinear_cfg_{};
};

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem
