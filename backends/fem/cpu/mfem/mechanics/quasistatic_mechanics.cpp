/*
 * FEM CPU quasistatic mechanics solver implementation.
 */

#include "cpu/mfem/mechanics/quasistatic_mechanics.hpp"
#include "cpu/mfem/runtime/hypre_host_policy.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <limits>
#include <memory>
#include <unordered_map>

#if FULLMAG_HAS_MFEM_STACK

namespace fullmag::fem {
namespace {

constexpr double kFredholmTolerance = 1e-11;
constexpr double kRbmOrthoEpsMin = 1e-30;

#ifdef MFEM_USE_MPI
MPI_Comm select_mumps_comm_for_size(int local_n) {
    ensure_mpi_initialized();
    int world_size = 1;
    MPI_Comm_size(MPI_COMM_WORLD, &world_size);
    if (world_size <= 1) {
        return fullmag_serial_comm();
    }
    int min_n = local_n;
    int max_n = local_n;
    MPI_Allreduce(&local_n, &min_n, 1, MPI_INT, MPI_MIN, MPI_COMM_WORLD);
    MPI_Allreduce(&local_n, &max_n, 1, MPI_INT, MPI_MAX, MPI_COMM_WORLD);
    if (min_n == max_n && min_n == local_n && local_n > 0) {
        return MPI_COMM_WORLD;
    }
    return fullmag_serial_comm();
}
#endif

// Vanishing rigid virtual work can result from opposing torques in different elements.
// A gauge must annihilate every unconstrained test direction, including the tangents of a roller.
bool verify_rotational_null_actions(const mfem::SparseMatrix &krot,
    const std::vector<MechanicalConnectedComponent> &components, const NodalRotationConstraintPlan &plan,
    std::string &error)
{
    const int *offsets = krot.HostReadI(), *columns = krot.HostReadJ();
    const double *values = krot.HostReadData();
    std::vector<uint8_t> constrained(krot.Height(), 0u);
    for (int dof : plan.rotated_ess_dofs) constrained[dof] = 1u;
    std::vector<double> row_norm(krot.Height(), 0.0);
    for (const auto &component : components) {
        if (component.rbm_basis_m_orthonormal.empty()) continue;
        double component_norm = 0.0;
        for (int row : component.vector_dof_indices) {
            for (int p = offsets[row]; p < offsets[row + 1]; ++p) row_norm[row] += std::abs(values[p]);
            component_norm = std::max(component_norm, row_norm[row]);
        }
        const double roundoff = 128 * std::numeric_limits<double>::epsilon() * component_norm;
        for (const auto &mode : component.rbm_basis_m_orthonormal) {
            double max_mode = 0.0;
            for (int dof : component.vector_dof_indices) max_mode = std::max(max_mode, std::abs(mode[dof]));
            for (int node : component.scalar_dof_indices) {
                Vec3 action{};
                for (int axis = 0; axis < 3; ++axis) {
                    const int row = 3 * node + axis;
                    for (int p = offsets[row]; p < offsets[row + 1]; ++p) action[axis] += values[p] * mode[columns[p]];
                }
                const auto frame = plan.node_rotations.find(node);
                for (int axis = 0; axis < 3; ++axis) {
                    const int dof = 3 * node + axis;
                    if (constrained[dof]) continue;
                    double residual = action[axis], bound = row_norm[dof];
                    if (frame != plan.node_rotations.end()) {
                        residual = bound = 0.0;
                        for (int j = 0; j < 3; ++j) {
                            const double basis = frame->second[j][axis];
                            residual += basis * action[j];
                            bound += std::abs(basis) * row_norm[3 * node + j];
                        }
                    }
                    const double tolerance = (1e-10 * bound + roundoff) * max_mode;
                    if (!std::isfinite(residual) || !std::isfinite(tolerance) || std::abs(residual) > tolerance) {
                        error = "quasistatic static Hessian: zero rigid curvature with nonzero stiffness action on component " +
                                std::to_string(component.component_id);
                        return false;
                    }
                }
            }
        }
    }
    return true;
}

// Extract a dense submatrix for a component's vector DOFs.
void extract_component_dense_matrix(
    const mfem::SparseMatrix &global_mat,
    const std::vector<int> &comp_dofs,
    std::vector<double> &out_dense)
{
    const int nc = static_cast<int>(comp_dofs.size());
    out_dense.assign(static_cast<size_t>(nc) * static_cast<size_t>(nc), 0.0);
    std::unordered_map<int, int> g2l;
    g2l.reserve(comp_dofs.size() * 2u);
    for (int i = 0; i < nc; ++i) {
        g2l[comp_dofs[static_cast<size_t>(i)]] = i;
    }

    const int *I = global_mat.GetI();
    const int *J = global_mat.GetJ();
    const double *D = global_mat.GetData();
    for (int li = 0; li < nc; ++li) {
        const int gi = comp_dofs[static_cast<size_t>(li)];
        for (int k = I[gi]; k < I[gi + 1]; ++k) {
            auto it = g2l.find(J[k]);
            if (it != g2l.end()) {
                out_dense[static_cast<size_t>(li) * static_cast<size_t>(nc) +
                          static_cast<size_t>(it->second)] += D[k];
            }
        }
    }
}

// Check the original free equations, normalized by the load after
// Dirichlet elimination. An imposed displacement can drive a force-free body.
double compute_free_relative_residual(
    const mfem::SparseMatrix &a_mat,
    const mfem::Vector &x,
    const mfem::Vector &b,
    const mfem::Vector &reduced_rhs,
    const std::vector<uint8_t> &ess_mask)
{
    const int n = a_mat.Height();
    mfem::Vector ax(n);
    a_mat.Mult(x, ax);
    double num2 = 0.0;
    double den2 = 0.0;
    for (int i = 0; i < n; ++i) {
        if (!ess_mask.empty() && ess_mask[static_cast<size_t>(i)] != 0u) {
            continue;
        }
        const double r = ax(i) - b(i);
        num2 += r * r;
        den2 += reduced_rhs(i) * reduced_rhs(i);
    }
    return std::sqrt(num2) / (std::sqrt(den2) + 1e-30);
}

// Sparse CSR direct Cholesky/LDL^T or HyprePCG solve for a general SPD SparseMatrix.
bool solve_hypre_pcg_amg_spd(
    const mfem::SparseMatrix &a_elim,
    const mfem::Vector &b_elim,
    const FemMechanicalSolverPolicy &policy,
    const mfem::FiniteElementSpace *u_fespace_for_amg,
    mfem::Vector &x,
    int &out_iterations,
    std::string &error)
{
#ifndef MFEM_USE_MPI
    (void)a_elim;
    (void)b_elim;
    (void)policy;
    (void)u_fespace_for_amg;
    (void)x;
    (void)out_iterations;
    error = "HyprePCG mechanical solver requires MFEM built with MPI/Hypre";
    return false;
#else
    ensure_mpi_initialized();
    if (!configure_hypre_host_policy(error)) {
        return false;
    }
    mfem::Hypre::Init();
    MPI_Comm comm = fullmag_serial_comm();
    const int n = a_elim.Height();
    HYPRE_BigInt row_starts[2] = {0, static_cast<HYPRE_BigInt>(n)};

    // Wrap serial SparseMatrix into HypreParMatrix on MPI_COMM_SELF.
    mfem::SparseMatrix a_copy(a_elim);
    a_copy.Finalize();
    mfem::HypreParMatrix a_par(comm, static_cast<HYPRE_BigInt>(n), row_starts, &a_copy);

    mfem::HypreParVector b_par(comm, static_cast<HYPRE_BigInt>(n), row_starts);
    mfem::HypreParVector x_par(comm, static_cast<HYPRE_BigInt>(n), row_starts);
    for (int i = 0; i < n; ++i) {
        b_par(i) = b_elim(i);
        x_par(i) = x(i);
    }

    auto amg = std::make_unique<mfem::HypreBoomerAMG>(a_par);
    amg->SetPrintLevel(0);

    // Optional ParMesh/ParFiniteElementSpace on MPI_COMM_SELF for SetElasticityOptions on pure-CPU HYPRE.
    // On HYPRE built with GPU support (HYPRE_USING_GPU), MFEM's SetElasticityOptions aborts; use
    // SetSystemsOptions(3, false) (Ordering::byVDIM 3D elasticity nodal systems AMG) + symmetric relaxation!
    std::unique_ptr<mfem::ParMesh> par_mesh;
    std::unique_ptr<mfem::ParFiniteElementSpace> par_fespace;
#ifndef HYPRE_USING_GPU
    if (policy.use_amg_elasticity_options && u_fespace_for_amg != nullptr &&
        u_fespace_for_amg->GetVSize() == n) {
        par_mesh = std::make_unique<mfem::ParMesh>(comm, *u_fespace_for_amg->GetMesh());
        par_fespace = std::make_unique<mfem::ParFiniteElementSpace>(
            par_mesh.get(),
            u_fespace_for_amg->FEColl(),
            3,
            mfem::Ordering::byVDIM);
        amg->SetElasticityOptions(par_fespace.get());
    } else
#endif
    if (n % 3 == 0) {
        amg->SetSystemsOptions(3, false);
    }
    amg->SetRelaxType(6);

    mfem::HyprePCG pcg(comm);
    pcg.SetOperator(a_par);
    pcg.SetTol(policy.rtol * 0.1);
    pcg.SetAbsTol(policy.atol);
    pcg.SetMaxIter(policy.max_iterations);
    pcg.SetPrintLevel(0);
    pcg.SetPreconditioner(*amg);
    pcg.Mult(b_par, x_par);
    pcg.GetNumIterations(out_iterations);

    for (int i = 0; i < n; ++i) {
        if (!std::isfinite(x_par(i))) {
            error = "HyprePCG + BoomerAMG produced non-finite displacement";
            return false;
        }
        x(i) = x_par(i);
    }
    return true;
#endif
}

#ifdef MFEM_USE_MPI
// Matrix-free SPD operator A_aug(x) = K_elim * x + sum_m sigma_m * v_m * (v_m^T x)
// for sparse floating/roller components (1 <= d_null < 6) under HypreBoomerAMG PCG.
class RbmAugmentedSpdOperator final : public mfem::Operator {
public:
    RbmAugmentedSpdOperator(
        const mfem::SparseMatrix &k_elim,
        const std::vector<mfem::Vector> &aug_vecs,
        const std::vector<double> &aug_sigmas)
        : mfem::Operator(k_elim.Height()),
          k_elim_(k_elim),
          aug_vecs_(aug_vecs),
          aug_sigmas_(aug_sigmas)
    {}

    void Mult(const mfem::Vector &x, mfem::Vector &y) const override {
        k_elim_.Mult(x, y);
        for (size_t m = 0; m < aug_vecs_.size(); ++m) {
            const double dot = aug_vecs_[m] * x;
            if (dot != 0.0) {
                y.Add(aug_sigmas_[m] * dot, aug_vecs_[m]);
            }
        }
    }

private:
    const mfem::SparseMatrix &k_elim_;
    const std::vector<mfem::Vector> &aug_vecs_;
    const std::vector<double> &aug_sigmas_;
};

// Serial mfem::Solver wrapper around HypreBoomerAMG on MPI_COMM_SELF for mfem::CGSolver.
class SerialHypreAmgPreconditioner final : public mfem::Solver {
public:
    SerialHypreAmgPreconditioner(
        MPI_Comm comm,
        int n,
        mfem::SparseMatrix &a_prec_copy,
        bool use_elasticity_options,
        const mfem::FiniteElementSpace *u_fespace_for_amg)
        : mfem::Solver(n),
          comm_(comm),
          n_(n)
    {
        row_starts_[0] = 0;
        row_starts_[1] = static_cast<HYPRE_BigInt>(n);
        a_prec_copy.Finalize();
        a_par_ = std::make_unique<mfem::HypreParMatrix>(
            comm_, static_cast<HYPRE_BigInt>(n_), row_starts_, &a_prec_copy);
        amg_ = std::make_unique<mfem::HypreBoomerAMG>(*a_par_);
        amg_->SetPrintLevel(0);
#ifndef HYPRE_USING_GPU
        if (use_elasticity_options && u_fespace_for_amg != nullptr &&
            u_fespace_for_amg->GetVSize() == n_) {
            par_mesh_ = std::make_unique<mfem::ParMesh>(comm_, *u_fespace_for_amg->GetMesh());
            par_fespace_ = std::make_unique<mfem::ParFiniteElementSpace>(
                par_mesh_.get(),
                u_fespace_for_amg->FEColl(),
                3,
                mfem::Ordering::byVDIM);
            amg_->SetElasticityOptions(par_fespace_.get());
        } else
#endif
        if (n_ % 3 == 0) {
            amg_->SetSystemsOptions(3, false);
        }
        // Symmetric Gauss-Seidel smoother guarantees symmetric positive-definite preconditioning for CG.
        amg_->SetRelaxType(6);
        x_par_ = std::make_unique<mfem::HypreParVector>(comm_, static_cast<HYPRE_BigInt>(n_), row_starts_);
        b_par_ = std::make_unique<mfem::HypreParVector>(comm_, static_cast<HYPRE_BigInt>(n_), row_starts_);
    }

    void SetOperator(const mfem::Operator &) override {}

