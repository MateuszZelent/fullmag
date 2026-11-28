/*
 * FEM CPU quasistatic mechanics solver implementation.
 */

#include "cpu/mfem/mechanics/quasistatic_mechanics.hpp"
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

// Compute residual norm ||A x - b||_2 / (||b||_2 + eps) on free DOFs.
double compute_free_relative_residual(
    const mfem::SparseMatrix &a_mat,
    const mfem::Vector &x,
    const mfem::Vector &b,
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
        den2 += b(i) * b(i);
    }
    return std::sqrt(num2) / (std::sqrt(den2) + 1e-30);
}

// Apply 3x3 orthogonal rotation Q^T A Q and Q^T b at a single node's 3 contiguous DOFs (d0, d1, d2)
// inside a component's dense matrix (and inverse Q x after solve).
void rotate_dense_node_block(
    int nc,
    std::vector<double> &a,
    std::vector<double> &b,
    const std::array<int, 3> &local_dofs,
    const Mat3 &q)
{
    // Left multiply rows (d0, d1, d2) by Q^T: row_new[r] = sum_k Q[k][r] * row_old[k]
    for (int col = 0; col < nc; ++col) {
        const double v[3] = {
            a[static_cast<size_t>(local_dofs[0]) * static_cast<size_t>(nc) + static_cast<size_t>(col)],
            a[static_cast<size_t>(local_dofs[1]) * static_cast<size_t>(nc) + static_cast<size_t>(col)],
            a[static_cast<size_t>(local_dofs[2]) * static_cast<size_t>(nc) + static_cast<size_t>(col)],
        };
        for (int r = 0; r < 3; ++r) {
            a[static_cast<size_t>(local_dofs[static_cast<size_t>(r)]) * static_cast<size_t>(nc) +
              static_cast<size_t>(col)] =
                q[0][r] * v[0] + q[1][r] * v[1] + q[2][r] * v[2];
        }
    }
    // Right multiply cols (d0, d1, d2) by Q: col_new[c] = sum_k col_old[k] * Q[k][c]
    for (int row = 0; row < nc; ++row) {
        const size_t base = static_cast<size_t>(row) * static_cast<size_t>(nc);
        const double v[3] = {
            a[base + static_cast<size_t>(local_dofs[0])],
            a[base + static_cast<size_t>(local_dofs[1])],
            a[base + static_cast<size_t>(local_dofs[2])],
        };
        for (int c = 0; c < 3; ++c) {
            a[base + static_cast<size_t>(local_dofs[static_cast<size_t>(c)])] =
                v[0] * q[0][c] + v[1] * q[1][c] + v[2] * q[2][c];
        }
    }
    // Transform RHS b <- Q^T b
    const double bv[3] = {
        b[static_cast<size_t>(local_dofs[0])],
        b[static_cast<size_t>(local_dofs[1])],
        b[static_cast<size_t>(local_dofs[2])],
    };
    for (int r = 0; r < 3; ++r) {
        b[static_cast<size_t>(local_dofs[static_cast<size_t>(r)])] =
            q[0][r] * bv[0] + q[1][r] * bv[1] + q[2][r] * bv[2];
    }
}

