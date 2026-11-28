/*
 * Distributed MPI HyprePCG + HypreBoomerAMG elastic solver implementation.
 */

#include "cpu/mfem/mechanics/hypre_elastic_amg_solver.hpp"
#include "cpu/mfem/runtime/hypre_host_policy.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <limits>
#include <memory>

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)

namespace {

double global_inner_product(
    MPI_Comm comm,
    const mfem::HypreParVector &a,
    const mfem::HypreParVector &b)
{
    const int n = a.Size();
    const double *ap = a.HostRead();
    const double *bp = b.HostRead();
    double local_dot = 0.0;
    for (int i = 0; i < n; ++i) {
        local_dot += ap[i] * bp[i];
    }
    double global_dot = 0.0;
    MPI_Allreduce(&local_dot, &global_dot, 1, MPI_DOUBLE, MPI_SUM, comm);
    return global_dot;
}

double global_l2_norm(MPI_Comm comm, const mfem::HypreParVector &a) {
    return std::sqrt(std::max(0.0, global_inner_product(comm, a, a)));
}

double compute_distributed_rel_residual(
    MPI_Comm comm,
    const mfem::HypreParMatrix &a_par,
    const mfem::HypreParVector &x_par,
    const mfem::HypreParVector &b_par)
{
    mfem::HypreParVector ax_par(b_par);
    a_par.Mult(x_par, ax_par);
    const int n = b_par.Size();
    const double *bp = b_par.HostRead();
    const double *axp = ax_par.HostRead();
    double local[2] = {0.0, 0.0};
    for (int i = 0; i < n; ++i) {
        const double ri = bp[i] - axp[i];
        local[0] += ri * ri;
        local[1] += bp[i] * bp[i];
    }
    double glob[2] = {0.0, 0.0};
    MPI_Allreduce(local, glob, 2, MPI_DOUBLE, MPI_SUM, comm);
    const double bn = std::sqrt(std::max(0.0, glob[1]));
    const double rn = std::sqrt(std::max(0.0, glob[0]));
    return (bn > 0.0) ? (rn / bn) : rn;
}

} // namespace