    void Mult(const mfem::Vector &b, mfem::Vector &x) const override {
        for (int i = 0; i < n_; ++i) {
            (*b_par_)(i) = b(i);
            (*x_par_)(i) = 0.0;
        }
        amg_->Mult(*b_par_, *x_par_);
        for (int i = 0; i < n_; ++i) {
            x(i) = (*x_par_)(i);
        }
    }

private:
    MPI_Comm comm_;
    int n_ = 0;
    HYPRE_BigInt row_starts_[2]{0, 0};
    std::unique_ptr<mfem::HypreParMatrix> a_par_;
    std::unique_ptr<mfem::ParMesh> par_mesh_;
    std::unique_ptr<mfem::ParFiniteElementSpace> par_fespace_;
    std::unique_ptr<mfem::HypreBoomerAMG> amg_;
    mutable std::unique_ptr<mfem::HypreParVector> x_par_;
    mutable std::unique_ptr<mfem::HypreParVector> b_par_;
};

bool solve_sparse_rbm_augmented_pcg_amg(
    const mfem::SparseMatrix &a_elim,
    const mfem::Vector &b_elim,
    const mfem::Vector &m_lump,
    const std::vector<uint8_t> &reg_dof_mask,
    double diag_scale,
    const std::vector<mfem::Vector> &aug_vecs,
    const std::vector<double> &aug_sigmas,
    const FemMechanicalSolverPolicy &policy,
    const mfem::FiniteElementSpace *u_fespace_for_amg,
    mfem::Vector &out_x,
    int &out_iterations,
    std::string &error)
{
    ensure_mpi_initialized();
    if (!configure_hypre_host_policy(error)) {
        return false;
    }
    mfem::Hypre::Init();
    MPI_Comm comm = fullmag_serial_comm();
    const int n = a_elim.Height();

    // Build sparse SPD preconditioner matrix B_prec = A_elim + eps_reg * diag(M_lump / max_M) on RBM components.
    mfem::SparseMatrix prec_mat(a_elim);
    prec_mat.Finalize();
    double max_m = 0.0;
    for (int i = 0; i < n; ++i) {
        if (reg_dof_mask[static_cast<size_t>(i)] != 0u) {
            max_m = std::max(max_m, m_lump(i));
        }
    }
    const double eps_reg = 1e-5 * std::max(diag_scale, 1e-30);
    if (max_m > 0.0) {
        const int *I = prec_mat.GetI();
        const int *J = prec_mat.GetJ();
        double *D = prec_mat.GetData();
        for (int i = 0; i < n; ++i) {
            if (reg_dof_mask[static_cast<size_t>(i)] == 0u) {
                continue;
            }
            const double add_diag = eps_reg * (m_lump(i) / max_m);
            for (int k = I[i]; k < I[i + 1]; ++k) {
                if (J[k] == i) {
                    D[k] += add_diag;
                    break;
                }
            }
        }
    }

    RbmAugmentedSpdOperator aug_op(a_elim, aug_vecs, aug_sigmas);
    SerialHypreAmgPreconditioner amg_prec(
        comm, n, prec_mat, policy.use_amg_elasticity_options, u_fespace_for_amg);

    mfem::CGSolver cg;
    cg.SetOperator(aug_op);
    cg.SetPreconditioner(amg_prec);
    cg.SetRelTol(policy.rtol * 0.1);
    cg.SetAbsTol(policy.atol);
    cg.SetMaxIter(policy.max_iterations);
    cg.SetPrintLevel(0);

    out_x.SetSize(n);
    out_x = 0.0;
    cg.Mult(b_elim, out_x);
    out_iterations = cg.GetNumIterations();
    for (int i = 0; i < n; ++i) {
        if (!std::isfinite(out_x(i))) {
            error = "Sparse RBM-augmented HypreBoomerAMG CG produced non-finite displacement";
            return false;
        }
    }
    return true;
}
#endif

} // namespace

bool build_oblique_roller_rotation_plan(
    int n_vdofs,
    const MechanicalConstraintSet &constraints,
    NodalRotationConstraintPlan &out_plan,
    std::string &error)
{
    error.clear();
    out_plan = {};
    if (n_vdofs <= 0 || (n_vdofs % 3) != 0) {
        error = "build_oblique_roller_rotation_plan requires byVDIM vector DOF count divisible by 3";
        return false;
    }

    // Track original essential DOFs -> prescribed value.
    std::unordered_map<int, double> ess_map;
    for (size_t k = 0; k < constraints.essential_dofs.size(); ++k) {
        const int d = constraints.essential_dofs[k];
        if (d >= 0 && d < n_vdofs) {
            ess_map[d] = (k < constraints.essential_values.size())
                ? constraints.essential_values[k]
                : 0.0;
        }
    }

    if (constraints.general_roller_constraints.empty()) {
        std::vector<std::pair<int, double>> sorted_ess(ess_map.begin(), ess_map.end());
        std::sort(sorted_ess.begin(), sorted_ess.end(),
            [](const auto &a, const auto &b) { return a.first < b.first; });
        for (const auto &kv : sorted_ess) {
            out_plan.rotated_ess_dofs.push_back(kv.first);
            out_plan.rotated_ess_vals.push_back(kv.second);
        }
        return true;
    }

    // Group oblique roller normals per scalar node.
    std::unordered_map<int, std::vector<Vec3>> raw_normals;
    for (const auto &rc : constraints.general_roller_constraints) {
        if (rc.node_id < 0 || 3 * rc.node_id + 2 >= n_vdofs) {
            continue;
        }
        const double nrm = std::sqrt(
            rc.unit_normal[0] * rc.unit_normal[0] +
            rc.unit_normal[1] * rc.unit_normal[1] +
            rc.unit_normal[2] * rc.unit_normal[2]);
        if (nrm <= 1e-12) {
            error = "general_roller_constraints contains zero-length normal vector";
            return false;
        }
        raw_normals[rc.node_id].push_back({
            rc.unit_normal[0] / nrm,
            rc.unit_normal[1] / nrm,
            rc.unit_normal[2] / nrm,
        });
    }

    auto cross3 = [](const Vec3 &a, const Vec3 &b) -> Vec3 {
        return {
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        };
    };
    auto dot3 = [](const Vec3 &a, const Vec3 &b) -> double {
        return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    };
    auto norm3 = [](const Vec3 &a) -> double {
        return std::sqrt(a[0] * a[0] + a[1] * a[1] + a[2] * a[2]);
    };

    for (const auto &kv : raw_normals) {
        const int node = kv.first;
        const int d0 = 3 * node;
        const bool has0 = (ess_map.find(d0 + 0) != ess_map.end());
        const bool has1 = (ess_map.find(d0 + 1) != ess_map.end());
        const bool has2 = (ess_map.find(d0 + 2) != ess_map.end());
        if (has0 && has1 && has2) {
            // Node already fully clamped on all 3 DOFs; roller constraint is redundant.
            continue;
        }

        // Gather all constrained normal directions (existing cardinal zero-Dirichlet + oblique normals).
        std::vector<Vec3> candidates;
        for (int c = 0; c < 3; ++c) {
            auto it = ess_map.find(d0 + c);
            if (it != ess_map.end()) {
                if (std::abs(it->second) > 1e-15) {
                    error =
                        "oblique RollerSymmetry constraint conflicts with non-zero Dirichlet BC "
                        "on scalar node " + std::to_string(node);
                    return false;
                }
                Vec3 ea{0.0, 0.0, 0.0};
                ea[static_cast<size_t>(c)] = 1.0;
                candidates.push_back(ea);
            }
        }
        for (const Vec3 &n : kv.second) {
            candidates.push_back(n);
        }

        // Gram-Schmidt orthonormalization to determine constrained subspace dimension m in {1, 2, 3}.
        std::vector<Vec3> basis;
        for (const Vec3 &v_in : candidates) {
            Vec3 v = v_in;
            for (const Vec3 &b : basis) {
                const double proj = dot3(v, b);
                v[0] -= proj * b[0];
                v[1] -= proj * b[1];
                v[2] -= proj * b[2];
            }
            const double vn = norm3(v);
            if (vn > 1e-8) {
                basis.push_back({v[0] / vn, v[1] / vn, v[2] / vn});
                if (basis.size() == 3u) {
                    break;
                }
            }
        }

        if (basis.empty()) {
            continue;
        }
        out_plan.node_roller_normals[node] = basis;

        if (basis.size() == 3u) {
            // Three linearly independent normal constraints clamp all 3 lab DOFs to zero!
            ess_map[d0 + 0] = 0.0;
            ess_map[d0 + 1] = 0.0;
            ess_map[d0 + 2] = 0.0;
            continue;
        }

        // Complete basis (size 1 or 2) to a proper right-handed SO(3) matrix Q = [q0, q1, q2].
        Vec3 q0 = basis[0];
        Vec3 q1{};
        if (basis.size() == 2u) {
            q1 = basis[1];
        } else {
            // Pick cardinal axis least aligned with q0.
            Vec3 trial{1.0, 0.0, 0.0};
            if (std::abs(q0[0]) > 0.8) {
                trial = {0.0, 1.0, 0.0};
            }
            const double p = dot3(trial, q0);
            q1 = {trial[0] - p * q0[0], trial[1] - p * q0[1], trial[2] - p * q0[2]};
            const double q1n = norm3(q1);
            q1 = {q1[0] / q1n, q1[1] / q1n, q1[2] / q1n};
        }
        Vec3 q2 = cross3(q0, q1);
        const double q2n = norm3(q2);
        q2 = {q2[0] / q2n, q2[1] / q2n, q2[2] / q2n};

        Mat3 q_mat{};
        for (int r = 0; r < 3; ++r) {
            q_mat[static_cast<size_t>(r)][0] = q0[static_cast<size_t>(r)];
            q_mat[static_cast<size_t>(r)][1] = q1[static_cast<size_t>(r)];
            q_mat[static_cast<size_t>(r)][2] = q2[static_cast<size_t>(r)];
        }
        out_plan.node_rotations[node] = q_mat;

        // Replace any zero cardinal essential DOFs on this node with the exact local rotated DOFs.
        ess_map.erase(d0 + 0);
        ess_map.erase(d0 + 1);
        ess_map.erase(d0 + 2);
        for (size_t c = 0; c < basis.size(); ++c) {
            ess_map[d0 + static_cast<int>(c)] = 0.0;
        }
    }

    std::vector<std::pair<int, double>> sorted_ess(ess_map.begin(), ess_map.end());
    std::sort(sorted_ess.begin(), sorted_ess.end(),
        [](const auto &a, const auto &b) { return a.first < b.first; });
    out_plan.rotated_ess_dofs.reserve(sorted_ess.size());
    out_plan.rotated_ess_vals.reserve(sorted_ess.size());
    for (const auto &kv : sorted_ess) {
        out_plan.rotated_ess_dofs.push_back(kv.first);
        out_plan.rotated_ess_vals.push_back(kv.second);
    }
    return true;
}

void apply_nodal_rotations_to_sparse_matrix(
    const mfem::SparseMatrix &a_lab,
    const std::unordered_map<int, Mat3> &node_rotations,
    mfem::SparseMatrix &out_a_local)
{
    const int n = a_lab.Height();
    if (node_rotations.empty() || n <= 0 || (n % 3) != 0) {
        out_a_local = a_lab;
        out_a_local.Finalize();
        return;
    }

    const int n_nodes = n / 3;
    mfem::SparseMatrix res(n, n);
    const int *I = a_lab.GetI();
    const int *J = a_lab.GetJ();
    const double *D = a_lab.GetData();

    std::unordered_map<int, Mat3> blocks;
    blocks.reserve(32u);

    for (int a = 0; a < n_nodes; ++a) {
        auto it_qa = node_rotations.find(a);
        const bool rot_a = (it_qa != node_rotations.end());
        blocks.clear();

        for (int ci = 0; ci < 3; ++ci) {
            const int row = 3 * a + ci;
            for (int k = I[row]; k < I[row + 1]; ++k) {
                const int col = J[k];
                const double val = D[k];
                if (val == 0.0) {
                    continue;
                }
                const int b = col / 3;
                const int cj = col % 3;
                if (!rot_a && node_rotations.find(b) == node_rotations.end()) {
                    res.Add(row, col, val);
                } else {
                    blocks[b][static_cast<size_t>(ci)][static_cast<size_t>(cj)] += val;
                }
            }
        }

        for (const auto &kv : blocks) {
            const int b = kv.first;
            const Mat3 &ab = kv.second;
            auto it_qb = node_rotations.find(b);
            const bool rot_b = (it_qb != node_rotations.end());

            Mat3 tmp{};
            if (rot_b) {
                const Mat3 &qb = it_qb->second;
                for (int r = 0; r < 3; ++r) {
                    for (int c = 0; c < 3; ++c) {
                        tmp[r][c] = ab[r][0] * qb[0][c] + ab[r][1] * qb[1][c] + ab[r][2] * qb[2][c];
                    }
                }
            } else {
                tmp = ab;
            }

            Mat3 out_blk{};
            if (rot_a) {
                const Mat3 &qa = it_qa->second;
                for (int r = 0; r < 3; ++r) {
                    for (int c = 0; c < 3; ++c) {
                        out_blk[r][c] = qa[0][r] * tmp[0][c] + qa[1][r] * tmp[1][c] + qa[2][r] * tmp[2][c];
                    }
                }
            } else {
                out_blk = tmp;
            }

            for (int r = 0; r < 3; ++r) {
                for (int c = 0; c < 3; ++c) {
                    const double v = out_blk[r][c];
                    if (v != 0.0) {
                        res.Add(3 * a + r, 3 * b + c, v);
                    }
                }
            }
        }
    }
    res.Finalize();
    out_a_local.Swap(res);
}

void apply_nodal_rotations_to_b_matrix(
    const mfem::SparseMatrix &b_lab,
    const std::unordered_map<int, Mat3> &node_rotations,
    mfem::SparseMatrix &out_b_local)
{
    const int np = b_lab.Height();
    const int nu = b_lab.Width();
    if (node_rotations.empty() || np <= 0 || nu <= 0 || (nu % 3) != 0) {
        out_b_local = b_lab;
        out_b_local.Finalize();
        return;
    }

    mfem::SparseMatrix res(np, nu);
    const int *I = b_lab.GetI();
    const int *J = b_lab.GetJ();
    const double *D = b_lab.GetData();

    std::unordered_map<int, Vec3> row_blocks;
    row_blocks.reserve(32u);
    for (int r = 0; r < np; ++r) {
        row_blocks.clear();
        for (int k = I[r]; k < I[r + 1]; ++k) {
            const int col = J[k];
            const double val = D[k];
            if (val == 0.0) {
                continue;
            }
            const int b = col / 3;
            const int cj = col % 3;
            if (node_rotations.find(b) == node_rotations.end()) {
                res.Add(r, col, val);
            } else {
                row_blocks[b][static_cast<size_t>(cj)] += val;
            }
        }
        for (const auto &kv : row_blocks) {
            const int b = kv.first;
            const Vec3 &vb = kv.second;
            const Mat3 &qb = node_rotations.at(b);
            for (int c = 0; c < 3; ++c) {
                const double rot_v = vb[0] * qb[0][c] + vb[1] * qb[1][c] + vb[2] * qb[2][c];
                if (rot_v != 0.0) {
                    res.Add(r, 3 * b + c, rot_v);
                }
            }
        }
    }
    res.Finalize();
    out_b_local.Swap(res);
}

void rotate_vector_lab_to_local(
    const std::unordered_map<int, Mat3> &node_rotations,
    const mfem::Vector &v_lab,
    mfem::Vector &out_v_local)
{
    out_v_local = v_lab;
    for (const auto &kv : node_rotations) {
        const int d0 = 3 * kv.first;
        const Mat3 &q = kv.second;
        const double x[3] = {v_lab(d0 + 0), v_lab(d0 + 1), v_lab(d0 + 2)};
        for (int r = 0; r < 3; ++r) {
            out_v_local(d0 + r) = q[0][r] * x[0] + q[1][r] * x[1] + q[2][r] * x[2];
        }
    }
}

void rotate_vector_local_to_lab(
    const std::unordered_map<int, Mat3> &node_rotations,
    const mfem::Vector &v_local,
    mfem::Vector &out_v_lab)
{
    out_v_lab = v_local;
    for (const auto &kv : node_rotations) {
        const int d0 = 3 * kv.first;
        const Mat3 &q = kv.second;
        const double x[3] = {v_local(d0 + 0), v_local(d0 + 1), v_local(d0 + 2)};
        for (int r = 0; r < 3; ++r) {
            out_v_lab(d0 + r) = q[r][0] * x[0] + q[r][1] * x[1] + q[r][2] * x[2];
        }
    }
}

void project_vector_oblique_rollers(
    const NodalRotationConstraintPlan &plan,
    mfem::Vector &in_out_v_lab)
{
    for (const auto &kv : plan.node_roller_normals) {
        const int d0 = 3 * kv.first;
        if (d0 + 2 >= in_out_v_lab.Size()) {
            continue;
        }
        for (const Vec3 &n : kv.second) {
            const double dot =
                n[0] * in_out_v_lab(d0 + 0) +
                n[1] * in_out_v_lab(d0 + 1) +
                n[2] * in_out_v_lab(d0 + 2);
            in_out_v_lab(d0 + 0) -= dot * n[0];
            in_out_v_lab(d0 + 1) -= dot * n[1];
            in_out_v_lab(d0 + 2) -= dot * n[2];
        }
    }
}

bool solve_dense_symmetric_system(
    int n,
    std::vector<double> a,
    const std::vector<double> &b,
    bool require_spd,
    std::vector<double> &out_x,
    std::string &error)
{
    error.clear();
    if (n <= 0 || static_cast<int>(b.size()) != n ||
        a.size() != static_cast<size_t>(n) * static_cast<size_t>(n)) {
        error = "solve_dense_symmetric_system: invalid dimensions";
        return false;
    }

    if (require_spd) {
        // Exact Cholesky factorization A = L L^T (checks strict SPD!).
        std::vector<double> l(static_cast<size_t>(n) * static_cast<size_t>(n), 0.0);
        double max_diag = 0.0;
        for (int i = 0; i < n; ++i) {
            max_diag = std::max(max_diag, std::abs(a[static_cast<size_t>(i) * n + i]));
        }
        const double min_piv = 1e-14 * std::max(max_diag, 1e-30);
        for (int i = 0; i < n; ++i) {
            for (int j = 0; j <= i; ++j) {
                double sum = a[static_cast<size_t>(i) * n + j];
                for (int k = 0; k < j; ++k) {
                    sum -= l[static_cast<size_t>(i) * n + k] * l[static_cast<size_t>(j) * n + k];
                }
                if (i == j) {
                    if (!std::isfinite(sum) || !(sum > min_piv)) {
                        error =
                            "solve_dense_symmetric_system: matrix is not strictly positive definite "
                            "(Cholesky encountered non-positive pivot)";
                        return false;
                    }
                    l[static_cast<size_t>(i) * n + j] = std::sqrt(sum);
                } else {
                    l[static_cast<size_t>(i) * n + j] = sum / l[static_cast<size_t>(j) * n + j];
                }
            }
        }
        // Forward/backward solve helper using Cholesky factor L.
        auto cholesky_solve = [&](const std::vector<double> &rhs_v, std::vector<double> &sol_v) {
            std::vector<double> y(static_cast<size_t>(n), 0.0);
            for (int i = 0; i < n; ++i) {
                double sum = rhs_v[static_cast<size_t>(i)];
                for (int k = 0; k < i; ++k) {
                    sum -= l[static_cast<size_t>(i) * n + k] * y[static_cast<size_t>(k)];
                }
                y[static_cast<size_t>(i)] = sum / l[static_cast<size_t>(i) * n + i];
            }
            sol_v.assign(static_cast<size_t>(n), 0.0);
            for (int i = n - 1; i >= 0; --i) {
                double sum = y[static_cast<size_t>(i)];
                for (int k = i + 1; k < n; ++k) {
                    sum -= l[static_cast<size_t>(k) * n + i] * sol_v[static_cast<size_t>(k)];
                }
                sol_v[static_cast<size_t>(i)] = sum / l[static_cast<size_t>(i) * n + i];
            }
        };
        cholesky_solve(b, out_x);
        // Two steps of iterative refinement to guarantee machine-precision residuals on high-aspect-ratio beams.
        std::vector<double> res(static_cast<size_t>(n), 0.0);
        std::vector<double> dx(static_cast<size_t>(n), 0.0);
        for (int ref = 0; ref < 2; ++ref) {
            for (int i = 0; i < n; ++i) {
                double ax = 0.0;
                for (int j = 0; j < n; ++j) {
                    ax += a[static_cast<size_t>(i) * n + j] * out_x[static_cast<size_t>(j)];
                }
                res[static_cast<size_t>(i)] = b[static_cast<size_t>(i)] - ax;
            }
            cholesky_solve(res, dx);
            for (int i = 0; i < n; ++i) {
                out_x[static_cast<size_t>(i)] += dx[static_cast<size_t>(i)];
            }
        }
        for (int i = 0; i < n; ++i) {
            if (!std::isfinite(out_x[static_cast<size_t>(i)])) {
                error = "solve_dense_symmetric_system: Cholesky backsolve produced non-finite value";
                return false;
            }
        }
        return true;
    }

    // Partial-pivoting Gaussian elimination for symmetric indefinite / saddle-point systems.
    std::vector<double> rhs = b;
    double max_entry = 0.0;
    for (double v : a) {
        max_entry = std::max(max_entry, std::abs(v));
    }
    const double piv_tol = 1e-15 * std::max(max_entry, 1e-30);
    for (int col = 0; col < n; ++col) {
        int piv = col;
        double best = std::abs(a[static_cast<size_t>(col) * n + col]);
        for (int r = col + 1; r < n; ++r) {
            const double val = std::abs(a[static_cast<size_t>(r) * n + col]);
            if (val > best) {
                best = val;
                piv = r;
            }
        }
        if (!std::isfinite(best) || best <= piv_tol) {
            error = "solve_dense_symmetric_system: matrix is singular or ill-conditioned";
            return false;
        }
        if (piv != col) {
            for (int c = col; c < n; ++c) {
                std::swap(a[static_cast<size_t>(col) * n + c], a[static_cast<size_t>(piv) * n + c]);
            }
            std::swap(rhs[static_cast<size_t>(col)], rhs[static_cast<size_t>(piv)]);
        }
        const double inv_piv = 1.0 / a[static_cast<size_t>(col) * n + col];
        for (int r = col + 1; r < n; ++r) {
            const double fac = a[static_cast<size_t>(r) * n + col] * inv_piv;
            if (fac == 0.0) {
                continue;
            }
            for (int c = col + 1; c < n; ++c) {
                a[static_cast<size_t>(r) * n + c] -= fac * a[static_cast<size_t>(col) * n + c];
            }
            rhs[static_cast<size_t>(r)] -= fac * rhs[static_cast<size_t>(col)];
        }
    }
    out_x.assign(static_cast<size_t>(n), 0.0);
    for (int i = n - 1; i >= 0; --i) {
        double sum = rhs[static_cast<size_t>(i)];
        for (int c = i + 1; c < n; ++c) {
            sum -= a[static_cast<size_t>(i) * n + c] * out_x[static_cast<size_t>(c)];
        }
        out_x[static_cast<size_t>(i)] = sum / a[static_cast<size_t>(i) * n + i];
        if (!std::isfinite(out_x[static_cast<size_t>(i)])) {
            error = "solve_dense_symmetric_system: LU backsolve produced non-finite value";
            return false;
        }
    }
    return true;
}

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
    std::string &error)
{
    error.clear();
    out_rel_residual = 0.0;
    out_iterations = 0;

    const int n = a_mat.Height();
    if (n <= 0 || a_mat.Width() != n || rhs.Size() != n) {
        error = "solve_cpu_symmetric_linear_system: matrix/vector dimension mismatch";
        return false;
    }

    std::vector<uint8_t> ess_mask(static_cast<size_t>(n), 0u);
    mfem::Vector b_elim(rhs);
    out_x.SetSize(n);
    out_x = 0.0;

    // Symmetric elimination of essential Dirichlet DOFs: b <- b - A(:, ess) * u_ess.
    mfem::SparseMatrix a_elim(a_mat);
    a_elim.Finalize();
    if (!ess_dofs.empty()) {
        mfem::Vector u_ess(n);
        u_ess = 0.0;
        for (size_t k = 0; k < ess_dofs.size(); ++k) {
            const int d = ess_dofs[k];
            if (d >= 0 && d < n) {
                ess_mask[static_cast<size_t>(d)] = 1u;
                const double val = (k < ess_vals.size()) ? ess_vals[k] : 0.0;
                u_ess(d) = val;
                out_x(d) = val;
            }
        }
        mfem::Vector au_ess(n);
        a_mat.Mult(u_ess, au_ess);
        b_elim -= au_ess;

        double diag_scale = 0.0;
        for (int i = 0; i < n; ++i) {
            diag_scale = std::max(
                diag_scale,
                std::abs(static_cast<const mfem::SparseMatrix &>(a_elim)(i, i)));
        }
        if (!(diag_scale > 0.0)) {
            diag_scale = 1.0;
        }
        const int *I = a_elim.GetI();
        const int *J = a_elim.GetJ();
        double *D = a_elim.GetData();
        for (int i = 0; i < n; ++i) {
            for (int k = I[i]; k < I[i + 1]; ++k) {
                const int j = J[k];
                if (ess_mask[static_cast<size_t>(i)] != 0u || ess_mask[static_cast<size_t>(j)] != 0u) {
                    D[k] = (i == j) ? diag_scale : 0.0;
                }
            }
        }
        for (size_t k = 0; k < ess_dofs.size(); ++k) {
            const int d = ess_dofs[k];
            if (d >= 0 && d < n) {
                const double val = (k < ess_vals.size()) ? ess_vals[k] : 0.0;
                b_elim(d) = diag_scale * val;
            }
        }
    }

    // Check trivial zero RHS on free DOFs.
    double free_b_norm2 = 0.0;
    for (int i = 0; i < n; ++i) {
        if (ess_mask[static_cast<size_t>(i)] == 0u) {
            free_b_norm2 += b_elim(i) * b_elim(i);
        }
    }
    if (free_b_norm2 == 0.0) {
        out_rel_residual = 0.0;
        out_iterations = 0;
        return true;
    }

    bool solved = false;
    if (policy.resolved_kind == FemMechanicalCpuSolverKind::MklPardisoDirect) {
        CpuMklPardisoSolver pardiso;
        const int mtype = allow_indefinite ? -2 : 2;
        if (!pardiso.factorize_sparse_matrix(
                a_elim,
                mtype,
                policy.mkl_ooc_mode,
                nullptr,
                1.0,
                error,
                policy.mkl_ram_budget_mb)) {
            return false;
        }
        std::vector<double> x_vec(static_cast<size_t>(n), 0.0);
        if (!pardiso.solve_csr(b_elim.GetData(), x_vec.data(), error)) {
            return false;
        }
        for (int i = 0; i < n; ++i) {
            out_x(i) = x_vec[static_cast<size_t>(i)];
        }
        out_iterations = 1;
        mfem::Vector r_vec(n);
        a_elim.Mult(out_x, r_vec);
        r_vec.Neg();
        r_vec += b_elim;
        const double b_nrm = b_elim.Norml2();
        if (b_nrm > 0.0 && r_vec.Norml2() > 1e-12 * b_nrm) {
            std::vector<double> dx_vec(static_cast<size_t>(n), 0.0);
            if (!pardiso.solve_csr(r_vec.GetData(), dx_vec.data(), error)) {
                return false;
            }
            for (int i = 0; i < n; ++i) {
                out_x(i) += dx_vec[static_cast<size_t>(i)];
            }
            out_iterations += 1;
        }
        solved = true;
    } else if (policy.resolved_kind == FemMechanicalCpuSolverKind::MpiMumpsDirect) {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
        MPI_Comm comm = select_mumps_comm_for_size(n);
        MumpsElasticConfig mcfg{};
        mcfg.symmetry = allow_indefinite ? MumpsSymmetryKind::SymmetricIndefinite : MumpsSymmetryKind::Spd;
        mcfg.use_blr = policy.mumps_use_blr;
        mcfg.blr_tol = policy.mumps_blr_tol;
        mcfg.rel_tol = std::max(policy.rtol * 10.0, 1e-10);
        MpiMumpsElasticSolver mumps;
        if (!mumps.factorize_sparse_matrix(comm, a_elim, mcfg, error)) {
            return false;
        }
        MumpsSolveDiagnostics mdiag{};
        if (!mumps.solve_replicated_vector(a_elim, b_elim, out_x, mdiag, error)) {
            return false;
        }
        out_iterations = std::max(1, mdiag.refinement_steps + 1);
        solved = true;
#else
        error = "MpiMumpsDirect requested but FEM backend was built without MUMPS/MPI";
        return false;
#endif
    } else if (policy.resolved_kind == FemMechanicalCpuSolverKind::SparseDirectCpuFallback && n <= 2400) {
        std::vector<int> all_dofs(static_cast<size_t>(n));
        for (int i = 0; i < n; ++i) {
            all_dofs[static_cast<size_t>(i)] = i;
        }
        std::vector<double> dense_a;
        extract_component_dense_matrix(a_elim, all_dofs, dense_a);
        std::vector<double> b_vec(static_cast<size_t>(n));
        for (int i = 0; i < n; ++i) {
            b_vec[static_cast<size_t>(i)] = b_elim(i);
        }
        std::vector<double> x_vec;
        if (!solve_dense_symmetric_system(n, std::move(dense_a), b_vec, !allow_indefinite, x_vec, error)) {
            return false;
        }
        for (int i = 0; i < n; ++i) {
            out_x(i) = x_vec[static_cast<size_t>(i)];
        }
        out_iterations = 1;
        solved = true;
    } else {
        solved = solve_hypre_pcg_amg_spd(
            a_elim, b_elim, policy, u_fespace_for_amg, out_x, out_iterations, error);
    }

    if (!solved) {
        return false;
    }

    // Re-impose exact Dirichlet values and strictly certify true unpreconditioned residual.
    for (size_t k = 0; k < ess_dofs.size(); ++k) {
        const int d = ess_dofs[k];
        if (d >= 0 && d < n) {
            out_x(d) = (k < ess_vals.size()) ? ess_vals[k] : 0.0;
        }
    }
    out_rel_residual = compute_free_relative_residual(a_mat, out_x, rhs, b_elim, ess_mask);
    const double cert_tol = std::max(policy.rtol * 100.0, 1e-9);
    bool backward_ok = false;
    if (out_rel_residual > cert_tol && std::isfinite(out_rel_residual) && out_rel_residual <= 1e-5) {
        double r_nrm2 = 0.0, b_nrm2 = 0.0, x_nrm2 = 0.0;
        mfem::Vector ax(n);
        a_mat.Mult(out_x, ax);
        for (int i = 0; i < n; ++i) {
            x_nrm2 += out_x(i) * out_x(i);
            if (ess_mask[static_cast<size_t>(i)] == 0u) {
                const double ri = rhs(i) - ax(i);
                r_nrm2 += ri * ri;
                b_nrm2 += rhs(i) * rhs(i);
            }
        }
        const double a_inf = a_mat.MaxNorm();
        const double denom = a_inf * std::sqrt(x_nrm2) + std::sqrt(b_nrm2);
        const double backward_err = (denom > 0.0) ? (std::sqrt(r_nrm2) / denom) : 0.0;
        backward_ok = (backward_err <= 1e-13);
    }
    if (!std::isfinite(out_rel_residual) || (out_rel_residual > cert_tol && !backward_ok)) {
        char buf[128];
        std::snprintf(buf, sizeof(buf), "%.6e", out_rel_residual);
        error =
            std::string("FEM CPU mechanical linear solve failed convergence certification: rel_residual=") +
            buf;
        return false;
    }
    return true;
}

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
    std::string &error)
{
    return solve_cpu_symmetric_linear_system(
        a_mat, rhs, ess_dofs, ess_vals, policy, u_fespace_for_amg, false,
        out_x, out_rel_residual, out_iterations, error);
}