void unrotate_node_vector(
    std::vector<double> &x,
    const std::array<int, 3> &local_dofs,
    const Mat3 &q)
{
    const double xv[3] = {
        x[static_cast<size_t>(local_dofs[0])],
        x[static_cast<size_t>(local_dofs[1])],
        x[static_cast<size_t>(local_dofs[2])],
    };
    for (int r = 0; r < 3; ++r) {
        x[static_cast<size_t>(local_dofs[static_cast<size_t>(r)])] =
            q[r][0] * xv[0] + q[r][1] * xv[1] + q[r][2] * xv[2];
    }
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

    // Optional ParMesh/ParFiniteElementSpace on MPI_COMM_SELF for true SetElasticityOptions!
    std::unique_ptr<mfem::ParMesh> par_mesh;
    std::unique_ptr<mfem::ParFiniteElementSpace> par_fespace;
    if (policy.use_amg_elasticity_options && u_fespace_for_amg != nullptr &&
        u_fespace_for_amg->GetVSize() == n) {
        par_mesh = std::make_unique<mfem::ParMesh>(comm, *u_fespace_for_amg->GetMesh());
        par_fespace = std::make_unique<mfem::ParFiniteElementSpace>(
            par_mesh.get(),
            u_fespace_for_amg->FEColl(),
            3,
            mfem::Ordering::byVDIM);
        amg->SetElasticityOptions(par_fespace.get());
    } else if (n % 3 == 0) {
        amg->SetSystemsOptions(3, false);
    }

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

} // namespace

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
    error.clear();
    out_rel_residual = 0.0;
    out_iterations = 0;

    const int n = a_mat.Height();
    if (n <= 0 || a_mat.Width() != n || rhs.Size() != n) {
        error = "solve_cpu_spd_linear_system: matrix/vector dimension mismatch";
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
        mfem::Array<int> ess_arr;
        ess_arr.Reserve(static_cast<int>(ess_dofs.size()));
        for (int d : ess_dofs) {
            if (d >= 0 && d < n) {
                ess_arr.Append(d);
            }
        }
        // Eliminate rows & columns symmetrically with well-scaled diagonal diag_scale.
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
    if (policy.resolved_kind == FemMechanicalCpuSolverKind::SparseDirectCpuFallback && n <= 2400) {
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
        if (!solve_dense_symmetric_system(n, std::move(dense_a), b_vec, true, x_vec, error)) {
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
    out_rel_residual = compute_free_relative_residual(a_mat, out_x, rhs, ess_mask);
    const double cert_tol = std::max(policy.rtol * 100.0, 1e-9);
    bool backward_ok = false;
    if (out_rel_residual > cert_tol && std::isfinite(out_rel_residual) && out_rel_residual <= 1e-5) {
        // Check Higham backward stability: ||r_free||_2 / (||A||_inf * ||x||_2 + ||b_free||_2) <= 1e-13.
        // Needed for high-aspect-ratio thin cantilevers (kappa ~ 10^8) where ||A||*||x|| >> ||b||.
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

bool QuasistaticMechanicsSolver::initialize(
    MechanicalSubMeshSpace &mesh_space,
    FemElasticOperators &ops,
    const MechanicalConstraintSet &constraints,
    const FemMechanicalSolverPolicy &policy,
    std::string &error)
{
    error.clear();
    mesh_space_ = &mesh_space;
    ops_ = &ops;
    constraints_ = constraints;
    policy_ = policy;
    rbms_initialized_ = false;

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
    std::string &error)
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

    if (!solve_for_load(out_f_total, ops_->k_rot_matrix(), out_u_mech, out_diag, error)) {
        return false;
    }
    out_diag.e_el_j = ops_->compute_elastic_energy(out_u_mech);
    return true;
}

bool QuasistaticMechanicsSolver::solve_for_load(
    const mfem::Vector &f_total,
    const mfem::SparseMatrix *k_rot_opt,
    mfem::Vector &out_u_mech,
    QuasistaticSolveDiagnostics &out_diag,
    std::string &error)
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

    // Fast path: if all components are constrained (total_rbms == 0) and no general oblique rollers,
    // solve the single global SPD system directly using HyprePCG+BoomerAMG or direct solver!
    if (total_rbms == 0 && constraints_.general_roller_constraints.empty()) {
        if (!solve_cpu_spd_linear_system(
                *k_stat,
                f_total,
                constraints_.essential_dofs,
                constraints_.essential_values,
                policy_,
                &ops_->u_fespace(),
                out_u_mech,
                out_diag.relative_residual,
                out_diag.linear_iterations,
                error)) {
            return false;
        }
        out_diag.max_rbm_orthogonality = 0.0;
        out_diag.converged = true;
        return true;
    }

    // 2. Per-component solve (handles arbitrary combinations of clamped, free d=6 with 3-2-1 Q_s pin,
    //    RollerSymmetry d=3, easy-axis K_rot d=4, and disconnected multi-body assemblies!).
    const mfem::SparseMatrix &m_mat = ops_->mass_matrix();
    double max_rel_res = 0.0;
    int total_iters = 0;

    for (const auto &comp : mesh_space_->components) {
        const int nc = static_cast<int>(comp.vector_dof_indices.size());
        if (nc == 0) {
            continue;
        }
        const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());

        std::unordered_map<int, int> g2l;
        g2l.reserve(comp.vector_dof_indices.size() * 2u);
        for (int li = 0; li < nc; ++li) {
            g2l[comp.vector_dof_indices[static_cast<size_t>(li)]] = li;
        }

        // Gather component RHS and local essential DOFs.
        std::vector<double> f_loc(static_cast<size_t>(nc), 0.0);
        std::vector<int> ess_loc_dofs;
        std::vector<double> ess_loc_vals;
        std::vector<uint8_t> ess_loc_mask(static_cast<size_t>(nc), 0u);
        for (int li = 0; li < nc; ++li) {
            const int gd = comp.vector_dof_indices[static_cast<size_t>(li)];
            f_loc[static_cast<size_t>(li)] = f_total(gd);
            if (ess_mask[static_cast<size_t>(gd)] != 0u) {
                ess_loc_mask[static_cast<size_t>(li)] = 1u;
                ess_loc_dofs.push_back(li);
                ess_loc_vals.push_back(ess_val_map[gd]);
            }
        }

        // Extract component stiffness K_cc.
        std::vector<double> k_loc;
        extract_component_dense_matrix(*k_stat, comp.vector_dof_indices, k_loc);

        // Apply essential Dirichlet DOFs symmetrically.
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

        std::vector<double> u_loc(static_cast<size_t>(nc), 0.0);

        if (d_null == 6 && comp.isostatic_pin.valid) {
            // Exact 3-2-1 Q_s-rotated isostatic pin solve (transforms the 3 pinned nodes into Q_s frame,
            // pins 6 DOFs -> strictly SPD system, solves, transforms back!).
            std::array<std::array<int, 3>, 3> pin_local_dofs{};
            for (int p = 0; p < 3; ++p) {
                const int snode = comp.isostatic_pin.node_ids[static_cast<size_t>(p)];
                for (int c = 0; c < 3; ++c) {
                    const int gd = ops_->u_fespace().DofToVDof(snode, c);
                    pin_local_dofs[static_cast<size_t>(p)][static_cast<size_t>(c)] = g2l.at(gd);
                }
                rotate_dense_node_block(nc, k_loc, f_loc, pin_local_dofs[static_cast<size_t>(p)], comp.isostatic_pin.q_s);
            }
            const std::array<int, 6> pin_idx = {
                pin_local_dofs[0][0], pin_local_dofs[0][1], pin_local_dofs[0][2],
                pin_local_dofs[1][1], pin_local_dofs[1][2],
                pin_local_dofs[2][2],
            };
            std::vector<uint8_t> pin_mask(static_cast<size_t>(nc), 0u);
            for (int pd : pin_idx) {
                pin_mask[static_cast<size_t>(pd)] = 1u;
            }
            for (int i = 0; i < nc; ++i) {
                for (int j = 0; j < nc; ++j) {
                    if (pin_mask[static_cast<size_t>(i)] != 0u || pin_mask[static_cast<size_t>(j)] != 0u) {
                        k_loc[static_cast<size_t>(i) * nc + j] = (i == j) ? diag_scale : 0.0;
                    }
                }
            }
            for (int pd : pin_idx) {
                f_loc[static_cast<size_t>(pd)] = 0.0;
            }

            if (!solve_dense_symmetric_system(nc, std::move(k_loc), f_loc, true, u_loc, error)) {
                return false;
            }
            for (int p = 0; p < 3; ++p) {
                unrotate_node_vector(u_loc, pin_local_dofs[static_cast<size_t>(p)], comp.isostatic_pin.q_s);
            }
            total_iters += 1;
        } else if (d_null > 0) {
            // Exact zero-penalty M-orthogonal augmentation for 1 <= d_null < 6
            // (RollerSymmetry d=3, easy-axis K_rot d=4, or fallback):
            //   (K_cc + sigma * (M R_M)(M R_M)^T) U_c = f_c
            // Since R_M^T f_c = 0 and R_M^T M R_M = I_d, the exact solution satisfies
            // R_M^T M U_c = 0 identically AND K_cc U_c = f_c identically with strictly SPD matrix!
            mfem::Vector mr(n_vdofs);
            std::vector<std::vector<double>> mr_loc(static_cast<size_t>(d_null), std::vector<double>(static_cast<size_t>(nc), 0.0));
            double max_mr2 = 0.0;
            for (int m = 0; m < d_null; ++m) {
                mfem::Vector rv(const_cast<double *>(comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)].data()), n_vdofs);
                m_mat.Mult(rv, mr);
                double n2 = 0.0;
                for (int li = 0; li < nc; ++li) {
                    const int gd = comp.vector_dof_indices[static_cast<size_t>(li)];
                    const double val = (ess_loc_mask[static_cast<size_t>(li)] == 0u) ? mr(gd) : 0.0;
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
            if (!solve_dense_symmetric_system(nc, std::move(k_loc), f_loc, true, u_loc, error)) {
                return false;
            }
            total_iters += 1;
        } else {
            // Component has d_null == 0 (clamped): strictly SPD solve.
            if (!solve_dense_symmetric_system(nc, std::move(k_loc), f_loc, true, u_loc, error)) {
                return false;
            }
            total_iters += 1;
        }

        // Scatter component displacement to global vector.
        for (int li = 0; li < nc; ++li) {
            out_u_mech(comp.vector_dof_indices[static_cast<size_t>(li)]) = u_loc[static_cast<size_t>(li)];
        }
    }

    // 3. Exact 2-pass M_s-orthogonal post-projection on every free component.
    out_diag.max_rbm_orthogonality = project_rbm_m_orthogonal(out_u_mech);

    // 4. Re-impose exact Dirichlet values and certify true residual ||K_stat U - f_total|| / ||f_total||.
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n_vdofs) {
            out_u_mech(d) = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
        }
    }
    max_rel_res = compute_free_relative_residual(*k_stat, out_u_mech, f_total, ess_mask);
    out_diag.relative_residual = max_rel_res;
    out_diag.linear_iterations = total_iters;

    const double cert_tol = std::max(policy_.rtol * 100.0, 1e-9);
    if (!std::isfinite(max_rel_res) || max_rel_res > cert_tol) {
        error =
            "quasistatic mechanical solve failed residual certification: rel_residual=" +
            std::to_string(max_rel_res);
        return false;
    }
    out_diag.converged = true;
    return true;
}