bool MpiHypreElasticAmgSolver::solve_spd(
    mfem::HypreParMatrix &a_par,
    const mfem::HypreParVector &b_par,
    mfem::ParFiniteElementSpace &par_fespace_mech,
    const MpiHypreElasticAmgConfig &config,
    mfem::HypreParVector &x_par,
    MpiHypreElasticAmgDiagnostics &out_diag,
    std::string &error) const
{
    error.clear();
    out_diag = {};

    ensure_mpi_initialized();
    if (!configure_hypre_host_policy(error)) {
        return false;
    }
    mfem::Hypre::Init();

    MPI_Comm comm = a_par.GetComm();
    int mpi_size = 1;
    MPI_Comm_size(comm, &mpi_size);

    out_diag.mpi_size = mpi_size;
    out_diag.global_ndofs = static_cast<int64_t>(a_par.GetGlobalNumRows());

    const double b_norm = global_l2_norm(comm, b_par);
    if (b_norm == 0.0) {
        x_par = 0.0;
        out_diag.converged = true;
        out_diag.iterations = 0;
        out_diag.rel_residual = 0.0;
        return true;
    }

    mfem::HypreBoomerAMG amg(a_par);
    amg.SetPrintLevel(0);

    bool used_elasticity = false;
    const auto hypre_pol = current_hypre_host_policy();
    const bool host_safe_for_elasticity = !hypre_pol.hypre_gpu_build || hypre_pol.memory_location_host;
    if (config.use_elasticity_options &&
        host_safe_for_elasticity &&
        par_fespace_mech.GetVDim() == 3 &&
        par_fespace_mech.GetOrdering() == mfem::Ordering::byVDIM &&
        static_cast<int64_t>(par_fespace_mech.GlobalTrueVSize()) == out_diag.global_ndofs) {
        // Baker-Kolev-Yang (2010) 6-RBM GM-2 elasticity AMG with exact transpose
        // forward/backward l1-Gauss-Seidel smoothing (13 down / 14 up) + exact
        // coarse-grid Gaussian elimination (9): mathematically guarantees a strictly
        // SPD V-cycle for HyprePCG across all MPI rank counts (np = 1, 2, 4, ...),
        // including 6-DOF-pinned free-body elasticity systems.
        amg.SetElasticityOptions(&par_fespace_mech);
        HYPRE_BoomerAMGSetCycleRelaxType(amg, 13, 1);
        HYPRE_BoomerAMGSetCycleRelaxType(amg, 14, 2);
        HYPRE_BoomerAMGSetCycleRelaxType(amg, 9, 3);
        used_elasticity = true;
    } else {
        if (out_diag.global_ndofs % 3 == 0) {
            amg.SetSystemsOptions(3, false);
        }
        amg.SetCoarsening(config.coarsen_type);
        if (config.aggressive_coarsening > 0) {
            amg.SetAggressiveCoarsening(config.aggressive_coarsening);
        }
        HYPRE_BoomerAMGSetCycleRelaxType(amg, 13, 1);
        HYPRE_BoomerAMGSetCycleRelaxType(amg, 14, 2);
        HYPRE_BoomerAMGSetCycleRelaxType(amg, 9, 3);
    }

    // Scale RHS to unit norm so HYPRE_PCG is invariant to SI physical units (nm vs m).
    mfem::HypreParVector b_scaled(b_par);
    b_scaled *= (1.0 / b_norm);

    mfem::HyprePCG pcg(comm);
    pcg.SetOperator(a_par);
    pcg.SetTol(config.rtol * 0.1);
    pcg.SetAbsTol(0.0);
    pcg.SetMaxIter(config.max_iterations);
    pcg.SetPrintLevel(0);
    pcg.SetPreconditioner(amg);

    x_par = 0.0;
    pcg.Mult(b_scaled, x_par);
    x_par *= b_norm;

    int iters = 0;
    pcg.GetNumIterations(iters);

    // Check finiteness across all ranks.
    int local_bad = 0;
    const double *xp = x_par.HostRead();
    for (int i = 0; i < x_par.Size(); ++i) {
        if (!std::isfinite(xp[i])) {
            local_bad = 1;
            break;
        }
    }
    int global_bad = 0;
    MPI_Allreduce(&local_bad, &global_bad, 1, MPI_INT, MPI_SUM, comm);
    if (global_bad > 0) {
        error = "MpiHypreElasticAmgSolver: HyprePCG + BoomerAMG produced non-finite displacement";
        return false;
    }

    const double rel_res = compute_distributed_rel_residual(comm, a_par, x_par, b_par);
    out_diag.used_elasticity_options = used_elasticity;
    out_diag.iterations = iters;
    out_diag.rel_residual = rel_res;
    out_diag.converged = std::isfinite(rel_res) && (rel_res <= std::max(config.rtol * 100.0, 1e-9));
    if (!out_diag.converged) {
        error = "MpiHypreElasticAmgSolver failed residual certification: rel_residual=" +
                std::to_string(rel_res) + ", iterations=" + std::to_string(iters);
        return false;
    }
    return true;
}