bool QuasistaticMechanicsSolver::initialize(
    MechanicalSubMeshSpace &mesh_space,
    FemElasticOperators &ops,
    const MechanicalConstraintSet &constraints,
    const FemMechanicalSolverPolicy &policy,
    std::string &error,
    const FemPiezoOperators *piezo_ops)
{
    error.clear();
    mesh_space_ = &mesh_space;
    ops_ = &ops;
    piezo_ops_ = (piezo_ops != nullptr && piezo_ops->active()) ? piezo_ops : nullptr;
    constraints_ = constraints;
    policy_ = policy;
    rbms_initialized_ = false;
    mkl_solver_.reset();
    mkl_factor_valid_ = false;
    mumps_solver_.reset();
    mumps_factor_valid_ = false;
    cached_a_elim_.reset();
    cached_k_phi_u_rot_.reset();
    cached_solve_plan_ = {};
    cached_au_ess_.SetSize(0);
    cached_bu_ess_.SetSize(0);
    cached_diag_scale_ = 1.0;
    cached_alpha_p_ = 1.0;
    cached_s_phi_ = 1.0;
    last_p_mech_.SetSize(ops_->use_taylor_hood() ? ops_->n_p_dofs() : 0);
    last_p_mech_ = 0.0;
    last_phi_cond_.SetSize(piezo_ops_ ? piezo_ops_->num_condensed_dofs() : 0);
    last_phi_cond_ = 0.0;
    resolved_solver_label_ = policy_.label;

    if (ops_->use_taylor_hood() && piezo_ops_ != nullptr) {
        error = "fem_piezo_taylor_hood_combination_unsupported: simultaneous Taylor-Hood P2/P1 and "
                "piezoelectricity is not supported";
        return false;
    }
    if ((ops_->use_taylor_hood() || piezo_ops_ != nullptr) &&
        policy_.resolved_kind == FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity) {
        error = ops_->use_taylor_hood()
            ? "taylor_hood_requires_symmetric_indefinite_direct_solver: HypreBoomerAMG is SPD-only "
              "and cannot solve Taylor-Hood mixed saddle-point equilibrium"
            : "piezo_requires_symmetric_indefinite_direct_solver: HypreBoomerAMG is SPD-only "
              "and cannot solve coupled piezoelectric saddle-point equilibrium";
        return false;
    }

    if (!mesh_space_->compute_component_rbms_and_pins(
            ops_->u_fespace(),
            ops_->mass_matrix(),
            ops_->k_rot_matrix(),
            constraints_,
            error)) {
        return false;
    }
    rbms_initialized_ = true;
    return true;
}

double QuasistaticMechanicsSolver::project_rbm_m_orthogonal(mfem::Vector &in_out_u_mech) const {
    if (!mesh_space_ || !ops_) {
        return 0.0;
    }
    const int n_vdofs = ops_->n_vdofs();
    const mfem::SparseMatrix &m_mat = ops_->mass_matrix();
    mfem::Vector mu(n_vdofs);

    double max_orth_ratio = 0.0;
    for (const auto &comp : mesh_space_->components) {
        if (comp.rbm_basis_m_orthonormal.empty()) {
            continue;
        }
        // Two passes of modified Gram-Schmidt against R_{M,s} in M_s inner product.
        for (int pass = 0; pass < 2; ++pass) {
            m_mat.Mult(in_out_u_mech, mu);
            for (const auto &r : comp.rbm_basis_m_orthonormal) {
                double coeff = 0.0;
                for (int dof : comp.vector_dof_indices) {
                    coeff += r[static_cast<size_t>(dof)] * mu(dof);
                }
                for (int dof : comp.vector_dof_indices) {
                    in_out_u_mech(dof) -= coeff * r[static_cast<size_t>(dof)];
                }
            }
        }
        // Measure post-projection orthogonality ||R_{M,s}^T M_s U_s||_2 / (||U_s||_{M_s} + eps_min).
        m_mat.Mult(in_out_u_mech, mu);
        double u_m_norm2 = 0.0;
        for (int dof : comp.vector_dof_indices) {
            u_m_norm2 += in_out_u_mech(dof) * mu(dof);
        }
        double proj2 = 0.0;
        for (const auto &r : comp.rbm_basis_m_orthonormal) {
            double c = 0.0;
            for (int dof : comp.vector_dof_indices) {
                c += r[static_cast<size_t>(dof)] * mu(dof);
            }
            proj2 += c * c;
        }
        const double ratio = std::sqrt(proj2) / (std::sqrt(std::max(0.0, u_m_norm2)) + kRbmOrthoEpsMin);
        max_orth_ratio = std::max(max_orth_ratio, ratio);
    }
    return max_orth_ratio;
}

bool QuasistaticMechanicsSolver::solve_equilibrium(
    const double *m_parent_soa,
    uint32_t n_parent_nodes,
    const mfem::Vector *f_ext_opt,
    mfem::Vector &out_u_mech,
    mfem::Vector &out_f_total,
    QuasistaticSolveDiagnostics &out_diag,
    std::string &error,
    mfem::Vector *out_p_mech,
    double eval_time_s,
    mfem::Vector *out_phi_cond)
{
    error.clear();
    if (!ops_ || !mesh_space_) {
        error = "QuasistaticMechanicsSolver not initialized";
        return false;
    }

    // Reassemble K_rot(m) and refresh RBM nullspace if lattice rotation is enabled.
    if (ops_->has_any_rotation()) {
        if (!ops_->assemble_rotational_stiffness(m_parent_soa, n_parent_nodes, error)) {
            return false;
        }
        if (!mesh_space_->compute_component_rbms_and_pins(
                ops_->u_fespace(),
                ops_->mass_matrix(),
                ops_->k_rot_matrix(),
                constraints_,
                error)) {
            return false;
        }
        rbms_initialized_ = true;
    } else if (!rbms_initialized_) {
        if (!mesh_space_->compute_component_rbms_and_pins(
                ops_->u_fespace(),
                ops_->mass_matrix(),
                nullptr,
                constraints_,
                error)) {
            return false;
        }
        rbms_initialized_ = true;
    }

    if (!ops_->assemble_magnetoelastic_rhs(m_parent_soa, n_parent_nodes, out_f_total, error)) {
        return false;
    }
    if (f_ext_opt != nullptr) {
        if (f_ext_opt->Size() != out_f_total.Size()) {
            error = "QuasistaticMechanicsSolver: external force size mismatch";
            return false;
        }
        out_f_total += *f_ext_opt;
    }

    if (!solve_for_load(
            out_f_total, ops_->k_rot_matrix(), out_u_mech, out_diag, error,
            out_p_mech, eval_time_s, out_phi_cond)) {
        return false;
    }
    const mfem::Vector *p_ptr = ops_->use_taylor_hood()
        ? (out_p_mech != nullptr ? out_p_mech : &last_p_mech_)
        : nullptr;
    out_diag.e_el_j = ops_->compute_elastic_energy(out_u_mech, p_ptr);
    out_diag.interface_energy_j = ops_->compute_interface_energy(out_u_mech);
    if (piezo_ops_ != nullptr && piezo_ops_->active()) {
        const mfem::Vector &phi_ref = (out_phi_cond != nullptr) ? *out_phi_cond : last_phi_cond_;
        const PiezoTelemetrySnapshot pt = piezo_ops_->evaluate_telemetry(out_u_mech, phi_ref, out_diag.e_el_j);
        out_diag.e_elec_j = pt.e_elec_j;
        out_diag.h_piezo_j = pt.h_piezo_j;
        out_diag.gauss_residual_norm = pt.gauss_residual_norm;
        out_diag.max_abs_phi_e_v = pt.max_abs_phi_e_v;
    }
    return true;
}