double QuasistaticMechanicsSolver::compute_primal_dual_energy_increment(
    const mfem::Vector &u0,
    const mfem::Vector &f0,
    const mfem::Vector &u1,
    const mfem::Vector &f1,
    const mfem::SparseMatrix *k_rot_opt,
    double delta_e_mel0_j) const
{
    if (!ops_) {
        return 0.0;
    }
    const int n = ops_->n_vdofs();
    std::vector<uint8_t> ess_mask(static_cast<size_t>(n), 0u);
    for (int d : constraints_.essential_dofs) {
        if (d >= 0 && d < n) {
            ess_mask[static_cast<size_t>(d)] = 1u;
        }
    }

    mfem::Vector ku0(n), ku1(n);
    ops_->stiffness_matrix().Mult(u0, ku0);
    ops_->stiffness_matrix().Mult(u1, ku1);
    if (k_rot_opt != nullptr) {
        mfem::Vector tmp(n);
        k_rot_opt->Mult(u0, tmp);
        ku0 += tmp;
        k_rot_opt->Mult(u1, tmp);
        ku1 += tmp;
    }

    // Delta E_mech* = -0.5*(f1 - f0)^T (U1 + U0) - 0.5*(r1 + r0)^T (U1 - U0) + delta_e_mel0_j
    // where r_k = K_stat U_k - f_k on unconstrained DOFs.
    double term1 = 0.0;
    double term2 = 0.0;
    for (int i = 0; i < n; ++i) {
        if (ess_mask[static_cast<size_t>(i)] != 0u) {
            continue;
        }
        const double r0 = ku0(i) - f0(i);
        const double r1 = ku1(i) - f1(i);
        term1 += (f1(i) - f0(i)) * (u1(i) + u0(i));
        term2 += (r1 + r0) * (u1(i) - u0(i));
    }
    return -0.5 * term1 - 0.5 * term2 + delta_e_mel0_j;
}

} // namespace fullmag::fem

#endif // FULLMAG_HAS_MFEM_STACK