bool MpiHypreElasticAmgSolver::build_distributed_rbm_basis(
    mfem::ParFiniteElementSpace &par_fespace_mech,
    const mfem::HypreParMatrix &m_par,
    std::vector<std::unique_ptr<mfem::HypreParVector>> &out_rbms,
    std::string &error)
{
    error.clear();
    out_rbms.clear();

    if (par_fespace_mech.GetVDim() != 3 || par_fespace_mech.GetOrdering() != mfem::Ordering::byVDIM) {
        error = "MpiHypreElasticAmgSolver::build_distributed_rbm_basis requires 3D byVDIM ParFiniteElementSpace";
        return false;
    }

    MPI_Comm comm = par_fespace_mech.GetComm();
    mfem::ParMesh *pmesh = par_fespace_mech.GetParMesh();

    // Compute global vertex centroid and characteristic body radius L_char so rotational
    // RBM coordinates are O(1) dimensionless even on nanometer-scale magnets (100 nm)!
    double local_c[4] = {0.0, 0.0, 0.0, 0.0};
    for (int v = 0; v < pmesh->GetNV(); ++v) {
        const double *crd = pmesh->GetVertex(v);
        local_c[0] += crd[0];
        local_c[1] += crd[1];
        local_c[2] += crd[2];
        local_c[3] += 1.0;
    }
    double global_c[4] = {0.0, 0.0, 0.0, 0.0};
    MPI_Allreduce(local_c, global_c, 4, MPI_DOUBLE, MPI_SUM, comm);
    const double cx = (global_c[3] > 0.0) ? (global_c[0] / global_c[3]) : 0.0;
    const double cy = (global_c[3] > 0.0) ? (global_c[1] / global_c[3]) : 0.0;
    const double cz = (global_c[3] > 0.0) ? (global_c[2] / global_c[3]) : 0.0;

    double local_max_r = 0.0;
    for (int v = 0; v < pmesh->GetNV(); ++v) {
        const double *crd = pmesh->GetVertex(v);
        const double dx = crd[0] - cx;
        const double dy = crd[1] - cy;
        const double dz = crd[2] - cz;
        local_max_r = std::max(local_max_r, std::sqrt(dx * dx + dy * dy + dz * dz));
    }
    double l_char = 0.0;
    MPI_Allreduce(&local_max_r, &l_char, 1, MPI_DOUBLE, MPI_MAX, comm);
    if (!(l_char > 0.0) || !std::isfinite(l_char)) {
        l_char = 1.0;
    }
    const double inv_l_char = 1.0 / l_char;

    std::vector<std::unique_ptr<mfem::HypreParVector>> raw_modes;
    raw_modes.reserve(6u);
    mfem::ParGridFunction gf(&par_fespace_mech);

    for (int mode = 0; mode < 6; ++mode) {
        mfem::VectorFunctionCoefficient coeff(
            3, [mode, cx, cy, cz, inv_l_char](const mfem::Vector &x, mfem::Vector &v) {
                v.SetSize(3);
                const double rx = (x(0) - cx) * inv_l_char;
                const double ry = (x(1) - cy) * inv_l_char;
                const double rz = (x(2) - cz) * inv_l_char;
                switch (mode) {
                    case 0: v(0) = 1.0; v(1) = 0.0; v(2) = 0.0; break;
                    case 1: v(0) = 0.0; v(1) = 1.0; v(2) = 0.0; break;
                    case 2: v(0) = 0.0; v(1) = 0.0; v(2) = 1.0; break;
                    case 3: v(0) = 0.0; v(1) = -rz; v(2) =  ry; break;
                    case 4: v(0) =  rz; v(1) = 0.0; v(2) = -rx; break;
                    case 5: v(0) = -ry; v(1) =  rx; v(2) = 0.0; break;
                    default: v = 0.0; break;
                }
            });
        gf.ProjectCoefficient(coeff);
        raw_modes.emplace_back(gf.GetTrueDofs());
    }

    // Two-pass distributed M-Gram-Schmidt orthonormalization: R_a^T M R_b = delta_{ab},
    // using a scale-invariant relative threshold so nanometer-scale rotational RBMs are preserved.
    mfem::HypreParVector mv(*raw_modes[0]);
    for (int m = 0; m < 6; ++m) {
        auto &vec = *raw_modes[static_cast<size_t>(m)];
        m_par.Mult(vec, mv);
        const double raw_nrm2 = global_inner_product(comm, vec, mv);
        for (int pass = 0; pass < 2; ++pass) {
            for (const auto &q : out_rbms) {
                m_par.Mult(*q, mv);
                const double dot = global_inner_product(comm, mv, vec);
                vec.Add(-dot, *q);
            }
        }
        m_par.Mult(vec, mv);
        const double nrm2 = global_inner_product(comm, vec, mv);
        if (raw_nrm2 > 0.0 && nrm2 > 1e-24 * raw_nrm2) {
            vec *= (1.0 / std::sqrt(nrm2));
            out_rbms.push_back(std::move(raw_modes[static_cast<size_t>(m)]));
        }
    }

    if (out_rbms.empty()) {
        error = "MpiHypreElasticAmgSolver::build_distributed_rbm_basis produced empty RBM basis";
        return false;
    }
    return true;
}