bool QuasistaticMechanicsSolver::solve_for_load(
    const mfem::Vector &f_total,
    const mfem::SparseMatrix *k_rot_opt,
    mfem::Vector &out_u_mech,
    QuasistaticSolveDiagnostics &out_diag,
    std::string &error,
    mfem::Vector *out_p_mech,
    double eval_time_s,
    mfem::Vector *out_phi_cond)
{
    error.clear();
    out_diag = {};
    if (!ops_ || !mesh_space_) {
        error = "QuasistaticMechanicsSolver not initialized";
        return false;
    }

    const int n_vdofs = ops_->n_vdofs();
    if (f_total.Size() != n_vdofs) {
        error = "QuasistaticMechanicsSolver: load vector size mismatch";
        return false;
    }

    // Build K_stat = K + K_rot (if active).
    std::unique_ptr<mfem::SparseMatrix> k_stat_owned;
    const mfem::SparseMatrix *k_stat = &ops_->stiffness_matrix();
    if (k_rot_opt != nullptr) {
        k_stat_owned.reset(mfem::Add(1.0, ops_->stiffness_matrix(), 1.0, *k_rot_opt));
        k_stat_owned->Finalize();
        k_stat = k_stat_owned.get();
    }

    // Build essential DOF lookup.
    std::unordered_map<int, double> ess_val_map;
    std::vector<uint8_t> ess_mask(static_cast<size_t>(n_vdofs), 0u);
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n_vdofs) {
            ess_mask[static_cast<size_t>(d)] = 1u;
            ess_val_map[d] = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
        }
    }

    NodalRotationConstraintPlan roller_plan;
    if (!build_oblique_roller_rotation_plan(n_vdofs, constraints_, roller_plan, error)) return false;
    if (k_rot_opt && !verify_rotational_null_actions(*k_rot_opt, mesh_space_->components, roller_plan, error)) return false;

    // 1. Strict per-component Fredholm compatibility check BEFORE any projection or solve!
    const mfem::Vector &m_lump = ops_->lumped_mass();
    int total_rbms = 0;
    double max_fredholm = 0.0;
    for (const auto &comp : mesh_space_->components) {
        const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
        total_rbms += d_null;
        if (d_null == 0) {
            continue;
        }
        double f_minv_norm2 = 0.0;
        for (int dof : comp.vector_dof_indices) {
            if (ess_mask[static_cast<size_t>(dof)] != 0u) {
                continue;
            }
            const double fi = f_total(dof);
            f_minv_norm2 += (fi * fi) / std::max(m_lump(dof), 1e-30);
        }
        double r_dot_f2 = 0.0;
        for (const auto &r : comp.rbm_basis_m_orthonormal) {
            double s = 0.0;
            for (int dof : comp.vector_dof_indices) {
                if (ess_mask[static_cast<size_t>(dof)] != 0u) {
                    continue;
                }
                s += r[static_cast<size_t>(dof)] * f_total(dof);
            }
            r_dot_f2 += s * s;
        }
        const double defect = std::sqrt(r_dot_f2) / (std::sqrt(f_minv_norm2) + 1e-30);
        max_fredholm = std::max(max_fredholm, defect);
        if (defect > kFredholmTolerance) {
            error =
                "quasistatic_fredholm_compatibility_failed: unbalanced force/torque on free "
                "mechanical component " + std::to_string(comp.component_id) +
                " (eta_rbm=" + std::to_string(defect) + " > 1e-11); clamp body or use elastodynamics";
            return false;
        }
    }
    out_diag.total_rbm_nullspace_dim = total_rbms;
    out_diag.max_fredholm_defect = max_fredholm;

    out_u_mech.SetSize(n_vdofs);
    out_u_mech = 0.0;

    if (ops_->has_any_green_lagrange()) {
        return solve_for_load_green_lagrange(
            f_total, k_rot_opt, roller_plan, ess_mask, out_u_mech, out_diag, error);
    }

    if (ops_->use_taylor_hood()) {
        mfem::Vector p_local;
        if (!solve_for_load_taylor_hood(
                f_total, k_rot_opt, k_stat, roller_plan, ess_mask,
                out_u_mech, p_local, out_diag, error)) {
            return false;
        }
        last_p_mech_ = p_local;
        if (out_p_mech != nullptr) {
            *out_p_mech = p_local;
        }
        return true;
    }

    if (piezo_ops_ != nullptr && piezo_ops_->active()) {
        mfem::Vector phi_local;
        if (!solve_for_load_piezo(
                f_total, k_rot_opt, k_stat, roller_plan, ess_mask,
                eval_time_s, out_u_mech, phi_local, out_diag, error)) {
            return false;
        }
        last_phi_cond_ = phi_local;
        if (out_phi_cond != nullptr) {
            *out_phi_cond = phi_local;
        }
        return true;
    }

    const bool is_direct_hpc =
        (policy_.resolved_kind == FemMechanicalCpuSolverKind::MklPardisoDirect ||
         policy_.resolved_kind == FemMechanicalCpuSolverKind::MpiMumpsDirect);

    // Fast cached direct back-substitution path (pure phase=33 MKL PARDISO / cached MUMPS
    // across PGBB / NCG / LlgOverdamped iterations when K_rot is inactive).
    if (is_direct_hpc && k_rot_opt == nullptr && (mkl_factor_valid_ || mumps_factor_valid_)) {
        mfem::Vector f_rot_frame;
        const mfem::Vector *f_solve_ptr = &f_total;
        if (!cached_solve_plan_.node_rotations.empty()) {
            rotate_vector_lab_to_local(cached_solve_plan_.node_rotations, f_total, f_rot_frame);
            f_solve_ptr = &f_rot_frame;
        }
        mfem::Vector b_elim(*f_solve_ptr);
        if (cached_au_ess_.Size() == n_vdofs) {
            b_elim -= cached_au_ess_;
        }
        std::vector<uint8_t> solve_ess_mask(static_cast<size_t>(n_vdofs), 0u);
        for (size_t k = 0; k < cached_solve_plan_.rotated_ess_dofs.size(); ++k) {
            const int d = cached_solve_plan_.rotated_ess_dofs[k];
            if (d >= 0 && d < n_vdofs) {
                solve_ess_mask[static_cast<size_t>(d)] = 1u;
                b_elim(d) = cached_diag_scale_ * cached_solve_plan_.rotated_ess_vals[k];
            }
        }
        double free_b_norm2 = 0.0;
        for (int i = 0; i < n_vdofs; ++i) {
            if (solve_ess_mask[static_cast<size_t>(i)] == 0u) {
                free_b_norm2 += b_elim(i) * b_elim(i);
            }
        }
        mfem::Vector u_rot_frame(n_vdofs);
        u_rot_frame = 0.0;
        for (size_t k = 0; k < cached_solve_plan_.rotated_ess_dofs.size(); ++k) {
            const int d = cached_solve_plan_.rotated_ess_dofs[k];
            if (d >= 0 && d < n_vdofs) {
                u_rot_frame(d) = cached_solve_plan_.rotated_ess_vals[k];
            }
        }
        if (free_b_norm2 > 0.0) {
            if (policy_.resolved_kind == FemMechanicalCpuSolverKind::MklPardisoDirect &&
                mkl_solver_ && mkl_solver_->is_factorized()) {
                if (!mkl_solver_->solve_csr(b_elim.GetData(), u_rot_frame.GetData(), error)) {
                    return false;
                }
                out_diag.linear_iterations = 1;
                if (cached_a_elim_) {
                    mfem::Vector r_vec(n_vdofs);
                    cached_a_elim_->Mult(u_rot_frame, r_vec);
                    r_vec.Neg();
                    r_vec += b_elim;
                    const double b_nrm = b_elim.Norml2();
                    if (b_nrm > 0.0 && r_vec.Norml2() > 1e-12 * b_nrm) {
                        mfem::Vector du_vec(n_vdofs);
                        if (!mkl_solver_->solve_csr(r_vec.GetData(), du_vec.GetData(), error)) {
                            return false;
                        }
                        u_rot_frame += du_vec;
                        out_diag.linear_iterations += 1;
                    }
                }
                resolved_solver_label_ = mkl_solver_->resolved_linear_solver_label();
            } else if (policy_.resolved_kind == FemMechanicalCpuSolverKind::MpiMumpsDirect &&
                       mumps_solver_ && mumps_solver_->is_factorized() && cached_a_elim_) {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
                MumpsSolveDiagnostics mdiag{};
                if (!mumps_solver_->solve_replicated_vector(
                        *cached_a_elim_, b_elim, u_rot_frame, mdiag, error)) {
                    return false;
                }
                out_diag.linear_iterations = std::max(1, mdiag.refinement_steps + 1);
                resolved_solver_label_ = mumps_solver_->resolved_linear_solver_label();
#else
                error = "MpiMumpsDirect requested without MUMPS/MPI support";
                return false;
#endif
            }
        }
        if (!cached_solve_plan_.node_rotations.empty()) {
            rotate_vector_local_to_lab(cached_solve_plan_.node_rotations, u_rot_frame, out_u_mech);
        } else {
            out_u_mech = u_rot_frame;
        }
    } else {
        // Determine whether every free component can be pinned via 3-2-1 Q_s rotation (d_null == 6)
        // or whether any component requires M-orthogonal RBM augmentation / pivoted pinning (1 <= d_null < 6).
        bool has_partial_rbm_comp = false;
        int max_comp_dofs = 0;
        for (const auto &comp : mesh_space_->components) {
            const int nc = static_cast<int>(comp.vector_dof_indices.size());
            max_comp_dofs = std::max(max_comp_dofs, nc);
            const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
            if (d_null > 0 && !(d_null == 6 && comp.isostatic_pin.valid)) {
                has_partial_rbm_comp = true;
            }
        }

        // Build sparse rotated system incorporating ALL oblique rollers AND ALL d_null==6 3-2-1 Q_s pins!
        NodalRotationConstraintPlan solve_plan = roller_plan;
        std::unordered_map<int, double> solve_ess_map;
        for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
            solve_ess_map[solve_plan.rotated_ess_dofs[k]] = solve_plan.rotated_ess_vals[k];
        }
        for (const auto &comp : mesh_space_->components) {
            const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
            if (d_null == 6 && comp.isostatic_pin.valid) {
                const auto &pin = comp.isostatic_pin;
                for (int p = 0; p < 3; ++p) {
                    solve_plan.node_rotations[pin.node_ids[static_cast<size_t>(p)]] = pin.q_s;
                }
                const int p0 = 3 * pin.node_ids[0];
                const int p1 = 3 * pin.node_ids[1];
                const int p2 = 3 * pin.node_ids[2];
                solve_ess_map[p0 + 0] = 0.0;
                solve_ess_map[p0 + 1] = 0.0;
                solve_ess_map[p0 + 2] = 0.0;
                solve_ess_map[p1 + 1] = 0.0;
                solve_ess_map[p1 + 2] = 0.0;
                solve_ess_map[p2 + 2] = 0.0;
            }
        }

        // For sparse direct HPC solvers (MKL PARDISO / MUMPS), handle 1 <= d_null < 6 partial RBM
        // components (RollerSymmetry d=3, easy-axis K_rot d=4) via exact zero-fill-in pivoted
        // d_null-DOF pinning in the rotated frame so the system remains strictly SPD (mtype = 2 / SYM = 1)!
        if (is_direct_hpc && has_partial_rbm_comp) {
            std::vector<uint8_t> cur_ess_mask(static_cast<size_t>(n_vdofs), 0u);
            for (const auto &kv : solve_ess_map) {
                if (kv.first >= 0 && kv.first < n_vdofs) {
                    cur_ess_mask[static_cast<size_t>(kv.first)] = 1u;
                }
            }
            for (const auto &comp : mesh_space_->components) {
                const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
                if (d_null == 0 || (d_null == 6 && comp.isostatic_pin.valid)) {
                    continue;
                }
                std::vector<std::vector<double>> rbm_rot(static_cast<size_t>(d_null));
                for (int m = 0; m < d_null; ++m) {
                    if (!solve_plan.node_rotations.empty()) {
                        mfem::Vector rv(
                            const_cast<double *>(comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)].data()),
                            n_vdofs);
                        mfem::Vector rv_rot(n_vdofs);
                        rotate_vector_lab_to_local(solve_plan.node_rotations, rv, rv_rot);
                        rbm_rot[static_cast<size_t>(m)].assign(
                            rv_rot.GetData(), rv_rot.GetData() + n_vdofs);
                    } else {
                        rbm_rot[static_cast<size_t>(m)] = comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)];
                    }
                }
                std::vector<int> pin_dofs;
                if (!select_pivoted_rbm_pin_dofs(
                        n_vdofs, comp.vector_dof_indices, rbm_rot, cur_ess_mask, pin_dofs, error)) {
                    return false;
                }
                for (int pd : pin_dofs) {
                    solve_ess_map[pd] = 0.0;
                    cur_ess_mask[static_cast<size_t>(pd)] = 1u;
                }
            }
            has_partial_rbm_comp = false;
        }

        solve_plan.rotated_ess_dofs.clear();
        solve_plan.rotated_ess_vals.clear();
        {
            std::vector<std::pair<int, double>> sorted_ess(solve_ess_map.begin(), solve_ess_map.end());
            std::sort(sorted_ess.begin(), sorted_ess.end(),
                [](const auto &a, const auto &b) { return a.first < b.first; });
            for (const auto &kv : sorted_ess) {
                solve_plan.rotated_ess_dofs.push_back(kv.first);
                solve_plan.rotated_ess_vals.push_back(kv.second);
            }
        }

        // Transform K_stat and f_total into rotated coordinates in O(nnz) (identity copy if no rotations).
        mfem::SparseMatrix k_rot_frame;
        const mfem::SparseMatrix *k_solve_ptr = k_stat;
        mfem::Vector f_rot_frame;
        const mfem::Vector *f_solve_ptr = &f_total;
        if (!solve_plan.node_rotations.empty()) {
            apply_nodal_rotations_to_sparse_matrix(*k_stat, solve_plan.node_rotations, k_rot_frame);
            rotate_vector_lab_to_local(solve_plan.node_rotations, f_total, f_rot_frame);
            k_solve_ptr = &k_rot_frame;
            f_solve_ptr = &f_rot_frame;
        }

        // Fast & scalable global sparse SPD path: handles ALL clamped bodies, oblique rollers,
        // floating d_null == 6 bodies (3-2-1 Q_s pin), AND partial-RBM direct HPC solves!
        if (!has_partial_rbm_comp && is_direct_hpc) {
            std::vector<uint8_t> solve_ess_mask(static_cast<size_t>(n_vdofs), 0u);
            mfem::Vector b_elim(*f_solve_ptr);
            mfem::Vector au_ess(n_vdofs);
            au_ess = 0.0;
            mfem::SparseMatrix a_elim(*k_solve_ptr);
            a_elim.Finalize();

            double diag_scale = 0.0;
            for (int i = 0; i < n_vdofs; ++i) {
                diag_scale = std::max(
                    diag_scale,
                    std::abs(static_cast<const mfem::SparseMatrix &>(a_elim)(i, i)));
            }
            if (!(diag_scale > 0.0)) {
                diag_scale = 1.0;
            }
            mfem::Vector u_rot_frame(n_vdofs);
            u_rot_frame = 0.0;
            if (!solve_plan.rotated_ess_dofs.empty()) {
                mfem::Vector u_ess(n_vdofs);
                u_ess = 0.0;
                for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
                    const int d = solve_plan.rotated_ess_dofs[k];
                    if (d >= 0 && d < n_vdofs) {
                        solve_ess_mask[static_cast<size_t>(d)] = 1u;
                        u_ess(d) = solve_plan.rotated_ess_vals[k];
                        u_rot_frame(d) = solve_plan.rotated_ess_vals[k];
                    }
                }
                k_solve_ptr->Mult(u_ess, au_ess);
                b_elim -= au_ess;

                const int *I = a_elim.GetI();
                const int *J = a_elim.GetJ();
                double *D = a_elim.GetData();
                for (int i = 0; i < n_vdofs; ++i) {
                    for (int k = I[i]; k < I[i + 1]; ++k) {
                        const int j = J[k];
                        if (solve_ess_mask[static_cast<size_t>(i)] != 0u ||
                            solve_ess_mask[static_cast<size_t>(j)] != 0u) {
                            D[k] = (i == j) ? diag_scale : 0.0;
                        }
                    }
                }
                for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
                    const int d = solve_plan.rotated_ess_dofs[k];
                    if (d >= 0 && d < n_vdofs) {
                        b_elim(d) = diag_scale * solve_plan.rotated_ess_vals[k];
                    }
                }
            }

            double free_b_norm2 = 0.0;
            for (int i = 0; i < n_vdofs; ++i) {
                if (solve_ess_mask[static_cast<size_t>(i)] == 0u) {
                    free_b_norm2 += b_elim(i) * b_elim(i);
                }
            }

            if (free_b_norm2 > 0.0) {
                if (policy_.resolved_kind == FemMechanicalCpuSolverKind::MklPardisoDirect) {
                    if (!mkl_solver_) {
                        mkl_solver_ = std::make_unique<CpuMklPardisoSolver>();
                    }
                    if (!mkl_solver_->factorize_sparse_matrix(
                            a_elim,
                            2,
                            policy_.mkl_ooc_mode,
                            nullptr,
                            1.0,
                            error,
                            policy_.mkl_ram_budget_mb)) {
                        mkl_factor_valid_ = false;
                        return false;
                    }
                    if (!mkl_solver_->solve_csr(b_elim.GetData(), u_rot_frame.GetData(), error)) {
                        return false;
                    }
                    out_diag.linear_iterations = 1;
                    // Conditional 1-step external iterative refinement with iparm[7]=0 (04 §5.1)
                    // when the raw backsolve residual exceeds 1e-12 * ||b_elim||_2.
                    {
                        mfem::Vector r_vec(n_vdofs);
                        a_elim.Mult(u_rot_frame, r_vec);
                        r_vec.Neg();
                        r_vec += b_elim;
                        const double b_nrm = b_elim.Norml2();
                        if (b_nrm > 0.0 && r_vec.Norml2() > 1e-12 * b_nrm) {
                            mfem::Vector du_vec(n_vdofs);
                            if (!mkl_solver_->solve_csr(r_vec.GetData(), du_vec.GetData(), error)) {
                                return false;
                            }
                            u_rot_frame += du_vec;
                            out_diag.linear_iterations += 1;
                        }
                    }
                    resolved_solver_label_ = mkl_solver_->resolved_linear_solver_label();
                    if (k_rot_opt == nullptr) {
                        mkl_factor_valid_ = true;
                        cached_a_elim_ = std::make_unique<mfem::SparseMatrix>(a_elim);
                        cached_a_elim_->Finalize();
                        cached_solve_plan_ = solve_plan;
                        cached_au_ess_ = au_ess;
                        cached_diag_scale_ = diag_scale;
                    } else {
                        mkl_factor_valid_ = false;
                    }
                } else {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
                    if (!mumps_solver_) {
                        mumps_solver_ = std::make_unique<MpiMumpsElasticSolver>();
                    }
                    MPI_Comm comm = select_mumps_comm_for_size(n_vdofs);
                    MumpsElasticConfig mcfg{};
                    mcfg.symmetry = MumpsSymmetryKind::Spd;
                    mcfg.use_blr = policy_.mumps_use_blr;
                    mcfg.blr_tol = policy_.mumps_blr_tol;
                    mcfg.rel_tol = std::max(policy_.rtol * 10.0, 1e-10);
                    if (!mumps_solver_->factorize_sparse_matrix(comm, a_elim, mcfg, error)) {
                        mumps_factor_valid_ = false;
                        return false;
                    }
                    MumpsSolveDiagnostics mdiag{};
                    if (!mumps_solver_->solve_replicated_vector(
                            a_elim, b_elim, u_rot_frame, mdiag, error)) {
                        return false;
                    }
                    out_diag.linear_iterations = std::max(1, mdiag.refinement_steps + 1);
                    resolved_solver_label_ = mumps_solver_->resolved_linear_solver_label();
                    if (k_rot_opt == nullptr) {
                        mumps_factor_valid_ = true;
                        cached_a_elim_ = std::make_unique<mfem::SparseMatrix>(a_elim);
                        cached_solve_plan_ = solve_plan;
                        cached_au_ess_ = au_ess;
                        cached_diag_scale_ = diag_scale;
                    } else {
                        mumps_factor_valid_ = false;
                    }
#else
                    error = "MpiMumpsDirect requested without MUMPS/MPI support";
                    return false;
#endif
                }
            }
            if (!solve_plan.node_rotations.empty()) {
                rotate_vector_local_to_lab(solve_plan.node_rotations, u_rot_frame, out_u_mech);
            } else {
                out_u_mech = u_rot_frame;
            }
        } else if (!has_partial_rbm_comp) {
            mfem::Vector u_rot_frame(n_vdofs);
            double solve_res = 0.0;
            if (!solve_cpu_spd_linear_system(
                    *k_solve_ptr,
                    *f_solve_ptr,
                    solve_plan.rotated_ess_dofs,
                    solve_plan.rotated_ess_vals,
                    policy_,
                    &ops_->u_fespace(),
                    u_rot_frame,
                    solve_res,
                    out_diag.linear_iterations,
                    error)) {
                return false;
            }
            resolved_solver_label_ = policy_.label;
            if (!solve_plan.node_rotations.empty()) {
                rotate_vector_local_to_lab(solve_plan.node_rotations, u_rot_frame, out_u_mech);
            } else {
                out_u_mech = u_rot_frame;
            }
        } else if (policy_.resolved_kind == FemMechanicalCpuSolverKind::SparseDirectCpuFallback &&
                   max_comp_dofs <= 2400) {
            // Bounded small-problem dense direct per-component path (strictly nc <= 2400).
            const mfem::SparseMatrix &m_mat = ops_->mass_matrix();
            int total_iters = 0;
            std::vector<uint8_t> solve_ess_mask(static_cast<size_t>(n_vdofs), 0u);
            for (int d : solve_plan.rotated_ess_dofs) {
                if (d >= 0 && d < n_vdofs) {
                    solve_ess_mask[static_cast<size_t>(d)] = 1u;
                }
            }
            mfem::Vector u_rot_frame(n_vdofs);
            u_rot_frame = 0.0;

            for (const auto &comp : mesh_space_->components) {
                const int nc = static_cast<int>(comp.vector_dof_indices.size());
                if (nc == 0) {
                    continue;
                }
                const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
                const bool uses_321_pin = (d_null == 6 && comp.isostatic_pin.valid);

                std::vector<double> f_loc(static_cast<size_t>(nc), 0.0);
                std::vector<int> ess_loc_dofs;
                std::vector<double> ess_loc_vals;
                std::vector<uint8_t> ess_loc_mask(static_cast<size_t>(nc), 0u);
                for (int li = 0; li < nc; ++li) {
                    const int gd = comp.vector_dof_indices[static_cast<size_t>(li)];
                    f_loc[static_cast<size_t>(li)] = (*f_solve_ptr)(gd);
                    if (solve_ess_mask[static_cast<size_t>(gd)] != 0u) {
                        ess_loc_mask[static_cast<size_t>(li)] = 1u;
                        ess_loc_dofs.push_back(li);
                        ess_loc_vals.push_back(solve_ess_map[gd]);
                    }
                }

                std::vector<double> k_loc;
                extract_component_dense_matrix(*k_solve_ptr, comp.vector_dof_indices, k_loc);

                double diag_scale = 0.0;
                for (int i = 0; i < nc; ++i) {
                    diag_scale = std::max(diag_scale, std::abs(k_loc[static_cast<size_t>(i) * nc + i]));
                }
                if (!(diag_scale > 0.0)) {
                    diag_scale = 1.0;
                }
                for (size_t e = 0; e < ess_loc_dofs.size(); ++e) {
                    const int d = ess_loc_dofs[e];
                    const double val = ess_loc_vals[e];
                    if (val != 0.0) {
                        for (int r = 0; r < nc; ++r) {
                            if (ess_loc_mask[static_cast<size_t>(r)] == 0u) {
                                f_loc[static_cast<size_t>(r)] -= k_loc[static_cast<size_t>(r) * nc + d] * val;
                            }
                        }
                    }
                }
                for (int i = 0; i < nc; ++i) {
                    for (int j = 0; j < nc; ++j) {
                        if (ess_loc_mask[static_cast<size_t>(i)] != 0u ||
                            ess_loc_mask[static_cast<size_t>(j)] != 0u) {
                            k_loc[static_cast<size_t>(i) * nc + j] = (i == j) ? diag_scale : 0.0;
                        }
                    }
                }
                for (size_t e = 0; e < ess_loc_dofs.size(); ++e) {
                    f_loc[static_cast<size_t>(ess_loc_dofs[e])] = diag_scale * ess_loc_vals[e];
                }

                if (d_null > 0 && !uses_321_pin) {
                    mfem::Vector mr(n_vdofs);
                    mfem::Vector mr_rot(n_vdofs);
                    std::vector<std::vector<double>> mr_loc(
                        static_cast<size_t>(d_null), std::vector<double>(static_cast<size_t>(nc), 0.0));
                    double max_mr2 = 0.0;
                    for (int m = 0; m < d_null; ++m) {
                        mfem::Vector rv(
                            const_cast<double *>(comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)].data()),
                            n_vdofs);
                        m_mat.Mult(rv, mr);
                        if (!solve_plan.node_rotations.empty()) {
                            rotate_vector_lab_to_local(solve_plan.node_rotations, mr, mr_rot);
                        } else {
                            mr_rot = mr;
                        }
                        double n2 = 0.0;
                        for (int li = 0; li < nc; ++li) {
                            const int gd = comp.vector_dof_indices[static_cast<size_t>(li)];
                            const double val = (ess_loc_mask[static_cast<size_t>(li)] == 0u) ? mr_rot(gd) : 0.0;
                            mr_loc[static_cast<size_t>(m)][static_cast<size_t>(li)] = val;
                            n2 += val * val;
                        }
                        max_mr2 = std::max(max_mr2, n2);
                    }
                    const double sigma = (max_mr2 > 0.0) ? (diag_scale / max_mr2) : diag_scale;
                    for (int m = 0; m < d_null; ++m) {
                        const auto &v = mr_loc[static_cast<size_t>(m)];
                        for (int i = 0; i < nc; ++i) {
                            if (v[static_cast<size_t>(i)] == 0.0) {
                                continue;
                            }
                            const double si = sigma * v[static_cast<size_t>(i)];
                            for (int j = 0; j < nc; ++j) {
                                k_loc[static_cast<size_t>(i) * nc + j] += si * v[static_cast<size_t>(j)];
                            }
                        }
                    }
                }

                std::vector<double> u_loc;
                if (!solve_dense_symmetric_system(nc, std::move(k_loc), f_loc, true, u_loc, error)) {
                    return false;
                }
                for (int li = 0; li < nc; ++li) {
                    u_rot_frame(comp.vector_dof_indices[static_cast<size_t>(li)]) = u_loc[static_cast<size_t>(li)];
                }
                total_iters += 1;
            }
            out_diag.linear_iterations = total_iters;
            resolved_solver_label_ = policy_.label;
            if (!solve_plan.node_rotations.empty()) {
                rotate_vector_local_to_lab(solve_plan.node_rotations, u_rot_frame, out_u_mech);
            } else {
                out_u_mech = u_rot_frame;
            }
        } else {
            // Scalable sparse matrix-free RBM-augmented HypreBoomerAMG PCG path (handles arbitrary
            // large 1 <= d_null < 6 RollerSymmetry / easy-axis K_rot / multi-body systems in O(nnz)!).
#ifndef MFEM_USE_MPI
            error = "Sparse RBM-augmented mechanical solver requires MFEM built with MPI/Hypre";
            return false;
#else
            std::vector<uint8_t> solve_ess_mask(static_cast<size_t>(n_vdofs), 0u);
            mfem::Vector b_elim(*f_solve_ptr);
            mfem::SparseMatrix a_elim(*k_solve_ptr);
            a_elim.Finalize();

            double diag_scale = 0.0;
            for (int i = 0; i < n_vdofs; ++i) {
                diag_scale = std::max(
                    diag_scale,
                    std::abs(static_cast<const mfem::SparseMatrix &>(a_elim)(i, i)));
            }
            if (!(diag_scale > 0.0)) {
                diag_scale = 1.0;
            }

            if (!solve_plan.rotated_ess_dofs.empty()) {
                mfem::Vector u_ess(n_vdofs);
                u_ess = 0.0;
                for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
                    const int d = solve_plan.rotated_ess_dofs[k];
                    if (d >= 0 && d < n_vdofs) {
                        solve_ess_mask[static_cast<size_t>(d)] = 1u;
                        u_ess(d) = solve_plan.rotated_ess_vals[k];
                    }
                }
                mfem::Vector au_ess(n_vdofs);
                k_solve_ptr->Mult(u_ess, au_ess);
                b_elim -= au_ess;

                const int *I = a_elim.GetI();
                const int *J = a_elim.GetJ();
                double *D = a_elim.GetData();
                for (int i = 0; i < n_vdofs; ++i) {
                    for (int k = I[i]; k < I[i + 1]; ++k) {
                        const int j = J[k];
                        if (solve_ess_mask[static_cast<size_t>(i)] != 0u ||
                            solve_ess_mask[static_cast<size_t>(j)] != 0u) {
                            D[k] = (i == j) ? diag_scale : 0.0;
                        }
                    }
                }
                for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
                    const int d = solve_plan.rotated_ess_dofs[k];
                    if (d >= 0 && d < n_vdofs) {
                        b_elim(d) = diag_scale * solve_plan.rotated_ess_vals[k];
                    }
                }
            }

            // Build rank-d_null sparse augmentation vectors v_m = P_free(Q^T * M * r_m).
            const mfem::SparseMatrix &m_mat = ops_->mass_matrix();
            std::vector<mfem::Vector> aug_vecs;
            std::vector<double> aug_sigmas;
            std::vector<uint8_t> reg_dof_mask(static_cast<size_t>(n_vdofs), 0u);
            mfem::Vector mr(n_vdofs), mr_rot(n_vdofs);
            for (const auto &comp : mesh_space_->components) {
                const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
                if (d_null == 0 || (d_null == 6 && comp.isostatic_pin.valid)) {
                    continue;
                }
                for (int gd : comp.vector_dof_indices) {
                    if (solve_ess_mask[static_cast<size_t>(gd)] == 0u) {
                        reg_dof_mask[static_cast<size_t>(gd)] = 1u;
                    }
                }
                for (int m = 0; m < d_null; ++m) {
                    mfem::Vector rv(
                        const_cast<double *>(comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)].data()),
                        n_vdofs);
                    m_mat.Mult(rv, mr);
                    if (!solve_plan.node_rotations.empty()) {
                        rotate_vector_lab_to_local(solve_plan.node_rotations, mr, mr_rot);
                    } else {
                        mr_rot = mr;
                    }
                    mfem::Vector v(n_vdofs);
                    v = 0.0;
                    double n2 = 0.0;
                    for (int gd : comp.vector_dof_indices) {
                        if (solve_ess_mask[static_cast<size_t>(gd)] == 0u) {
                            v(gd) = mr_rot(gd);
                            n2 += mr_rot(gd) * mr_rot(gd);
                        }
                    }
                    if (n2 > 0.0) {
                        aug_vecs.push_back(std::move(v));
                        aug_sigmas.push_back(diag_scale / n2);
                    }
                }
            }

            mfem::Vector u_rot_frame(n_vdofs);
            if (!solve_sparse_rbm_augmented_pcg_amg(
                    a_elim,
                    b_elim,
                    m_lump,
                    reg_dof_mask,
                    diag_scale,
                    aug_vecs,
                    aug_sigmas,
                    policy_,
                    &ops_->u_fespace(),
                    u_rot_frame,
                    out_diag.linear_iterations,
                    error)) {
                return false;
            }
            resolved_solver_label_ = policy_.label;
            if (!solve_plan.node_rotations.empty()) {
                rotate_vector_local_to_lab(solve_plan.node_rotations, u_rot_frame, out_u_mech);
            } else {
                out_u_mech = u_rot_frame;
            }
#endif
        }
    }

    // 3. Exact 2-pass M_s-orthogonal post-projection on every free component.
    out_diag.max_rbm_orthogonality = project_rbm_m_orthogonal(out_u_mech);

    // 4. Re-impose exact Dirichlet & oblique-roller constraints and certify true equilibrium residual.
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n_vdofs) {
            out_u_mech(d) = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
        }
    }
    if (!roller_plan.node_roller_normals.empty()) {
        project_vector_oblique_rollers(roller_plan, out_u_mech);
    }

    // Certify equilibrium residual on all unconstrained DOFs (in roller-rotated frame if oblique rollers exist,
    // so normal roller reaction forces are excluded while all tangential & interior DOFs are verified!).
    mfem::Vector reduced_rhs;
    const mfem::Vector *force_scale = &f_total;
    if (std::any_of(roller_plan.rotated_ess_vals.begin(), roller_plan.rotated_ess_vals.end(),
                    [](double value) { return value != 0.0; })) {
        mfem::Vector lift(n_vdofs);
        lift = 0.0;
        for (size_t k = 0; k < roller_plan.rotated_ess_dofs.size(); ++k) {
            const int d = roller_plan.rotated_ess_dofs[k];
            if (d >= 0 && d < n_vdofs) {
                lift(d) = roller_plan.rotated_ess_vals[k];
            }
        }
        if (!roller_plan.node_rotations.empty()) {
            mfem::Vector lab;
            rotate_vector_local_to_lab(roller_plan.node_rotations, lift, lab);
            lift = lab;
        }
        reduced_rhs.SetSize(n_vdofs);
        k_stat->Mult(lift, reduced_rhs);
        reduced_rhs *= -1.0;
        reduced_rhs += f_total;
        force_scale = &reduced_rhs;
    }
    double max_rel_res = 0.0;
    if (roller_plan.node_rotations.empty()) {
        std::vector<uint8_t> r_ess_mask(static_cast<size_t>(n_vdofs), 0u);
        for (int d : roller_plan.rotated_ess_dofs) {
            if (d >= 0 && d < n_vdofs) {
                r_ess_mask[static_cast<size_t>(d)] = 1u;
            }
        }
        max_rel_res = compute_free_relative_residual(*k_stat, out_u_mech, f_total, *force_scale, r_ess_mask);
    } else {
        mfem::Vector raw_res(n_vdofs);
        k_stat->Mult(out_u_mech, raw_res);
        raw_res -= f_total;
        mfem::Vector rot_res, rot_f;
        rotate_vector_lab_to_local(roller_plan.node_rotations, raw_res, rot_res);
        rotate_vector_lab_to_local(roller_plan.node_rotations, *force_scale, rot_f);
        std::vector<uint8_t> r_ess_mask(static_cast<size_t>(n_vdofs), 0u);
        for (int d : roller_plan.rotated_ess_dofs) {
            if (d >= 0 && d < n_vdofs) {
                r_ess_mask[static_cast<size_t>(d)] = 1u;
            }
        }
        double num2 = 0.0, den2 = 0.0;
        for (int i = 0; i < n_vdofs; ++i) {
            if (r_ess_mask[static_cast<size_t>(i)] != 0u) {
                continue;
            }
            num2 += rot_res(i) * rot_res(i);
            den2 += rot_f(i) * rot_f(i);
        }
        max_rel_res = std::sqrt(num2) / (std::sqrt(den2) + 1e-30);
    }
    out_diag.relative_residual = max_rel_res;

    const double cert_tol = std::max(policy_.rtol * 100.0, 1e-9);
    bool backward_ok = false;
    if (total_rbms == 0 && constraints_.general_roller_constraints.empty() &&
        std::isfinite(max_rel_res) && max_rel_res > cert_tol && max_rel_res <= 1e-5) {
        // Match solve_cpu_spd_linear_system Higham backward-error certification for
        // ill-conditioned clamped structures (e.g. slender cantilevers with kappa ~ 10^8).
        mfem::Vector ku(n_vdofs);
        k_stat->Mult(out_u_mech, ku);
        double r_nrm2 = 0.0, b_nrm2 = 0.0, x_nrm2 = 0.0;
        for (int i = 0; i < n_vdofs; ++i) {
            x_nrm2 += out_u_mech(i) * out_u_mech(i);
            if (ess_mask[static_cast<size_t>(i)] == 0u) {
                const double ri = f_total(i) - ku(i);
                r_nrm2 += ri * ri;
                b_nrm2 += f_total(i) * f_total(i);
            }
        }
        const double k_inf = k_stat->MaxNorm();
        const double denom = k_inf * std::sqrt(x_nrm2) + std::sqrt(b_nrm2);
        const double backward_err = (denom > 0.0) ? (std::sqrt(r_nrm2) / denom) : 0.0;
        backward_ok = (backward_err <= 1e-13);
    }
    if (!std::isfinite(max_rel_res) || (max_rel_res > cert_tol && !backward_ok)) {
        error =
            "quasistatic mechanical solve failed residual certification: rel_residual=" +
            std::to_string(max_rel_res);
        return false;
    }
    out_diag.resolved_linear_solver = resolved_solver_label_;
    out_diag.converged = true;
    return true;
}