bool MpiHypreElasticAmgSolver::select_distributed_rbm_pin_tdofs(
    MPI_Comm comm,
    const std::vector<std::unique_ptr<mfem::HypreParVector>> &rbms,
    mfem::Array<int> &out_local_pin_tdofs,
    std::string &error)
{
    error.clear();
    out_local_pin_tdofs.DeleteAll();
    const int d = static_cast<int>(rbms.size());
    if (d == 0) {
        return true;
    }

    int myid = 0;
    MPI_Comm_rank(comm, &myid);
    const int n_loc = rbms[0]->Size();

    std::vector<const double *> r_ptrs(static_cast<size_t>(d));
    for (int m = 0; m < d; ++m) {
        r_ptrs[static_cast<size_t>(m)] = rbms[static_cast<size_t>(m)]->HostRead();
    }

    double local_max_row = 0.0;
    for (int i = 0; i < n_loc; ++i) {
        double n2 = 0.0;
        for (int m = 0; m < d; ++m) {
            const double v = r_ptrs[static_cast<size_t>(m)][i];
            n2 += v * v;
        }
        local_max_row = std::max(local_max_row, std::sqrt(n2));
    }
    double global_max_row = 0.0;
    MPI_Allreduce(&local_max_row, &global_max_row, 1, MPI_DOUBLE, MPI_MAX, comm);
    if (!(global_max_row > 0.0)) {
        error = "select_distributed_rbm_pin_tdofs: zero RBM basis";
        return false;
    }

    std::vector<uint8_t> chosen_local(static_cast<size_t>(n_loc), 0u);
    std::vector<std::vector<double>> q_rows;
    q_rows.reserve(static_cast<size_t>(d));
    std::vector<double> tmp(static_cast<size_t>(d), 0.0);

    struct DoubleIntPair {
        double val;
        int rank;
    };

    for (int step = 0; step < d; ++step) {
        int local_best_i = -1;
        double local_best_norm = -1.0;
        std::vector<double> local_best_vec(static_cast<size_t>(d), 0.0);

        for (int i = 0; i < n_loc; ++i) {
            if (chosen_local[static_cast<size_t>(i)] != 0u) {
                continue;
            }
            for (int m = 0; m < d; ++m) {
                tmp[static_cast<size_t>(m)] = r_ptrs[static_cast<size_t>(m)][i];
            }
            for (int pass = 0; pass < 2; ++pass) {
                for (const auto &q : q_rows) {
                    double proj = 0.0;
                    for (int m = 0; m < d; ++m) {
                        proj += q[static_cast<size_t>(m)] * tmp[static_cast<size_t>(m)];
                    }
                    for (int m = 0; m < d; ++m) {
                        tmp[static_cast<size_t>(m)] -= proj * q[static_cast<size_t>(m)];
                    }
                }
            }
            double n2 = 0.0;
            for (int m = 0; m < d; ++m) {
                n2 += tmp[static_cast<size_t>(m)] * tmp[static_cast<size_t>(m)];
            }
            const double nrm = std::sqrt(n2);
            if (nrm > local_best_norm) {
                local_best_norm = nrm;
                local_best_i = i;
                local_best_vec = tmp;
            }
        }

        DoubleIntPair local_pair{local_best_norm, myid};
        DoubleIntPair global_pair{-1.0, 0};
        MPI_Allreduce(&local_pair, &global_pair, 1, MPI_DOUBLE_INT, MPI_MAXLOC, comm);

        if (!(global_pair.val > 1e-10 * global_max_row)) {
            error = "select_distributed_rbm_pin_tdofs: RBM basis is rank-deficient";
            return false;
        }

        std::vector<double> q_new(static_cast<size_t>(d), 0.0);
        if (myid == global_pair.rank && local_best_i >= 0) {
            chosen_local[static_cast<size_t>(local_best_i)] = 1u;
            out_local_pin_tdofs.Append(local_best_i);
            const double inv = 1.0 / local_best_norm;
            for (int m = 0; m < d; ++m) {
                q_new[static_cast<size_t>(m)] = local_best_vec[static_cast<size_t>(m)] * inv;
            }
        }
        MPI_Bcast(q_new.data(), d, MPI_DOUBLE, global_pair.rank, comm);
        q_rows.push_back(std::move(q_new));
    }

    out_local_pin_tdofs.Sort();
    return true;
}