bool QuasistaticMechanicsSolver::solve_for_load_taylor_hood(
    const mfem::Vector &f_total,
    const mfem::SparseMatrix *k_rot_opt,
    const mfem::SparseMatrix *k_stat,
    const NodalRotationConstraintPlan &roller_plan,
    const std::vector<uint8_t> &ess_mask,
    mfem::Vector &out_u_mech,
    mfem::Vector &out_p_mech,
    QuasistaticSolveDiagnostics &out_diag,
    std::string &error)
{
    if (policy_.resolved_kind == FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity) {
        error =
            "taylor_hood_requires_symmetric_indefinite_direct_solver: HypreBoomerAMG is SPD-only "
            "and cannot solve Taylor-Hood mixed saddle-point systems";
        return false;
    }
    if (!ops_->b_pu_matrix() || !ops_->c_pp_matrix()) {
        error = "QuasistaticMechanicsSolver: Taylor-Hood B/C_pp matrices are not assembled";
        return false;
    }

    const int n_u = ops_->n_vdofs();
    const int n_p = ops_->n_p_dofs();
    const int n_tot = n_u + n_p;
    const double alpha_p = ops_->alpha_p_static();
    const mfem::SparseMatrix &b_pu = *ops_->b_pu_matrix();
    const mfem::SparseMatrix &c_pp = *ops_->c_pp_matrix();

    out_u_mech.SetSize(n_u);
    out_u_mech = 0.0;
    out_p_mech.SetSize(n_p);
    out_p_mech = 0.0;

    const bool is_mkl = (policy_.resolved_kind == FemMechanicalCpuSolverKind::MklPardisoDirect);
    const bool is_mumps = (policy_.resolved_kind == FemMechanicalCpuSolverKind::MpiMumpsDirect);

    auto solve_cached_or_fresh = [&](const mfem::SparseMatrix &saddle_mat,
                                     const mfem::Vector &rhs_tot,
                                     mfem::Vector &sol_tot,
                                     bool already_factorized) -> bool {
        sol_tot.SetSize(n_tot);
        sol_tot = 0.0;
        if (is_mkl) {
            if (!mkl_solver_) {
                mkl_solver_ = std::make_unique<CpuMklPardisoSolver>();
            }
            if (!already_factorized) {
                if (!mkl_solver_->factorize_sparse_matrix(
                        saddle_mat,
                        /*mtype=*/-2,
                        policy_.mkl_ooc_mode,
                        nullptr,
                        1.0,
                        error,
                        policy_.mkl_ram_budget_mb)) {
                    mkl_factor_valid_ = false;
                    return false;
                }
            }
            if (!mkl_solver_->solve_csr(rhs_tot.GetData(), sol_tot.GetData(), error)) {
                return false;
            }
            out_diag.linear_iterations = 1;
            const double b_nrm = rhs_tot.Norml2();
            if (b_nrm > 0.0) {
                mfem::Vector r_vec(n_tot), dx_vec(n_tot);
                for (int ref = 0; ref < 2; ++ref) {
                    saddle_mat.Mult(sol_tot, r_vec);
                    r_vec.Neg();
                    r_vec += rhs_tot;
                    if (r_vec.Norml2() <= 1e-13 * b_nrm) {
                        break;
                    }
                    if (!mkl_solver_->solve_csr(r_vec.GetData(), dx_vec.GetData(), error)) {
                        return false;
                    }
                    sol_tot += dx_vec;
                    out_diag.linear_iterations += 1;
                }
            }
            resolved_solver_label_ = mkl_solver_->resolved_linear_solver_label();
            return true;
        }
        if (is_mumps) {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
            if (!mumps_solver_) {
                mumps_solver_ = std::make_unique<MpiMumpsElasticSolver>();
            }
            if (!already_factorized) {
                MPI_Comm comm = select_mumps_comm_for_size(n_tot);
                MumpsElasticConfig mcfg{};
                mcfg.symmetry = MumpsSymmetryKind::SymmetricIndefinite;
                mcfg.use_blr = policy_.mumps_use_blr;
                mcfg.blr_tol = policy_.mumps_blr_tol;
                mcfg.workspace_relaxation_pct = 40;
                mcfg.max_refinement_steps = 2;
                mcfg.rel_tol = std::max(policy_.rtol * 10.0, 1e-10);
                if (!mumps_solver_->factorize_sparse_matrix(comm, saddle_mat, mcfg, error)) {
                    mumps_factor_valid_ = false;
                    return false;
                }
            }
            MumpsSolveDiagnostics mdiag{};
            if (!mumps_solver_->solve_replicated_vector(saddle_mat, rhs_tot, sol_tot, mdiag, error)) {
                return false;
            }
            out_diag.linear_iterations = std::max(1, mdiag.refinement_steps + 1);
            resolved_solver_label_ = mumps_solver_->resolved_linear_solver_label();
            return true;
#else
            error = "MpiMumpsDirect requested without MUMPS/MPI support";
            return false;
#endif
        }
        // Bounded dense symmetric indefinite fallback (require_spd = false).
        if (n_tot > 3200) {
            error =
                "taylor_hood_requires_symmetric_indefinite_direct_solver: dense fallback exceeds "
                "size limit without MKL PARDISO or MUMPS";
            return false;
        }
        std::vector<int> all_dofs(static_cast<size_t>(n_tot));
        for (int i = 0; i < n_tot; ++i) {
            all_dofs[static_cast<size_t>(i)] = i;
        }
        std::vector<double> dense_a;
        extract_component_dense_matrix(saddle_mat, all_dofs, dense_a);
        std::vector<double> b_vec(static_cast<size_t>(n_tot));
        for (int i = 0; i < n_tot; ++i) {
            b_vec[static_cast<size_t>(i)] = rhs_tot(i);
        }
        std::vector<double> x_vec;
        if (!solve_dense_symmetric_system(n_tot, std::move(dense_a), b_vec, false, x_vec, error)) {
            return false;
        }
        for (int i = 0; i < n_tot; ++i) {
            sol_tot(i) = x_vec[static_cast<size_t>(i)];
        }
        out_diag.linear_iterations = 1;
        resolved_solver_label_ = policy_.label;
        return true;
    };

    mfem::Vector sol_tot(n_tot);
    sol_tot = 0.0;
    NodalRotationConstraintPlan active_plan;

    const bool can_reuse_factor =
        (is_mkl || is_mumps) && k_rot_opt == nullptr && cached_a_elim_ &&
        cached_a_elim_->Height() == n_tot &&
        ((is_mkl && mkl_factor_valid_ && mkl_solver_ && mkl_solver_->is_factorized()) ||
         (is_mumps && mumps_factor_valid_ && mumps_solver_ && mumps_solver_->is_factorized()));

    if (can_reuse_factor) {
        active_plan = cached_solve_plan_;
        mfem::Vector f_rot_frame;
        const mfem::Vector *f_solve_ptr = &f_total;
        if (!active_plan.node_rotations.empty()) {
            rotate_vector_lab_to_local(active_plan.node_rotations, f_total, f_rot_frame);
            f_solve_ptr = &f_rot_frame;
        }
        mfem::Vector rhs_tot(n_tot);
        rhs_tot = 0.0;
        for (int i = 0; i < n_u; ++i) {
            rhs_tot(i) = (*f_solve_ptr)(i);
            if (cached_au_ess_.Size() == n_u) {
                rhs_tot(i) -= cached_au_ess_(i);
            }
        }
        if (cached_bu_ess_.Size() == n_p) {
            for (int a = 0; a < n_p; ++a) {
                rhs_tot(n_u + a) = -cached_alpha_p_ * cached_bu_ess_(a);
            }
        }
        for (size_t k = 0; k < active_plan.rotated_ess_dofs.size(); ++k) {
            const int d = active_plan.rotated_ess_dofs[k];
            if (d >= 0 && d < n_u) {
                rhs_tot(d) = cached_diag_scale_ * active_plan.rotated_ess_vals[k];
            }
        }
        if (rhs_tot.Norml2() > 0.0) {
            if (!solve_cached_or_fresh(*cached_a_elim_, rhs_tot, sol_tot, true)) {
                return false;
            }
        }
    } else {
        // Build solve plan incorporating oblique rollers, 3-2-1 Q_s pins (d_null == 6),
        // and pivoted RBM pins (1 <= d_null < 6) strictly on displacement DOFs 0..n_u-1!
        NodalRotationConstraintPlan solve_plan = roller_plan;
        std::unordered_map<int, double> solve_ess_map;
        for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
            solve_ess_map[solve_plan.rotated_ess_dofs[k]] = solve_plan.rotated_ess_vals[k];
        }
        bool has_partial_rbm = false;
        for (const auto &comp : mesh_space_->components) {
            const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
            if (d_null == 6 && comp.isostatic_pin.valid) {
                const auto &pin = comp.isostatic_pin;
                for (int p = 0; p < 3; ++p) {
                    solve_plan.node_rotations[pin.node_ids[static_cast<size_t>(p)]] = pin.q_s;
                }
                const int p0 = 3 * pin.node_ids[0];
                const int p1 = 3 * pin.node_ids[1];
                const int p2 = 3 * pin.node_ids[2];
                solve_ess_map[p0 + 0] = 0.0;
                solve_ess_map[p0 + 1] = 0.0;
                solve_ess_map[p0 + 2] = 0.0;
                solve_ess_map[p1 + 1] = 0.0;
                solve_ess_map[p1 + 2] = 0.0;
                solve_ess_map[p2 + 2] = 0.0;
            } else if (d_null > 0) {
                has_partial_rbm = true;
            }
        }
        if (has_partial_rbm) {
            std::vector<uint8_t> cur_ess_mask(static_cast<size_t>(n_u), 0u);
            for (const auto &kv : solve_ess_map) {
                if (kv.first >= 0 && kv.first < n_u) {
                    cur_ess_mask[static_cast<size_t>(kv.first)] = 1u;
                }
            }
            for (const auto &comp : mesh_space_->components) {
                const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
                if (d_null == 0 || (d_null == 6 && comp.isostatic_pin.valid)) {
                    continue;
                }
                std::vector<std::vector<double>> rbm_rot(static_cast<size_t>(d_null));
                for (int m = 0; m < d_null; ++m) {
                    if (!solve_plan.node_rotations.empty()) {
                        mfem::Vector rv(
                            const_cast<double *>(comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)].data()),
                            n_u);
                        mfem::Vector rv_rot(n_u);
                        rotate_vector_lab_to_local(solve_plan.node_rotations, rv, rv_rot);
                        rbm_rot[static_cast<size_t>(m)].assign(
                            rv_rot.GetData(), rv_rot.GetData() + n_u);
                    } else {
                        rbm_rot[static_cast<size_t>(m)] = comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)];
                    }
                }
                std::vector<int> pin_dofs;
                if (!select_pivoted_rbm_pin_dofs(
                        n_u, comp.vector_dof_indices, rbm_rot, cur_ess_mask, pin_dofs, error)) {
                    return false;
                }
                for (int pd : pin_dofs) {
                    solve_ess_map[pd] = 0.0;
                    cur_ess_mask[static_cast<size_t>(pd)] = 1u;
                }
            }
        }

        solve_plan.rotated_ess_dofs.clear();
        solve_plan.rotated_ess_vals.clear();
        {
            std::vector<std::pair<int, double>> sorted_ess(solve_ess_map.begin(), solve_ess_map.end());
            std::sort(sorted_ess.begin(), sorted_ess.end(),
                [](const auto &a, const auto &b) { return a.first < b.first; });
            for (const auto &kv : sorted_ess) {
                solve_plan.rotated_ess_dofs.push_back(kv.first);
                solve_plan.rotated_ess_vals.push_back(kv.second);
            }
        }
        active_plan = solve_plan;

        mfem::SparseMatrix k_rot_frame, b_rot_frame;
        const mfem::SparseMatrix *k_solve_ptr = k_stat;
        const mfem::SparseMatrix *b_solve_ptr = &b_pu;
        mfem::Vector f_rot_frame;
        const mfem::Vector *f_solve_ptr = &f_total;
        if (!solve_plan.node_rotations.empty()) {
            apply_nodal_rotations_to_sparse_matrix(*k_stat, solve_plan.node_rotations, k_rot_frame);
            apply_nodal_rotations_to_b_matrix(b_pu, solve_plan.node_rotations, b_rot_frame);
            rotate_vector_lab_to_local(solve_plan.node_rotations, f_total, f_rot_frame);
            k_solve_ptr = &k_rot_frame;
            b_solve_ptr = &b_rot_frame;
            f_solve_ptr = &f_rot_frame;
        }

        std::vector<uint8_t> solve_ess_mask(static_cast<size_t>(n_u), 0u);
        mfem::Vector u_ess(n_u);
        u_ess = 0.0;
        for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
            const int d = solve_plan.rotated_ess_dofs[k];
            if (d >= 0 && d < n_u) {
                solve_ess_mask[static_cast<size_t>(d)] = 1u;
                u_ess(d) = solve_plan.rotated_ess_vals[k];
            }
        }

        double diag_scale = 0.0;
        for (int i = 0; i < n_u; ++i) {
            diag_scale = std::max(
                diag_scale,
                std::abs(static_cast<const mfem::SparseMatrix &>(*k_solve_ptr)(i, i)));
        }
        if (!(diag_scale > 0.0)) {
            diag_scale = 1.0;
        }

        // Inhomogeneous Dirichlet lifting on BOTH displacement AND pressure rows!
        mfem::Vector au_ess(n_u), bu_ess(n_p);
        au_ess = 0.0;
        bu_ess = 0.0;
        if (!solve_plan.rotated_ess_dofs.empty()) {
            k_solve_ptr->Mult(u_ess, au_ess);
            b_solve_ptr->Mult(u_ess, bu_ess);
        }

        mfem::Vector rhs_tot(n_tot);
        rhs_tot = 0.0;
        for (int i = 0; i < n_u; ++i) {
            rhs_tot(i) = (*f_solve_ptr)(i) - au_ess(i);
        }
        for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
            const int d = solve_plan.rotated_ess_dofs[k];
            if (d >= 0 && d < n_u) {
                rhs_tot(d) = diag_scale * solve_plan.rotated_ess_vals[k];
            }
        }
        for (int a = 0; a < n_p; ++a) {
            rhs_tot(n_u + a) = -alpha_p * bu_ess(a);
        }

        // Assemble scaled symmetric indefinite saddle-point matrix:
        //   [ A_uu_elim ,  alpha_p * B_free^T ]
        //   [ alpha_p * B_free , -alpha_p^2 * C_pp ]
        auto saddle = std::make_unique<mfem::SparseMatrix>(n_tot, n_tot);
        {
            const int *Ik = k_solve_ptr->GetI();
            const int *Jk = k_solve_ptr->GetJ();
            const double *Dk = k_solve_ptr->GetData();
            for (int i = 0; i < n_u; ++i) {
                if (solve_ess_mask[static_cast<size_t>(i)] != 0u) {
                    saddle->Add(i, i, diag_scale);
                    continue;
                }
                for (int k = Ik[i]; k < Ik[i + 1]; ++k) {
                    const int j = Jk[k];
                    if (j < 0 || j >= n_u || solve_ess_mask[static_cast<size_t>(j)] != 0u) {
                        continue;
                    }
                    if (Dk[k] != 0.0) {
                        saddle->Add(i, j, Dk[k]);
                    }
                }
            }
            const int *Ib = b_solve_ptr->GetI();
            const int *Jb = b_solve_ptr->GetJ();
            const double *Db = b_solve_ptr->GetData();
            for (int a = 0; a < n_p; ++a) {
                for (int k = Ib[a]; k < Ib[a + 1]; ++k) {
                    const int j = Jb[k];
                    if (j < 0 || j >= n_u || solve_ess_mask[static_cast<size_t>(j)] != 0u) {
                        continue;
                    }
                    const double v = alpha_p * Db[k];
                    if (v != 0.0) {
                        saddle->Add(n_u + a, j, v);
                        saddle->Add(j, n_u + a, v);
                    }
                }
            }
            const double neg_a2 = -(alpha_p * alpha_p);
            const int *Ic = c_pp.GetI();
            const int *Jc = c_pp.GetJ();
            const double *Dc = c_pp.GetData();
            for (int a = 0; a < n_p; ++a) {
                for (int k = Ic[a]; k < Ic[a + 1]; ++k) {
                    const int b = Jc[k];
                    const double v = neg_a2 * Dc[k];
                    if (v != 0.0) {
                        saddle->Add(n_u + a, n_u + b, v);
                    }
                }
            }
        }
        saddle->Finalize();

        if (rhs_tot.Norml2() > 0.0) {
            if (!solve_cached_or_fresh(*saddle, rhs_tot, sol_tot, false)) {
                return false;
            }
            if (k_rot_opt == nullptr && (is_mkl || is_mumps)) {
                cached_a_elim_ = std::move(saddle);
                cached_solve_plan_ = solve_plan;
                cached_au_ess_ = au_ess;
                cached_bu_ess_ = bu_ess;
                cached_diag_scale_ = diag_scale;
                cached_alpha_p_ = alpha_p;
                if (is_mkl) {
                    mkl_factor_valid_ = true;
                }
                if (is_mumps) {
                    mumps_factor_valid_ = true;
                }
            } else {
                mkl_factor_valid_ = false;
                mumps_factor_valid_ = false;
            }
        }
    }

    // Unpack displacement (local -> lab) and physical pressure P = alpha_p * P_tilde.
    mfem::Vector u_rot_frame(n_u);
    for (int i = 0; i < n_u; ++i) {
        u_rot_frame(i) = sol_tot(i);
    }
    for (int a = 0; a < n_p; ++a) {
        out_p_mech(a) = alpha_p * sol_tot(n_u + a);
    }
    if (!active_plan.node_rotations.empty()) {
        rotate_vector_local_to_lab(active_plan.node_rotations, u_rot_frame, out_u_mech);
    } else {
        out_u_mech = u_rot_frame;
    }

    // Exact 2-pass M_s-orthogonal RBM post-projection on displacement block ONLY (B * R == 0 identically!).
    out_diag.max_rbm_orthogonality = project_rbm_m_orthogonal(out_u_mech);

    // Re-impose exact Dirichlet & oblique-roller constraints on displacement.
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n_u) {
            out_u_mech(d) = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
        }
    }
    if (!roller_plan.node_roller_normals.empty()) {
        project_vector_oblique_rollers(roller_plan, out_u_mech);
    }

    // Certify BOTH momentum residual r_u = (A_uu + K_rot) U + B^T P - f_total on free displacement DOFs
    // AND pressure constraint residual r_p = B U - C_pp P over ALL pressure DOFs!
    mfem::Vector ku(n_u), btp(n_u), raw_res_u(n_u);
    k_stat->Mult(out_u_mech, ku);
    b_pu.MultTranspose(out_p_mech, btp);
    for (int i = 0; i < n_u; ++i) {
        raw_res_u(i) = ku(i) + btp(i) - f_total(i);
    }

    std::vector<uint8_t> r_ess_mask(static_cast<size_t>(n_u), 0u);
    for (int d : roller_plan.rotated_ess_dofs) {
        if (d >= 0 && d < n_u) {
            r_ess_mask[static_cast<size_t>(d)] = 1u;
        }
    }
    double u_num2 = 0.0, u_den2 = 0.0;
    if (roller_plan.node_rotations.empty()) {
        for (int i = 0; i < n_u; ++i) {
            if (r_ess_mask[static_cast<size_t>(i)] != 0u) {
                continue;
            }
            u_num2 += raw_res_u(i) * raw_res_u(i);
            u_den2 += f_total(i) * f_total(i);
        }
    } else {
        mfem::Vector rot_res, rot_f;
        rotate_vector_lab_to_local(roller_plan.node_rotations, raw_res_u, rot_res);
        rotate_vector_lab_to_local(roller_plan.node_rotations, f_total, rot_f);
        for (int i = 0; i < n_u; ++i) {
            if (r_ess_mask[static_cast<size_t>(i)] != 0u) {
                continue;
            }
            u_num2 += rot_res(i) * rot_res(i);
            u_den2 += rot_f(i) * rot_f(i);
        }
    }
    // Include B^T P norm when inhomogeneous Dirichlet BCs drive zero external force f_total == 0!
    double btp_free_nrm2 = 0.0, ku_free_nrm2 = 0.0;
    for (int i = 0; i < n_u; ++i) {
        if (ess_mask[static_cast<size_t>(i)] == 0u) {
            btp_free_nrm2 += btp(i) * btp(i);
            ku_free_nrm2 += ku(i) * ku(i);
        }
    }
    const double u_scale = std::max({std::sqrt(u_den2), std::sqrt(ku_free_nrm2), std::sqrt(btp_free_nrm2)});
    const double rel_res_u = std::sqrt(u_num2) / (u_scale + 1e-30);

    mfem::Vector bu(n_p), cp(n_p);
    b_pu.Mult(out_u_mech, bu);
    c_pp.Mult(out_p_mech, cp);
    double p_num2 = 0.0, bu_nrm2 = 0.0, cp_nrm2 = 0.0;
    for (int a = 0; a < n_p; ++a) {
        const double rp = bu(a) - cp(a);
        p_num2 += rp * rp;
        bu_nrm2 += bu(a) * bu(a);
        cp_nrm2 += cp(a) * cp(a);
    }
    const double p_scale = std::max({
        std::sqrt(bu_nrm2),
        std::sqrt(cp_nrm2),
        (alpha_p > 0.0) ? (u_scale / alpha_p) : 0.0,
    });
    const double rel_res_p = std::sqrt(p_num2) / (p_scale + 1e-30);

    out_diag.relative_residual = std::max(rel_res_u, rel_res_p);
    out_diag.pressure_residual_rel = rel_res_p;

    const double cert_tol = std::max(policy_.rtol * 100.0, 1e-9);
    if (!std::isfinite(rel_res_u) || !std::isfinite(rel_res_p) ||
        rel_res_u > cert_tol || rel_res_p > cert_tol) {
        error =
            "quasistatic Taylor-Hood saddle-point solve failed residual certification: rel_u=" +
            std::to_string(rel_res_u) + ", rel_p=" + std::to_string(rel_res_p);
        return false;
    }
    out_diag.resolved_linear_solver = resolved_solver_label_;
    out_diag.converged = true;
    return true;
}