double MpiHypreElasticAmgSolver::project_distributed_rbms_m_orthogonal(
    MPI_Comm comm,
    const mfem::HypreParMatrix &m_par,
    const std::vector<std::unique_ptr<mfem::HypreParVector>> &rbms,
    mfem::HypreParVector &in_out_x)
{
    if (rbms.empty()) {
        return 0.0;
    }
    mfem::HypreParVector mx(in_out_x);
    for (int pass = 0; pass < 2; ++pass) {
        m_par.Mult(in_out_x, mx);
        for (const auto &r : rbms) {
            const double coeff = global_inner_product(comm, *r, mx);
            in_out_x.Add(-coeff, *r);
        }
    }
    m_par.Mult(in_out_x, mx);
    const double x_m_norm = std::sqrt(std::max(0.0, global_inner_product(comm, in_out_x, mx)));
    double proj2 = 0.0;
    for (const auto &r : rbms) {
        const double c = global_inner_product(comm, *r, mx);
        proj2 += c * c;
    }
    return (x_m_norm > 0.0) ? (std::sqrt(proj2) / std::max(x_m_norm, 1e-300)) : 0.0;
}

bool MpiHypreElasticAmgSolver::solve_free_body_quasistatic(
    const mfem::HypreParMatrix &k_par,
    const mfem::HypreParMatrix &m_par,
    const mfem::HypreParVector &b_par,
    mfem::ParFiniteElementSpace &par_fespace_mech,
    const MpiHypreElasticAmgConfig &config,
    mfem::HypreParVector &x_par,
    MpiHypreElasticAmgDiagnostics &out_diag,
    std::string &error) const
{
    error.clear();
    out_diag = {};

    MPI_Comm comm = k_par.GetComm();

    // 1. Build 6 distributed M-orthonormal RBM modes.
    std::vector<std::unique_ptr<mfem::HypreParVector>> rbms;
    if (!build_distributed_rbm_basis(par_fespace_mech, m_par, rbms, error)) {
        return false;
    }

    // 2. Strict distributed Fredholm compatibility check R^T b == 0 BEFORE pinning/projection!
    double r_dot_b2 = 0.0;
    for (const auto &r : rbms) {
        const double s = global_inner_product(comm, *r, b_par);
        r_dot_b2 += s * s;
    }
    mfem::Vector m_diag_loc;
    m_par.GetDiag(m_diag_loc);
    double local_max_m = 0.0;
    for (int i = 0; i < m_diag_loc.Size(); ++i) {
        local_max_m = std::max(local_max_m, std::abs(m_diag_loc(i)));
    }
    double global_max_m = 0.0;
    MPI_Allreduce(&local_max_m, &global_max_m, 1, MPI_DOUBLE, MPI_MAX, comm);
    const double m_floor = std::max(global_max_m * 1e-30, 1e-300);

    const double *bp = b_par.HostRead();
    double local_f_minv2 = 0.0;
    for (int i = 0; i < b_par.Size(); ++i) {
        const double md = std::max(m_diag_loc(i), m_floor);
        local_f_minv2 += (bp[i] * bp[i]) / md;
    }
    double global_f_minv2 = 0.0;
    MPI_Allreduce(&local_f_minv2, &global_f_minv2, 1, MPI_DOUBLE, MPI_SUM, comm);
    const double fredholm_denom = std::sqrt(global_f_minv2);
    const double fredholm_defect =
        (fredholm_denom > 0.0) ? (std::sqrt(r_dot_b2) / std::max(fredholm_denom, 1e-300)) : 0.0;
    if (fredholm_defect > config.fredholm_tol) {
        out_diag.num_rbms = static_cast<int>(rbms.size());
        out_diag.fredholm_defect = fredholm_defect;
        error =
            "distributed_quasistatic_fredholm_failed: unbalanced force/torque on free body (eta_rbm=" +
            std::to_string(fredholm_defect) + " > " + std::to_string(config.fredholm_tol) + ")";
        return false;
    }

    // 3. Distributed 6-DOF well-conditioned isostatic pinning via HypreParMatrix::EliminateRowsCols!
    mfem::Array<int> local_pin_tdofs;
    if (!select_distributed_rbm_pin_tdofs(comm, rbms, local_pin_tdofs, error)) {
        return false;
    }

    mfem::HypreParMatrix k_pin(k_par);
    mfem::HypreParVector b_pin(b_par);
    mfem::HypreParVector zero_x(b_par);
    zero_x = 0.0;
    k_pin.EliminateRowsCols(local_pin_tdofs, zero_x, b_pin);

    // Rescale pinned diagonal entries to match typical K diagonal so AMG conditioning is optimal.
    mfem::Vector k_diag_loc;
    k_par.GetDiag(k_diag_loc);
    double local_max_diag = 0.0;
    for (int i = 0; i < k_diag_loc.Size(); ++i) {
        local_max_diag = std::max(local_max_diag, std::abs(k_diag_loc(i)));
    }
    double global_max_diag = 0.0;
    MPI_Allreduce(&local_max_diag, &global_max_diag, 1, MPI_DOUBLE, MPI_MAX, comm);
    if (global_max_diag > 0.0 && local_pin_tdofs.Size() > 0) {
        mfem::SparseMatrix diag_blk;
        k_pin.GetDiag(diag_blk);
        const int *I = diag_blk.GetI();
        const int *J = diag_blk.GetJ();
        double *D = diag_blk.GetData();
        for (int p = 0; p < local_pin_tdofs.Size(); ++p) {
            const int row = local_pin_tdofs[p];
            for (int k = I[row]; k < I[row + 1]; ++k) {
                if (J[k] == row) {
                    D[k] = global_max_diag;
                    break;
                }
            }
        }
    }

    // 4. Solve pinned strictly-SPD distributed system with HyprePCG + HypreBoomerAMG(SetElasticityOptions)!
    if (!solve_spd(k_pin, b_pin, par_fespace_mech, config, x_par, out_diag, error)) {
        return false;
    }

    // 5. Two-pass distributed M-orthogonal RBM post-projection!
    const double rbm_orth = project_distributed_rbms_m_orthogonal(comm, m_par, rbms, x_par);

    // 6. Certify true unpinned distributed equilibrium residual ||b - K x||_2 / ||b||_2!
    const double true_rel_res = compute_distributed_rel_residual(comm, k_par, x_par, b_par);
    out_diag.num_rbms = static_cast<int>(rbms.size());
    out_diag.fredholm_defect = fredholm_defect;
    out_diag.rbm_orthogonality = rbm_orth;
    out_diag.rel_residual = true_rel_res;
    out_diag.converged = std::isfinite(true_rel_res) && (true_rel_res <= std::max(config.rtol * 100.0, 1e-9));
    if (!out_diag.converged) {
        error = "MpiHypreElasticAmgSolver free-body quasistatic residual certification failed: rel_residual=" +
                std::to_string(true_rel_res);
        return false;
    }
    return true;
}

#endif // FULLMAG_HAS_MFEM_STACK && MFEM_USE_MPI

} // namespace fullmag::fem