bool QuasistaticMechanicsSolver::solve_for_load_green_lagrange(
    const mfem::Vector &f_total,
    const mfem::SparseMatrix *k_rot_opt,
    const NodalRotationConstraintPlan &roller_plan,
    const std::vector<uint8_t> &ess_mask,
    mfem::Vector &out_u_mech,
    QuasistaticSolveDiagnostics &out_diag,
    std::string &error)
{
    (void)ess_mask;
    const int n_vdofs = ops_->n_vdofs();
    const uint32_t max_iters = std::max(1u, nonlinear_cfg_.max_iterations);
    const uint32_t load_steps = std::max(1u, nonlinear_cfg_.load_steps);
    const double rtol = (nonlinear_cfg_.rtol > 0.0 && std::isfinite(nonlinear_cfg_.rtol))
        ? nonlinear_cfg_.rtol
        : 1.0e-10;
    const double atol = (nonlinear_cfg_.atol >= 0.0 && std::isfinite(nonlinear_cfg_.atol))
        ? nonlinear_cfg_.atol
        : 1.0e-12;

    // Build rotated essential BC + 3-2-1 isostatic pin plan (same exact pinning as linear path).
    NodalRotationConstraintPlan solve_plan = roller_plan;
    std::unordered_map<int, double> solve_ess_map;
    for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
        solve_ess_map[solve_plan.rotated_ess_dofs[k]] = solve_plan.rotated_ess_vals[k];
    }
    for (const auto &comp : mesh_space_->components) {
        const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
        if (d_null == 6 && comp.isostatic_pin.valid) {
            const auto &pin = comp.isostatic_pin;
            for (int p = 0; p < 3; ++p) {
                solve_plan.node_rotations[pin.node_ids[static_cast<size_t>(p)]] = pin.q_s;
            }
            const int p0 = 3 * pin.node_ids[0];
            const int p1 = 3 * pin.node_ids[1];
            const int p2 = 3 * pin.node_ids[2];
            solve_ess_map[p0 + 0] = 0.0;
            solve_ess_map[p0 + 1] = 0.0;
            solve_ess_map[p0 + 2] = 0.0;
            solve_ess_map[p1 + 1] = 0.0;
            solve_ess_map[p1 + 2] = 0.0;
            solve_ess_map[p2 + 2] = 0.0;
        } else if (d_null > 0) {
            std::vector<uint8_t> cur_ess_mask(static_cast<size_t>(n_vdofs), 0u);
            for (const auto &kv : solve_ess_map) {
                if (kv.first >= 0 && kv.first < n_vdofs) {
                    cur_ess_mask[static_cast<size_t>(kv.first)] = 1u;
                }
            }
            std::vector<std::vector<double>> rbm_rot(static_cast<size_t>(d_null));
            for (int m = 0; m < d_null; ++m) {
                if (!solve_plan.node_rotations.empty()) {
                    mfem::Vector rv(
                        const_cast<double *>(comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)].data()),
                        n_vdofs);
                    mfem::Vector rv_rot(n_vdofs);
                    rotate_vector_lab_to_local(solve_plan.node_rotations, rv, rv_rot);
                    rbm_rot[static_cast<size_t>(m)].assign(rv_rot.GetData(), rv_rot.GetData() + n_vdofs);
                } else {
                    rbm_rot[static_cast<size_t>(m)] = comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)];
                }
            }
            std::vector<int> pin_dofs;
            if (!select_pivoted_rbm_pin_dofs(
                    n_vdofs, comp.vector_dof_indices, rbm_rot, cur_ess_mask, pin_dofs, error)) {
                return false;
            }
            for (int pd : pin_dofs) {
                solve_ess_map[pd] = 0.0;
            }
        }
    }
    std::vector<int> solve_ess_dofs;
    std::vector<double> solve_ess_vals;
    solve_ess_dofs.reserve(solve_ess_map.size());
    solve_ess_vals.reserve(solve_ess_map.size());
    std::vector<uint8_t> solve_ess_mask(static_cast<size_t>(n_vdofs), 0u);
    for (const auto &kv : solve_ess_map) {
        if (kv.first >= 0 && kv.first < n_vdofs) {
            solve_ess_dofs.push_back(kv.first);
            solve_ess_vals.push_back(kv.second);
            solve_ess_mask[static_cast<size_t>(kv.first)] = 1u;
        }
    }

    auto eval_residual_and_bc = [&](
            const mfem::Vector &u_vec,
            const mfem::Vector &r_int_vec,
            const mfem::Vector &f_step_vec,
            const std::vector<double> &ess_vals_step,
            double max_abs_ud,
            mfem::Vector &out_res_rot,
            mfem::Vector &out_u_rot,
            double &out_free_res_norm,
            double &out_rel_res,
            double &out_bc_err,
            bool &out_bc_ok) {
        mfem::Vector res_lab(f_step_vec);
        res_lab -= r_int_vec;
        if (!solve_plan.node_rotations.empty()) {
            rotate_vector_lab_to_local(solve_plan.node_rotations, res_lab, out_res_rot);
            rotate_vector_lab_to_local(solve_plan.node_rotations, u_vec, out_u_rot);
        } else {
            out_res_rot = res_lab;
            out_u_rot = u_vec;
        }
        double free_r2 = 0.0;
        for (int i = 0; i < n_vdofs; ++i) {
            if (solve_ess_mask[static_cast<size_t>(i)] == 0u) {
                free_r2 += out_res_rot(i) * out_res_rot(i);
            }
        }
        out_free_res_norm = std::sqrt(free_r2);
        const double force_scale = std::max({f_step_vec.Norml2(), r_int_vec.Norml2(), 1.0e-30});
        out_rel_res = (force_scale > 1.0e-30) ? (out_free_res_norm / force_scale) : out_free_res_norm;
        out_bc_err = 0.0;
        for (size_t k = 0; k < solve_ess_dofs.size(); ++k) {
            out_bc_err = std::max(
                out_bc_err,
                std::abs(ess_vals_step[k] - out_u_rot(solve_ess_dofs[k])));
        }
        out_bc_ok = (out_bc_err <= 1.0e-13 * std::max(max_abs_ud, u_vec.Normlinf()));
    };

    mfem::Vector u_curr(n_vdofs);
    u_curr = 0.0;
    double e_el = 0.0;
    double min_j = 1.0;
    double max_gl_e = 0.0;
    uint32_t total_newton_iters = 0u;
    int total_linear_iters = 0;
    double final_rel_res = 0.0;

    for (uint32_t step_idx = 1u; step_idx <= load_steps; ++step_idx) {
        const double alpha = static_cast<double>(step_idx) / static_cast<double>(load_steps);
        mfem::Vector f_step(f_total);
        f_step *= alpha;
        std::vector<double> ess_vals_step(solve_ess_vals.size(), 0.0);
        double max_abs_ud = 0.0;
        for (size_t k = 0; k < solve_ess_vals.size(); ++k) {
            ess_vals_step[k] = alpha * solve_ess_vals[k];
            max_abs_ud = std::max(max_abs_ud, std::abs(ess_vals_step[k]));
        }

        bool step_converged = false;
        std::string last_inversion_err;
        double step_rel_res = 0.0;
        bool step_bc_ok = false;

        for (uint32_t iter = 0u; iter < max_iters; ++iter) {
            mfem::Vector r_int;
            std::unique_ptr<mfem::SparseMatrix> k_tan;
            if (!ops_->assemble_green_lagrange_internal_force_and_tangent(
                    u_curr, r_int, &k_tan, e_el, min_j, max_gl_e, error)) {
                return false;
            }
            if (k_rot_opt != nullptr) {
                mfem::Vector kr_u(n_vdofs);
                k_rot_opt->Mult(u_curr, kr_u);
                r_int += kr_u;
                std::unique_ptr<mfem::SparseMatrix> k_sum(mfem::Add(1.0, *k_tan, 1.0, *k_rot_opt));
                k_sum->Finalize();
                k_tan = std::move(k_sum);
            }

            mfem::Vector res_rot, u_rot;
            double free_res_norm = 0.0;
            double rel_res = 0.0;
            double bc_err = 0.0;
            bool bc_ok = false;
            eval_residual_and_bc(
                u_curr, r_int, f_step, ess_vals_step, max_abs_ud,
                res_rot, u_rot, free_res_norm, rel_res, bc_err, bc_ok);
            step_rel_res = rel_res;
            step_bc_ok = bc_ok;

            if (bc_ok && (rel_res <= rtol || free_res_norm <= atol)) {
                step_converged = true;
                break;
            }

            // Build incremental Dirichlet values du_ess = u_D_step - u_rot(ess).
            std::vector<double> du_ess(solve_ess_dofs.size(), 0.0);
            for (size_t k = 0; k < solve_ess_dofs.size(); ++k) {
                du_ess[k] = ess_vals_step[k] - u_rot(solve_ess_dofs[k]);
            }

            mfem::SparseMatrix k_rot_frame;
            const mfem::SparseMatrix *k_solve = k_tan.get();
            if (!solve_plan.node_rotations.empty()) {
                apply_nodal_rotations_to_sparse_matrix(*k_tan, solve_plan.node_rotations, k_rot_frame);
                k_solve = &k_rot_frame;
            }

            mfem::Vector du_rot(n_vdofs);
            double lin_rel = 0.0;
            int lin_iters = 0;
            if (!solve_cpu_symmetric_linear_system(
                    *k_solve, res_rot, solve_ess_dofs, du_ess,
                    policy_, &ops_->u_fespace(), true,
                    du_rot, lin_rel, lin_iters, error)) {
                if (!last_inversion_err.empty()) {
                    error = last_inversion_err;
                }
                return false;
            }
            total_linear_iters += lin_iters;

            mfem::Vector du_lab;
            if (!solve_plan.node_rotations.empty()) {
                rotate_vector_local_to_lab(solve_plan.node_rotations, du_rot, du_lab);
            } else {
                du_lab = du_rot;
            }

            // Backtracking line search enforcing strict det(F) > 0 everywhere.
            bool accepted = false;
            mfem::Vector u_trial(n_vdofs);
            mfem::Vector r_trial;
            double e_trial = 0.0, min_j_trial = 1.0, max_e_trial = 0.0;
            double trial_free_res = 0.0, trial_rel_res = 0.0, trial_bc_err = 0.0;
            bool trial_bc_ok = false;

            double step_len = 1.0;
            for (int ls = 0; ls < 12; ++ls) {
                u_trial = u_curr;
                u_trial.Add(step_len, du_lab);
                std::string trial_err;
                if (!ops_->assemble_green_lagrange_internal_force_and_tangent(
                        u_trial, r_trial, nullptr, e_trial, min_j_trial, max_e_trial, trial_err)) {
                    last_inversion_err = trial_err;
                    step_len *= 0.5;
                    continue;
                }
                if (k_rot_opt != nullptr) {
                    mfem::Vector kr_u(n_vdofs);
                    k_rot_opt->Mult(u_trial, kr_u);
                    r_trial += kr_u;
                }
                mfem::Vector res_t_rot, u_t_rot;
                eval_residual_and_bc(
                    u_trial, r_trial, f_step, ess_vals_step, max_abs_ud,
                    res_t_rot, u_t_rot, trial_free_res, trial_rel_res, trial_bc_err, trial_bc_ok);

                // Accept full Newton step immediately whenever J > 0 and either BC lift is active
                // or residual is well-behaved (preserves pure quadratic Newton convergence).
                const bool bc_lift = !bc_ok;
                const bool res_ok = (trial_free_res <= 1.05 * free_res_norm) ||
                                    (trial_rel_res <= rtol) ||
                                    (trial_free_res <= atol);
                if (bc_lift || res_ok || ls == 11) {
                    accepted = true;
                    break;
                }
                step_len *= 0.5;
            }

            if (!accepted) {
                error = !last_inversion_err.empty()
                    ? last_inversion_err
                    : "element_inversion_negative_jacobian: Newton line search could not maintain det(F) > 0";
                return false;
            }

            u_curr = u_trial;
            e_el = e_trial;
            min_j = min_j_trial;
            max_gl_e = max_e_trial;
            ++total_newton_iters;
            step_rel_res = trial_rel_res;
            step_bc_ok = trial_bc_ok;

            if (trial_bc_ok && (trial_rel_res <= rtol || trial_free_res <= atol)) {
                step_converged = true;
                break;
            }
        }

        final_rel_res = step_rel_res;
        if (!step_converged) {
            if (!step_bc_ok && !last_inversion_err.empty()) {
                error = last_inversion_err;
            } else {
                error = "green_lagrange_newton_did_not_converge: load step " +
                        std::to_string(step_idx) + "/" + std::to_string(load_steps) +
                        " reached max_iterations=" + std::to_string(max_iters) +
                        " with rel_residual=" + std::to_string(step_rel_res);
            }
            return false;
        }
    }

    if (out_diag.total_rbm_nullspace_dim > 0) {
        out_diag.max_rbm_orthogonality = project_rbm_m_orthogonal(u_curr);
        mfem::Vector r_chk;
        if (!ops_->assemble_green_lagrange_internal_force_and_tangent(
                u_curr, r_chk, nullptr, e_el, min_j, max_gl_e, error)) {
            return false;
        }
    }

    out_u_mech = u_curr;
    out_diag.converged = true;
    out_diag.relative_residual = final_rel_res;
    out_diag.linear_iterations = total_linear_iters;
    out_diag.newton_iterations = total_newton_iters;
    out_diag.newton_rel_residual = final_rel_res;
    out_diag.e_el_j = e_el;
    out_diag.interface_energy_j = ops_->compute_interface_energy(out_u_mech);
    out_diag.min_deformation_jacobian = min_j;
    out_diag.max_green_lagrange_strain = max_gl_e;
    out_diag.resolved_linear_solver = resolved_solver_label_;
    return true;
}

bool QuasistaticMechanicsSolver::solve_for_load_piezo(
    const mfem::Vector &f_total,
    const mfem::SparseMatrix *k_rot_opt,
    const mfem::SparseMatrix *k_stat,
    const NodalRotationConstraintPlan &roller_plan,
    const std::vector<uint8_t> &ess_mask,
    double eval_time_s,
    mfem::Vector &out_u_mech,
    mfem::Vector &out_phi_cond,
    QuasistaticSolveDiagnostics &out_diag,
    std::string &error)
{
    if (policy_.resolved_kind == FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity) {
        error =
            "piezo_requires_symmetric_indefinite_direct_solver: HypreBoomerAMG is SPD-only "
            "and cannot solve coupled piezoelectric saddle-point systems";
        return false;
    }
    if (piezo_ops_ == nullptr || !piezo_ops_->active()) {
        error = "QuasistaticMechanicsSolver::solve_for_load_piezo called without active piezo operators";
        return false;
    }

    const int n_u = ops_->n_vdofs();
    const int n_phi = piezo_ops_->num_condensed_dofs();
    const int n_tot = n_u + n_phi;
    const mfem::SparseMatrix &k_phi_u = piezo_ops_->k_phi_u();
    const mfem::SparseMatrix &k_u_phi = piezo_ops_->k_u_phi();
    const mfem::SparseMatrix &k_phi_phi = piezo_ops_->k_phi_phi();
    const mfem::Vector &q_phi_static = piezo_ops_->q_phi_static();
    const std::vector<uint8_t> &phi_ess_mask = piezo_ops_->ess_mask();

    out_u_mech.SetSize(n_u);
    out_u_mech = 0.0;
    out_phi_cond.SetSize(n_phi);
    out_phi_cond = 0.0;

    mfem::Vector phi_dir(n_phi);
    if (!piezo_ops_->evaluate_dirichlet_potential(eval_time_s, phi_dir, error)) {
        return false;
    }
    mfem::Vector kpp_phi_dir(n_phi);
    k_phi_phi.Mult(phi_dir, kpp_phi_dir);

    const double s_phi = piezo_ops_->compute_congruent_phi_scale(*k_stat);
    const bool is_mkl = (policy_.resolved_kind == FemMechanicalCpuSolverKind::MklPardisoDirect);
    const bool is_mumps = (policy_.resolved_kind == FemMechanicalCpuSolverKind::MpiMumpsDirect);

    auto solve_cached_or_fresh = [&](const mfem::SparseMatrix &saddle_mat,
                                     const mfem::Vector &rhs_tot,
                                     mfem::Vector &sol_tot,
                                     bool already_factorized) -> bool {
        sol_tot.SetSize(n_tot);
        sol_tot = 0.0;
        if (is_mkl) {
            if (!mkl_solver_) {
                mkl_solver_ = std::make_unique<CpuMklPardisoSolver>();
            }
            if (!already_factorized) {
                if (!mkl_solver_->factorize_sparse_matrix(
                        saddle_mat,
                        /*mtype=*/-2,
                        policy_.mkl_ooc_mode,
                        nullptr,
                        1.0,
                        error,
                        policy_.mkl_ram_budget_mb)) {
                    mkl_factor_valid_ = false;
                    return false;
                }
            }
            if (!mkl_solver_->solve_csr(rhs_tot.GetData(), sol_tot.GetData(), error)) {
                return false;
            }
            out_diag.linear_iterations = 1;
            const double b_nrm = rhs_tot.Norml2();
            if (b_nrm > 0.0) {
                mfem::Vector r_vec(n_tot), dx_vec(n_tot);
                for (int ref = 0; ref < 2; ++ref) {
                    saddle_mat.Mult(sol_tot, r_vec);
                    r_vec.Neg();
                    r_vec += rhs_tot;
                    if (r_vec.Norml2() <= 1e-13 * b_nrm) {
                        break;
                    }
                    if (!mkl_solver_->solve_csr(r_vec.GetData(), dx_vec.GetData(), error)) {
                        return false;
                    }
                    sol_tot += dx_vec;
                    out_diag.linear_iterations += 1;
                }
            }
            resolved_solver_label_ = mkl_solver_->resolved_linear_solver_label();
            return true;
        }
        if (is_mumps) {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
            if (!mumps_solver_) {
                mumps_solver_ = std::make_unique<MpiMumpsElasticSolver>();
            }
            if (!already_factorized) {
                MPI_Comm comm = select_mumps_comm_for_size(n_tot);
                MumpsElasticConfig mcfg{};
                mcfg.symmetry = MumpsSymmetryKind::SymmetricIndefinite;
                mcfg.use_blr = policy_.mumps_use_blr;
                mcfg.blr_tol = policy_.mumps_blr_tol;
                mcfg.workspace_relaxation_pct = 40;
                mcfg.max_refinement_steps = 2;
                mcfg.rel_tol = std::max(policy_.rtol * 10.0, 1e-10);
                if (!mumps_solver_->factorize_sparse_matrix(comm, saddle_mat, mcfg, error)) {
                    mumps_factor_valid_ = false;
                    return false;
                }
            }
            MumpsSolveDiagnostics mdiag{};
            if (!mumps_solver_->solve_replicated_vector(saddle_mat, rhs_tot, sol_tot, mdiag, error)) {
                return false;
            }
            out_diag.linear_iterations = std::max(1, mdiag.refinement_steps + 1);
            resolved_solver_label_ = mumps_solver_->resolved_linear_solver_label();
            return true;
#else
            error = "MpiMumpsDirect requested without MUMPS/MPI support";
            return false;
#endif
        }
        if (n_tot > 3200) {
            error =
                "piezo_requires_symmetric_indefinite_direct_solver: dense fallback exceeds "
                "size limit without MKL PARDISO or MUMPS";
            return false;
        }
        std::vector<int> all_dofs(static_cast<size_t>(n_tot));
        for (int i = 0; i < n_tot; ++i) {
            all_dofs[static_cast<size_t>(i)] = i;
        }
        std::vector<double> dense_a;
        extract_component_dense_matrix(saddle_mat, all_dofs, dense_a);
        std::vector<double> b_vec(static_cast<size_t>(n_tot));
        for (int i = 0; i < n_tot; ++i) {
            b_vec[static_cast<size_t>(i)] = rhs_tot(i);
        }
        std::vector<double> x_vec;
        if (!solve_dense_symmetric_system(n_tot, std::move(dense_a), b_vec, false, x_vec, error)) {
            return false;
        }
        for (int i = 0; i < n_tot; ++i) {
            sol_tot(i) = x_vec[static_cast<size_t>(i)];
        }
        out_diag.linear_iterations = 1;
        resolved_solver_label_ = policy_.label;
        return true;
    };

    mfem::Vector sol_tot(n_tot);
    sol_tot = 0.0;
    NodalRotationConstraintPlan active_plan;
    double active_s_phi = s_phi;

    const bool can_reuse_factor =
        (is_mkl || is_mumps) && k_rot_opt == nullptr && cached_a_elim_ &&
        cached_a_elim_->Height() == n_tot &&
        ((is_mkl && mkl_factor_valid_ && mkl_solver_ && mkl_solver_->is_factorized()) ||
         (is_mumps && mumps_factor_valid_ && mumps_solver_ && mumps_solver_->is_factorized()));

    if (can_reuse_factor) {
        active_plan = cached_solve_plan_;
        active_s_phi = cached_s_phi_;
        mfem::Vector f_rot_frame;
        const mfem::Vector *f_solve_ptr = &f_total;
        if (!active_plan.node_rotations.empty()) {
            rotate_vector_lab_to_local(active_plan.node_rotations, f_total, f_rot_frame);
            f_solve_ptr = &f_rot_frame;
        }
        const mfem::SparseMatrix &kpu_active =
            (cached_k_phi_u_rot_ != nullptr) ? *cached_k_phi_u_rot_ : k_phi_u;
        mfem::Vector kup_phi_dir(n_u);
        kpu_active.MultTranspose(phi_dir, kup_phi_dir);

        mfem::Vector rhs_tot(n_tot);
        rhs_tot = 0.0;
        for (int i = 0; i < n_u; ++i) {
            rhs_tot(i) = (*f_solve_ptr)(i) - kup_phi_dir(i);
            if (cached_au_ess_.Size() == n_u) {
                rhs_tot(i) -= cached_au_ess_(i);
            }
        }
        for (size_t k = 0; k < active_plan.rotated_ess_dofs.size(); ++k) {
            const int d = active_plan.rotated_ess_dofs[k];
            if (d >= 0 && d < n_u) {
                rhs_tot(d) = cached_diag_scale_ * active_plan.rotated_ess_vals[k];
            }
        }
        for (int a = 0; a < n_phi; ++a) {
            if (phi_ess_mask[static_cast<size_t>(a)] != 0u) {
                rhs_tot(n_u + a) = -cached_diag_scale_ * (phi_dir(a) / active_s_phi);
            } else {
                const double lift_u = (cached_bu_ess_.Size() == n_phi) ? cached_bu_ess_(a) : 0.0;
                rhs_tot(n_u + a) = active_s_phi * (q_phi_static(a) - lift_u + kpp_phi_dir(a));
            }
        }
        if (rhs_tot.Norml2() > 0.0) {
            if (!solve_cached_or_fresh(*cached_a_elim_, rhs_tot, sol_tot, true)) {
                return false;
            }
        }
    } else {
        NodalRotationConstraintPlan solve_plan = roller_plan;
        std::unordered_map<int, double> solve_ess_map;
        for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
            solve_ess_map[solve_plan.rotated_ess_dofs[k]] = solve_plan.rotated_ess_vals[k];
        }
        bool has_partial_rbm = false;
        for (const auto &comp : mesh_space_->components) {
            const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
            if (d_null == 6 && comp.isostatic_pin.valid) {
                const auto &pin = comp.isostatic_pin;
                for (int p = 0; p < 3; ++p) {
                    solve_plan.node_rotations[pin.node_ids[static_cast<size_t>(p)]] = pin.q_s;
                }
                const int p0 = 3 * pin.node_ids[0];
                const int p1 = 3 * pin.node_ids[1];
                const int p2 = 3 * pin.node_ids[2];
                solve_ess_map[p0 + 0] = 0.0;
                solve_ess_map[p0 + 1] = 0.0;
                solve_ess_map[p0 + 2] = 0.0;
                solve_ess_map[p1 + 1] = 0.0;
                solve_ess_map[p1 + 2] = 0.0;
                solve_ess_map[p2 + 2] = 0.0;
            } else if (d_null > 0) {
                has_partial_rbm = true;
            }
        }
        if (has_partial_rbm) {
            std::vector<uint8_t> cur_ess_mask(static_cast<size_t>(n_u), 0u);
            for (const auto &kv : solve_ess_map) {
                if (kv.first >= 0 && kv.first < n_u) {
                    cur_ess_mask[static_cast<size_t>(kv.first)] = 1u;
                }
            }
            for (const auto &comp : mesh_space_->components) {
                const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
                if (d_null == 0 || (d_null == 6 && comp.isostatic_pin.valid)) {
                    continue;
                }
                std::vector<std::vector<double>> rbm_rot(static_cast<size_t>(d_null));
                for (int m = 0; m < d_null; ++m) {
                    if (!solve_plan.node_rotations.empty()) {
                        mfem::Vector rv(
                            const_cast<double *>(comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)].data()),
                            n_u);
                        mfem::Vector rv_rot(n_u);
                        rotate_vector_lab_to_local(solve_plan.node_rotations, rv, rv_rot);
                        rbm_rot[static_cast<size_t>(m)].assign(
                            rv_rot.GetData(), rv_rot.GetData() + n_u);
                    } else {
                        rbm_rot[static_cast<size_t>(m)] = comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)];
                    }
                }
                std::vector<int> pin_dofs;
                if (!select_pivoted_rbm_pin_dofs(
                        n_u, comp.vector_dof_indices, rbm_rot, cur_ess_mask, pin_dofs, error)) {
                    return false;
                }
                for (int pd : pin_dofs) {
                    solve_ess_map[pd] = 0.0;
                    cur_ess_mask[static_cast<size_t>(pd)] = 1u;
                }
            }
        }

        solve_plan.rotated_ess_dofs.clear();
        solve_plan.rotated_ess_vals.clear();
        {
            std::vector<std::pair<int, double>> sorted_ess(solve_ess_map.begin(), solve_ess_map.end());
            std::sort(sorted_ess.begin(), sorted_ess.end(),
                [](const auto &a, const auto &b) { return a.first < b.first; });
            for (const auto &kv : sorted_ess) {
                solve_plan.rotated_ess_dofs.push_back(kv.first);
                solve_plan.rotated_ess_vals.push_back(kv.second);
            }
        }
        active_plan = solve_plan;

        mfem::SparseMatrix k_rot_frame;
        std::unique_ptr<mfem::SparseMatrix> kpu_rot_owned;
        const mfem::SparseMatrix *k_solve_ptr = k_stat;
        const mfem::SparseMatrix *kpu_solve_ptr = &k_phi_u;
        mfem::Vector f_rot_frame;
        const mfem::Vector *f_solve_ptr = &f_total;
        if (!solve_plan.node_rotations.empty()) {
            apply_nodal_rotations_to_sparse_matrix(*k_stat, solve_plan.node_rotations, k_rot_frame);
            kpu_rot_owned = std::make_unique<mfem::SparseMatrix>();
            apply_nodal_rotations_to_b_matrix(k_phi_u, solve_plan.node_rotations, *kpu_rot_owned);
            rotate_vector_lab_to_local(solve_plan.node_rotations, f_total, f_rot_frame);
            k_solve_ptr = &k_rot_frame;
            kpu_solve_ptr = kpu_rot_owned.get();
            f_solve_ptr = &f_rot_frame;
        }

        std::vector<uint8_t> solve_ess_mask(static_cast<size_t>(n_u), 0u);
        mfem::Vector u_ess(n_u);
        u_ess = 0.0;
        for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
            const int d = solve_plan.rotated_ess_dofs[k];
            if (d >= 0 && d < n_u) {
                solve_ess_mask[static_cast<size_t>(d)] = 1u;
                u_ess(d) = solve_plan.rotated_ess_vals[k];
            }
        }

        double diag_scale = 0.0;
        for (int i = 0; i < n_u; ++i) {
            diag_scale = std::max(
                diag_scale,
                std::abs(static_cast<const mfem::SparseMatrix &>(*k_solve_ptr)(i, i)));
        }
        if (!(diag_scale > 0.0)) {
            diag_scale = 1.0;
        }

        mfem::Vector au_ess(n_u), kpu_u_ess(n_phi), kup_phi_dir(n_u);
        au_ess = 0.0;
        kpu_u_ess = 0.0;
        if (!solve_plan.rotated_ess_dofs.empty()) {
            k_solve_ptr->Mult(u_ess, au_ess);
            kpu_solve_ptr->Mult(u_ess, kpu_u_ess);
        }
        kpu_solve_ptr->MultTranspose(phi_dir, kup_phi_dir);

        mfem::Vector rhs_tot(n_tot);
        rhs_tot = 0.0;
        for (int i = 0; i < n_u; ++i) {
            rhs_tot(i) = (*f_solve_ptr)(i) - au_ess(i) - kup_phi_dir(i);
        }
        for (size_t k = 0; k < solve_plan.rotated_ess_dofs.size(); ++k) {
            const int d = solve_plan.rotated_ess_dofs[k];
            if (d >= 0 && d < n_u) {
                rhs_tot(d) = diag_scale * solve_plan.rotated_ess_vals[k];
            }
        }
        for (int a = 0; a < n_phi; ++a) {
            if (phi_ess_mask[static_cast<size_t>(a)] != 0u) {
                rhs_tot(n_u + a) = -diag_scale * (phi_dir(a) / active_s_phi);
            } else {
                rhs_tot(n_u + a) = active_s_phi * (q_phi_static(a) - kpu_u_ess(a) + kpp_phi_dir(a));
            }
        }

        // Assemble congruently-scaled symmetric indefinite piezoelectric saddle-point matrix:
        //   [ K_uu_elim      ,  s_phi * K_u_phi_free   ] [ u         ]   [ f_u - lift_u ]
        //   [ s_phi * K_phi_u, -s_phi^2 * K_phi_phi    ] [ phi_tilde ] = [ s_phi * (q_phi - lift_phi) ]
        auto saddle = std::make_unique<mfem::SparseMatrix>(n_tot, n_tot);
        {
            const int *Ik = k_solve_ptr->GetI();
            const int *Jk = k_solve_ptr->GetJ();
            const double *Dk = k_solve_ptr->GetData();
            for (int i = 0; i < n_u; ++i) {
                if (solve_ess_mask[static_cast<size_t>(i)] != 0u) {
                    saddle->Add(i, i, diag_scale);
                    continue;
                }
                for (int k = Ik[i]; k < Ik[i + 1]; ++k) {
                    const int j = Jk[k];
                    if (j < 0 || j >= n_u || solve_ess_mask[static_cast<size_t>(j)] != 0u) {
                        continue;
                    }
                    if (Dk[k] != 0.0) {
                        saddle->Add(i, j, Dk[k]);
                    }
                }
            }
            const int *Ib = kpu_solve_ptr->GetI();
            const int *Jb = kpu_solve_ptr->GetJ();
            const double *Db = kpu_solve_ptr->GetData();
            for (int a = 0; a < n_phi; ++a) {
                if (phi_ess_mask[static_cast<size_t>(a)] != 0u) {
                    continue;
                }
                for (int k = Ib[a]; k < Ib[a + 1]; ++k) {
                    const int j = Jb[k];
                    if (j < 0 || j >= n_u || solve_ess_mask[static_cast<size_t>(j)] != 0u) {
                        continue;
                    }
                    const double v = active_s_phi * Db[k];
                    if (v != 0.0) {
                        saddle->Add(n_u + a, j, v);
                        saddle->Add(j, n_u + a, v);
                    }
                }
            }
            const double neg_s2 = -(active_s_phi * active_s_phi);
            const int *Ip = k_phi_phi.GetI();
            const int *Jp = k_phi_phi.GetJ();
            const double *Dp = k_phi_phi.GetData();
            for (int a = 0; a < n_phi; ++a) {
                if (phi_ess_mask[static_cast<size_t>(a)] != 0u) {
                    saddle->Add(n_u + a, n_u + a, -diag_scale);
                    continue;
                }
                for (int k = Ip[a]; k < Ip[a + 1]; ++k) {
                    const int b = Jp[k];
                    if (b < 0 || b >= n_phi || phi_ess_mask[static_cast<size_t>(b)] != 0u) {
                        continue;
                    }
                    const double v = neg_s2 * Dp[k];
                    if (v != 0.0) {
                        saddle->Add(n_u + a, n_u + b, v);
                    }
                }
            }
        }
        saddle->Finalize();

        if (rhs_tot.Norml2() > 0.0) {
            if (!solve_cached_or_fresh(*saddle, rhs_tot, sol_tot, false)) {
                return false;
            }
            if (k_rot_opt == nullptr && (is_mkl || is_mumps)) {
                cached_a_elim_ = std::move(saddle);
                cached_k_phi_u_rot_ = std::move(kpu_rot_owned);
                cached_solve_plan_ = solve_plan;
                cached_au_ess_ = au_ess;
                cached_bu_ess_ = kpu_u_ess;
                cached_diag_scale_ = diag_scale;
                cached_s_phi_ = active_s_phi;
                if (is_mkl) {
                    mkl_factor_valid_ = true;
                }
                if (is_mumps) {
                    mumps_factor_valid_ = true;
                }
            } else {
                mkl_factor_valid_ = false;
                mumps_factor_valid_ = false;
            }
        }
    }

    // Unpack displacement (local -> lab) and physical electric potential phi_e = s_phi * phi_tilde.
    mfem::Vector u_rot_frame(n_u);
    for (int i = 0; i < n_u; ++i) {
        u_rot_frame(i) = sol_tot(i);
    }
    for (int a = 0; a < n_phi; ++a) {
        out_phi_cond(a) = (phi_ess_mask[static_cast<size_t>(a)] != 0u)
            ? phi_dir(a)
            : (active_s_phi * sol_tot(n_u + a));
    }
    if (!active_plan.node_rotations.empty()) {
        rotate_vector_local_to_lab(active_plan.node_rotations, u_rot_frame, out_u_mech);
    } else {
        out_u_mech = u_rot_frame;
    }

    // Exact 2-pass M_s-orthogonal RBM post-projection on displacement block (K_phi_u * R == 0).
    out_diag.max_rbm_orthogonality = project_rbm_m_orthogonal(out_u_mech);

    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n_u) {
            out_u_mech(d) = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
        }
    }
    if (!roller_plan.node_roller_normals.empty()) {
        project_vector_oblique_rollers(roller_plan, out_u_mech);
    }

    // Certify BOTH momentum residual r_u = (K + K_rot) u + K_u_phi phi - f_total on free u DOFs
    // AND unpreconditioned Gauss residual r_phi = K_phi_u u + q_gauss - K_phi_phi phi on free+floating DOFs!
    mfem::Vector ku(n_u), kup_phi(n_u), raw_res_u(n_u);
    k_stat->Mult(out_u_mech, ku);
    k_u_phi.Mult(out_phi_cond, kup_phi);
    for (int i = 0; i < n_u; ++i) {
        raw_res_u(i) = ku(i) + kup_phi(i) - f_total(i);
    }

    std::vector<uint8_t> r_ess_mask(static_cast<size_t>(n_u), 0u);
    for (int d : roller_plan.rotated_ess_dofs) {
        if (d >= 0 && d < n_u) {
            r_ess_mask[static_cast<size_t>(d)] = 1u;
        }
    }
    double u_num2 = 0.0, u_den2 = 0.0;
    if (roller_plan.node_rotations.empty()) {
        for (int i = 0; i < n_u; ++i) {
            if (r_ess_mask[static_cast<size_t>(i)] != 0u) continue;
            u_num2 += raw_res_u(i) * raw_res_u(i);
            u_den2 += f_total(i) * f_total(i);
        }
    } else {
        mfem::Vector rot_res, rot_f;
        rotate_vector_lab_to_local(roller_plan.node_rotations, raw_res_u, rot_res);
        rotate_vector_lab_to_local(roller_plan.node_rotations, f_total, rot_f);
        for (int i = 0; i < n_u; ++i) {
            if (r_ess_mask[static_cast<size_t>(i)] != 0u) continue;
            u_num2 += rot_res(i) * rot_res(i);
            u_den2 += rot_f(i) * rot_f(i);
        }
    }
    double kup_free_nrm2 = 0.0, ku_free_nrm2 = 0.0;
    for (int i = 0; i < n_u; ++i) {
        if (ess_mask[static_cast<size_t>(i)] == 0u) {
            kup_free_nrm2 += kup_phi(i) * kup_phi(i);
            ku_free_nrm2 += ku(i) * ku(i);
        }
    }
    const double u_scale = std::max({
        std::sqrt(u_den2),
        std::sqrt(ku_free_nrm2),
        std::sqrt(kup_free_nrm2),
        kup_phi.Norml2(),
    });
    const double rel_res_u = std::sqrt(u_num2) / (u_scale + 1e-30);

    const double e_el = ops_->compute_elastic_energy(out_u_mech);
    const PiezoTelemetrySnapshot pt = piezo_ops_->evaluate_telemetry(out_u_mech, out_phi_cond, e_el);
    const double rel_res_phi = pt.gauss_residual_norm;

    out_diag.relative_residual = std::max(rel_res_u, rel_res_phi);
    out_diag.gauss_residual_norm = rel_res_phi;
    out_diag.e_el_j = e_el;
    out_diag.e_elec_j = pt.e_elec_j;
    out_diag.h_piezo_j = pt.h_piezo_j;
    out_diag.max_abs_phi_e_v = pt.max_abs_phi_e_v;

    const double cert_tol = std::max(policy_.rtol * 100.0, 1e-9);
    if (!std::isfinite(rel_res_u) || !std::isfinite(rel_res_phi) ||
        rel_res_u > cert_tol || rel_res_phi > cert_tol) {
        error =
            "quasistatic piezoelectric saddle-point solve failed residual certification: rel_u=" +
            std::to_string(rel_res_u) + ", rel_gauss=" + std::to_string(rel_res_phi);
        return false;
    }
    out_diag.resolved_linear_solver = resolved_solver_label_;
    out_diag.converged = true;
    return true;
}

double QuasistaticMechanicsSolver::compute_primal_dual_energy_increment(
    const mfem::Vector &u0,
    const mfem::Vector &f0,
    const mfem::Vector &u1,
    const mfem::Vector &f1,
    const mfem::SparseMatrix *k_rot_opt,
    double delta_e_mel0_j,
    const mfem::Vector *k_rot0_u0_opt,
    const mfem::Vector *k_rot1_u1_opt,
    const mfem::Vector *p0_opt,
    const mfem::Vector *p1_opt,
    const mfem::Vector *phi0_opt,
    const mfem::Vector *phi1_opt) const
{
    if (!ops_) {
        return 0.0;
    }
    if (ops_->has_any_green_lagrange()) {
        const double e1 = ops_->compute_elastic_energy(u1) - (f1 * u1);
        const double e0 = ops_->compute_elastic_energy(u0) - (f0 * u0);
        return (e1 - e0) + delta_e_mel0_j;
    }
    const int n = ops_->n_vdofs();
    mfem::Vector ku0(n), ku1(n);
    ops_->stiffness_matrix().Mult(u0, ku0);
    ops_->stiffness_matrix().Mult(u1, ku1);

    mfem::Vector kr0_u0(n), kr1_u1(n);
    bool has_varying_krot = false;
    if (k_rot0_u0_opt != nullptr && k_rot1_u1_opt != nullptr &&
        k_rot0_u0_opt->Size() == n && k_rot1_u1_opt->Size() == n) {
        kr0_u0 = *k_rot0_u0_opt;
        kr1_u1 = *k_rot1_u1_opt;
        ku0 += kr0_u0;
        ku1 += kr1_u1;
        has_varying_krot = true;
    } else if (k_rot_opt != nullptr) {
        k_rot_opt->Mult(u0, kr0_u0);
        k_rot_opt->Mult(u1, kr1_u1);
        ku0 += kr0_u0;
        ku1 += kr1_u1;
    }

    double p_corr = 0.0;
    if (ops_->use_taylor_hood() && ops_->b_pu_matrix() && ops_->c_pp_matrix() &&
        p0_opt != nullptr && p1_opt != nullptr &&
        p0_opt->Size() == ops_->n_p_dofs() && p1_opt->Size() == ops_->n_p_dofs()) {
        mfem::Vector btp0(n), btp1(n);
        ops_->b_pu_matrix()->MultTranspose(*p0_opt, btp0);
        ops_->b_pu_matrix()->MultTranspose(*p1_opt, btp1);
        ku0 += btp0;
        ku1 += btp1;
        const int np = ops_->n_p_dofs();
        mfem::Vector bu0(np), bu1(np), cp0(np), cp1(np);
        ops_->b_pu_matrix()->Mult(u0, bu0);
        ops_->b_pu_matrix()->Mult(u1, bu1);
        ops_->c_pp_matrix()->Mult(*p0_opt, cp0);
        ops_->c_pp_matrix()->Mult(*p1_opt, cp1);
        for (int a = 0; a < np; ++a) {
            const double rp0 = bu0(a) - cp0(a);
            const double rp1 = bu1(a) - cp1(a);
            p_corr += ((*p1_opt)(a) + (*p0_opt)(a)) * (rp1 - rp0);
        }
    }

    double phi_corr = 0.0;
    if (piezo_ops_ != nullptr && piezo_ops_->active() &&
        phi0_opt != nullptr && phi1_opt != nullptr &&
        phi0_opt->Size() == piezo_ops_->num_condensed_dofs() &&
        phi1_opt->Size() == piezo_ops_->num_condensed_dofs()) {
        mfem::Vector kup0(n), kup1(n);
        piezo_ops_->k_u_phi().Mult(*phi0_opt, kup0);
        piezo_ops_->k_u_phi().Mult(*phi1_opt, kup1);
        ku0 += kup0;
        ku1 += kup1;
        const int nphi = piezo_ops_->num_condensed_dofs();
        mfem::Vector kpu0(nphi), kpu1(nphi), kpp0(nphi), kpp1(nphi);
        piezo_ops_->k_phi_u().Mult(u0, kpu0);
        piezo_ops_->k_phi_u().Mult(u1, kpu1);
        piezo_ops_->k_phi_phi().Mult(*phi0_opt, kpp0);
        piezo_ops_->k_phi_phi().Mult(*phi1_opt, kpp1);
        const mfem::Vector &q_rhs = piezo_ops_->q_gauss_rhs();
        for (int a = 0; a < nphi; ++a) {
            const double r0 = kpu0(a) - kpp0(a) + q_rhs(a);
            const double r1 = kpu1(a) - kpp1(a) + q_rhs(a);
            phi_corr += (r1 + r0) * ((*phi1_opt)(a) - (*phi0_opt)(a));
        }
    }

    // Exact cancellation-free identity over ALL DOFs i in [0, n):
    //   E(u1,p1,m1) - E(u0,p0,m0) = -0.5*(f1 - f0)^T(u1 + u0) + 0.5*(r1 + r0)^T(u1 - u0)
    //                               - 0.5*(p1 + p0)^T(r_p1 - r_p0)
    //                               + 0.5*(u0^T(kr1_u1 - kr0_u0) - (u1 - u0)^T kr0_u0) + delta_e_mel0_j.
    double term1 = 0.0;
    double term2 = 0.0;
    double term3 = 0.0;
    for (int i = 0; i < n; ++i) {
        const double r0 = ku0(i) - f0(i);
        const double r1 = ku1(i) - f1(i);
        const double du = u1(i) - u0(i);
        term1 += (f1(i) - f0(i)) * (u1(i) + u0(i));
        term2 += (r1 + r0) * du;
        if (has_varying_krot) {
            term3 += u0(i) * (kr1_u1(i) - kr0_u0(i)) - du * kr0_u0(i);
        }
    }
    return -0.5 * term1 + 0.5 * term2 - 0.5 * p_corr + 0.5 * phi_corr + 0.5 * term3 + delta_e_mel0_j;
}

} // namespace fullmag::fem

#endif // FULLMAG_HAS_MFEM_STACK
