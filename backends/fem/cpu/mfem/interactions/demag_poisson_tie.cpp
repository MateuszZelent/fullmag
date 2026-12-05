/*
 * Scalar-potential continuity tie reduction for split-interface MTJ Poisson demag.
 *
 * Builds the Galerkin reduced operator A_tie = P^T A_full P over coincident
 * split-interface scalar-potential equivalence classes, eliminates any essential
 * Dirichlet classes, solves in reduced space via Hypre (or serial CG fallback
 * when MPI is unavailable), and lifts the potential back to full DOFs for
 * independent per-side H_demag recovery.
 */

#include "cpu/mfem/interactions/demag_poisson_tie.hpp"

#include "context.hpp"
#include "core/demag_linear_solve_validation.hpp"
#include "cpu/mfem/runtime/mfem_host_access.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <memory>
#include <stdexcept>
#include <string>
#include <unordered_set>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

namespace {

constexpr double kCertificationSolverToleranceFactor = 0.1;

double certification_solver_tolerance(double requested) noexcept
{
    return requested > 0.0
        ? requested * kCertificationSolverToleranceFactor
        : requested;
}

} // namespace

bool demag_scalar_potential_tie_reduction_requested(const Context &ctx)
{
    if (!ctx.demag.enabled ||
        ctx.mesh.scalar_potential_tie_pairs.empty() ||
        ctx.mesh.scalar_potential_tie_reduced_node_count == 0u ||
        ctx.mesh.scalar_potential_tie_reduced_node.size() !=
            static_cast<size_t>(ctx.mesh.n_nodes) ||
        ctx.mesh.scalar_potential_tie_representative_nodes.size() !=
            static_cast<size_t>(ctx.mesh.scalar_potential_tie_reduced_node_count)) {
        return false;
    }
    return std::all_of(
        ctx.mesh.scalar_potential_tie_reduced_node.begin(),
        ctx.mesh.scalar_potential_tie_reduced_node.end(),
        [&ctx](uint32_t reduced) {
            return reduced < ctx.mesh.scalar_potential_tie_reduced_node_count;
        });
}

#if FULLMAG_HAS_MFEM_STACK

#ifdef MFEM_USE_MPI
namespace {

void configure_tie_amg(mfem::HypreBoomerAMG &amg, const Context &ctx)
{
    const auto &policy = ctx.demag.amg_policy;
    amg.SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
    amg.SetRelaxType(policy.relax_type);
    amg.SetCoarsening(policy.coarsening);
    amg.SetInterpolation(policy.interpolation);
    amg.SetAggressiveCoarsening(policy.aggressive_coarsening);
    if (policy.strength_threshold_is_set) {
        amg.SetStrengthThresh(policy.strength_threshold);
    }
    if (policy.max_levels_is_set) {
        amg.SetMaxLevels(policy.max_levels);
    }
}

bool copy_host_vector(const mfem::Vector &source, mfem::Vector &destination)
{
    if (source.Size() != destination.Size()) {
        return false;
    }
    const double *src = audited_host_read(source);
    double *dst = audited_host_write(destination);
    std::copy(src, src + source.Size(), dst);
    return true;
}

} // namespace

struct TiePoissonReducedWorkspace {
    TiePoissonReducedWorkspace(mfem::SparseMatrix &op, const Context &ctx)
        : row_starts{0, static_cast<HYPRE_BigInt>(op.Height())}
        , b_par(fullmag_serial_comm(), static_cast<HYPRE_BigInt>(op.Height()), row_starts)
        , x_par(fullmag_serial_comm(), static_cast<HYPRE_BigInt>(op.Height()), row_starts)
        , residual(op.Height())
        , accepted_solution_backup(op.Height())
    {
        ensure_mpi_initialized();
        mfem::Hypre::Init();

        const HYPRE_BigInt glob_size = static_cast<HYPRE_BigInt>(op.Height());
        par_mat = std::make_unique<mfem::HypreParMatrix>(
            fullmag_serial_comm(),
            glob_size,
            row_starts,
            &op);

        switch (ctx.demag.solver.preconditioner) {
        case FULLMAG_FEM_PRECONDITIONER_AMG: {
            auto amg = std::make_unique<mfem::HypreBoomerAMG>(*par_mat);
            configure_tie_amg(*amg, ctx);
            preconditioner = std::move(amg);
            break;
        }
        case FULLMAG_FEM_PRECONDITIONER_JACOBI:
            preconditioner = std::make_unique<mfem::HypreDiagScale>(*par_mat);
            break;
        case FULLMAG_FEM_PRECONDITIONER_NONE:
            preconditioner = std::make_unique<mfem::HypreIdentity>();
            break;
        default:
            throw std::runtime_error("Unsupported native FEM demag preconditioner enum for tie reduction");
        }

        const double rel_tol = ctx.demag.solver.relative_tolerance > 0.0
            ? ctx.demag.solver.relative_tolerance
            : 1e-10;
        const int max_iter = ctx.demag.solver.max_iterations > 0
            ? static_cast<int>(ctx.demag.solver.max_iterations)
            : 1000;
        const double abs_tol =
            ctx.demag.solver.has_absolute_tolerance && ctx.demag.solver.absolute_tolerance > 0.0
                ? ctx.demag.solver.absolute_tolerance
                : 0.0;

        switch (ctx.demag.solver.solver) {
        case FULLMAG_FEM_LINEAR_SOLVER_CG: {
            auto pcg = std::make_unique<mfem::HyprePCG>(fullmag_serial_comm());
            pcg->iterative_mode = true;
            pcg->SetTol(certification_solver_tolerance(rel_tol));
            if (abs_tol > 0.0) {
                pcg->SetAbsTol(abs_tol);
            }
            pcg->SetMaxIter(max_iter);
            pcg->SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
            pcg->SetOperator(*par_mat);
            pcg->SetPreconditioner(*preconditioner);
            solver = std::move(pcg);
            break;
        }
        case FULLMAG_FEM_LINEAR_SOLVER_GMRES: {
            auto gmres = std::make_unique<mfem::HypreGMRES>(fullmag_serial_comm());
            gmres->iterative_mode = true;
            gmres->SetTol(certification_solver_tolerance(rel_tol));
            if (abs_tol > 0.0) {
                gmres->SetAbsTol(abs_tol);
            }
            gmres->SetMaxIter(max_iter);
            gmres->SetKDim(50);
            gmres->SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
            gmres->SetOperator(*par_mat);
            gmres->SetPreconditioner(*preconditioner);
            solver = std::move(gmres);
            break;
        }
        default:
            throw std::runtime_error("Unsupported native FEM demag linear solver enum for tie reduction");
        }
    }

    HYPRE_BigInt row_starts[2];
    // Destroy solver -> preconditioner -> par_mat (reverse declaration order).
    std::unique_ptr<mfem::HypreParMatrix> par_mat;
    std::unique_ptr<mfem::HypreSolver> preconditioner;
    std::unique_ptr<mfem::HypreSolver> solver;
    mfem::HypreParVector b_par;
    mfem::HypreParVector x_par;
    mfem::Vector residual;
    mfem::Vector accepted_solution_backup;
    mfem::Vector full_solution;
    bool x_contains_solution = false;
};

#else

struct TiePoissonReducedWorkspace {
    explicit TiePoissonReducedWorkspace(mfem::SparseMatrix &op, const Context &)
        : preconditioner(op)
        , accepted_solution_backup(op.Height())
        , residual(op.Height())
    {
        solver.iterative_mode = true;
        solver.SetPreconditioner(preconditioner);
        solver.SetOperator(op);
        solver.SetPrintLevel(0);
    }

    void configure(double rel_tol, double abs_tol, int max_iter)
    {
        solver.SetRelTol(rel_tol);
        solver.SetAbsTol(abs_tol);
        solver.SetMaxIter(max_iter);
    }

    mfem::GSSmoother preconditioner;
    mfem::CGSolver solver;
    mfem::Vector full_solution;
    mfem::Vector accepted_solution_backup;
    mfem::Vector residual;
    bool x_contains_solution = false;
};

#endif

namespace {

mfem::SparseMatrix *reduce_sparse_matrix_by_tie_classes(
    const mfem::SparseMatrix &A,
    const Context &ctx)
{
    const int nred = static_cast<int>(ctx.mesh.scalar_potential_tie_reduced_node_count);
    auto *R = new mfem::SparseMatrix(nred, nred);

    mfem::Array<int> cols;
    mfem::Vector vals;
    for (int i = 0; i < A.Height(); ++i) {
        const int ri = static_cast<int>(
            ctx.mesh.scalar_potential_tie_reduced_node[static_cast<size_t>(i)]);
        A.GetRow(i, cols, vals);
        for (int k = 0; k < cols.Size(); ++k) {
            const int rj = static_cast<int>(
                ctx.mesh.scalar_potential_tie_reduced_node[static_cast<size_t>(cols[k])]);
            R->Add(ri, rj, vals[k]);
        }
    }
    R->Finalize();

    std::unordered_set<int> essential_reduced;
    for (const int tdof : ctx.poisson_demag.ess_tdof_list) {
        if (tdof >= 0 && tdof < static_cast<int>(ctx.mesh.n_nodes)) {
            const int r = static_cast<int>(
                ctx.mesh.scalar_potential_tie_reduced_node[static_cast<size_t>(tdof)]);
            essential_reduced.insert(r);
        }
    }
    for (int r : essential_reduced) {
        R->EliminateRowCol(r);
    }
    return R;
}

void reduce_vector_by_tie_classes(
    const Context &ctx,
    const mfem::Vector &full,
    mfem::Vector &reduced)
{
    reduced.SetSize(static_cast<int>(ctx.mesh.scalar_potential_tie_reduced_node_count));
    reduced = 0.0;
    for (uint32_t node = 0u; node < ctx.mesh.n_nodes; ++node) {
        const uint32_t r =
            ctx.mesh.scalar_potential_tie_reduced_node[static_cast<size_t>(node)];
        reduced[static_cast<int>(r)] += full[static_cast<int>(node)];
    }
}

void lift_vector_by_tie_classes(
    const Context &ctx,
    const mfem::Vector &reduced,
    mfem::Vector &full)
{
    full.SetSize(static_cast<int>(ctx.mesh.n_nodes));
    for (uint32_t node = 0u; node < ctx.mesh.n_nodes; ++node) {
        const uint32_t r =
            ctx.mesh.scalar_potential_tie_reduced_node[static_cast<size_t>(node)];
        full[static_cast<int>(node)] = reduced[static_cast<int>(r)];
    }
}

} // namespace

bool initialize_demag_tie_poisson_reduction(
    Context &ctx,
    std::string &error)
{
    if (!demag_scalar_potential_tie_reduction_requested(ctx) ||
        ctx.mesh.scalar_potential_tie_reduced_node_count == 0u) {
        return true;
    }

    auto *A_full = static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.poisson_bc_op);
    if (A_full == nullptr) {
        error = "Poisson BC operator is null when building scalar-potential tie reduced system";
        return false;
    }
    const mfem::SparseMatrix &A = *A_full;
    if (A.Height() != static_cast<int>(ctx.mesh.n_nodes) ||
        A.Width() != static_cast<int>(ctx.mesh.n_nodes)) {
        error = "Scalar-potential tie Poisson operator dimensions (" +
            std::to_string(A.Height()) + "x" + std::to_string(A.Width()) +
            ") do not match P1 potential DOFs (" +
            std::to_string(ctx.mesh.n_nodes) + " nodes)";
        return false;
    }

    try {
        ctx.poisson_demag.tie_matrix = reduce_sparse_matrix_by_tie_classes(A, ctx);
        if (ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON) {
            ctx.poisson_demag.tie_reduced_ready = true;
            return true;
        }
#ifdef MFEM_USE_MPI
        ensure_mpi_initialized();
        mfem::Hypre::Init();
#endif
        ctx.poisson_demag.tie_rhs =
            new mfem::Vector(static_cast<int>(ctx.mesh.scalar_potential_tie_reduced_node_count));
        auto *tie_solution =
            new mfem::Vector(static_cast<int>(ctx.mesh.scalar_potential_tie_reduced_node_count));
        *tie_solution = 0.0;
        ctx.poisson_demag.tie_solution = tie_solution;
        ctx.poisson_demag.tie_workspace = new TiePoissonReducedWorkspace(
            *static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.tie_matrix),
            ctx);
        ctx.poisson_demag.tie_reduced_ready = true;
        return true;
    } catch (const std::exception &ex) {
        error = std::string("Scalar-potential tie Poisson reduced-system initialization failed: ") +
            ex.what();
    } catch (...) {
        error = "Scalar-potential tie Poisson reduced-system initialization failed with an unknown error";
    }
    destroy_demag_tie_poisson_reduction(ctx);
    return false;
}

void destroy_demag_tie_poisson_reduction(Context &ctx)
{
    delete static_cast<TiePoissonReducedWorkspace *>(ctx.poisson_demag.tie_workspace);
    ctx.poisson_demag.tie_workspace = nullptr;
    delete static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.tie_matrix);
    ctx.poisson_demag.tie_matrix = nullptr;
    delete static_cast<mfem::Vector *>(ctx.poisson_demag.tie_rhs);
    ctx.poisson_demag.tie_rhs = nullptr;
    delete static_cast<mfem::Vector *>(ctx.poisson_demag.tie_solution);
    ctx.poisson_demag.tie_solution = nullptr;
    ctx.poisson_demag.tie_reduced_ready = false;
}

bool solve_demag_tie_poisson_reduced(
    Context &ctx,
    const mfem::Vector &rhs,
    mfem::Vector *&full_solution,
    uint64_t &solve_wall_time_ns,
    std::string &error)
{
    full_solution = nullptr;
    solve_wall_time_ns = 0;
    auto *rhs_t = static_cast<mfem::Vector *>(ctx.poisson_demag.tie_rhs);
    auto *x_t = static_cast<mfem::Vector *>(ctx.poisson_demag.tie_solution);
    auto *ws =
        static_cast<TiePoissonReducedWorkspace *>(ctx.poisson_demag.tie_workspace);
    if (ctx.poisson_demag.tie_matrix == nullptr ||
        rhs_t == nullptr ||
        x_t == nullptr ||
        ws == nullptr) {
        error = "Scalar-potential tie Poisson reduced system is not properly initialized";
        return false;
    }

    const auto solve_wall_start = FemSteadyClock::now();
    reduce_vector_by_tie_classes(ctx, rhs, *rhs_t);
    for (const int tdof : ctx.poisson_demag.ess_tdof_list) {
        if (tdof < 0 || tdof >= static_cast<int>(ctx.mesh.n_nodes)) {
            error = "Scalar-potential tie Poisson essential potential DOF is out of range";
            return false;
        }
        (*rhs_t)[static_cast<int>(
            ctx.mesh.scalar_potential_tie_reduced_node[static_cast<size_t>(tdof)])] = 0.0;
    }

    const double rel_tol = ctx.demag.solver.relative_tolerance > 0.0
        ? ctx.demag.solver.relative_tolerance
        : 1e-10;
    const int max_iter = ctx.demag.solver.max_iterations > 0
        ? static_cast<int>(ctx.demag.solver.max_iterations)
        : 1000;
    const double abs_tol =
        ctx.demag.solver.has_absolute_tolerance && ctx.demag.solver.absolute_tolerance > 0.0
            ? ctx.demag.solver.absolute_tolerance
            : 0.0;

    ctx.poisson_demag.last_setup_wall_time_ns = 0;
    ctx.poisson_demag.last_solver_setup_reused = true;

#ifdef MFEM_USE_MPI
    if (ws->b_par.Size() != rhs_t->Size() || ws->x_par.Size() != x_t->Size()) {
        error = "Scalar-potential tie Hypre vector size mismatch";
        return false;
    }
    const bool used_cached_solution = ws->x_contains_solution;
    const double *rhs_host = audited_host_read(*rhs_t);
    double *b_host = audited_host_write(ws->b_par);
    std::copy(rhs_host, rhs_host + rhs_t->Size(), b_host);

    if (!used_cached_solution) {
        ws->x_par = 0.0;
        ctx.poisson_demag.fresh_zero_guess_count += 1;
        ctx.poisson_demag.fresh_zero_guess_count_current_step += 1;
    } else if (!copy_host_vector(ws->x_par, ws->accepted_solution_backup)) {
        error = "Scalar-potential tie accepted-solution backup size mismatch";
        return false;
    }

    const auto rollback_rejected_candidate = [&]() {
        if (used_cached_solution) {
            copy_host_vector(ws->accepted_solution_backup, ws->x_par);
        } else {
            ws->x_par = 0.0;
        }
        ws->x_contains_solution = used_cached_solution;
    };

    const double rhs_norm = ws->b_par.Norml2();
    int iterations = 0;
    bool solver_reported_converged = true;
    const char *solver_kind =
        (ctx.demag.solver.solver == FULLMAG_FEM_LINEAR_SOLVER_GMRES)
            ? "cpu_poisson_tie_hypre/gmres"
            : "cpu_poisson_tie_hypre/cg";
    double relative_residual = 0.0;
    double absolute_residual = 0.0;

    const auto solver_apply_wall_start = FemSteadyClock::now();
    if (rhs_norm == 0.0) {
        ws->x_par = 0.0;
        ctx.poisson_demag.last_solver_apply_wall_time_ns = 0;
    } else {
        try {
            ws->solver->Mult(ws->b_par, ws->x_par);
        } catch (const std::exception &ex) {
            ctx.poisson_demag.last_solver_apply_wall_time_ns =
                elapsed_ns(solver_apply_wall_start);
            rollback_rejected_candidate();
            error = std::string("Scalar-potential tie Hypre solve failed: ") + ex.what();
            return false;
        } catch (...) {
            ctx.poisson_demag.last_solver_apply_wall_time_ns =
                elapsed_ns(solver_apply_wall_start);
            rollback_rejected_candidate();
            error = "Scalar-potential tie Hypre solve failed with an unknown error";
            return false;
        }
        ctx.poisson_demag.last_solver_apply_wall_time_ns =
            elapsed_ns(solver_apply_wall_start);

        if (ctx.demag.solver.solver == FULLMAG_FEM_LINEAR_SOLVER_CG) {
            auto *pcg = static_cast<mfem::HyprePCG *>(ws->solver.get());
            pcg->GetNumIterations(iterations);
            HYPRE_Int conv = 0;
            HYPRE_PCGGetConverged(static_cast<HYPRE_Solver>(*pcg), &conv);
            solver_reported_converged = conv != 0;
        } else {
            auto *gmres = static_cast<mfem::HypreGMRES *>(ws->solver.get());
            gmres->GetNumIterations(iterations);
            HYPRE_Int conv = 0;
            HYPRE_GMRESGetConverged(static_cast<HYPRE_Solver>(*gmres), &conv);
            solver_reported_converged = conv != 0;
        }

        try {
            ws->par_mat->Mult(ws->x_par, ws->residual);
            ws->residual.Add(-1.0, ws->b_par);
            absolute_residual = ws->residual.Norml2();
        } catch (const std::exception &ex) {
            rollback_rejected_candidate();
            error = std::string("Scalar-potential tie residual certification failed: ") + ex.what();
            return false;
        } catch (...) {
            rollback_rejected_candidate();
            error = "Scalar-potential tie residual certification failed with an unknown error";
            return false;
        }
        relative_residual = absolute_residual / rhs_norm;
    }

    ctx.poisson_demag.last_iterations = iterations;
    ctx.poisson_demag.last_residual = relative_residual;

    DemagLinearSolveResult result;
    result.solver_kind = solver_kind;
    result.solver_reported_converged = solver_reported_converged;
    result.residual_independently_certified = std::isfinite(absolute_residual);
    result.iterations = iterations;
    result.relative_residual = relative_residual;
    result.has_absolute_residual = abs_tol > 0.0;
    result.absolute_residual = abs_tol > 0.0 ? absolute_residual : 0.0;
    result.relative_tolerance = rel_tol;
    result.has_absolute_tolerance = abs_tol > 0.0;
    result.absolute_tolerance = abs_tol;
    result.max_iterations = static_cast<uint32_t>(max_iter);
    if (!validate_demag_linear_solve_result(result, error)) {
        rollback_rejected_candidate();
        return false;
    }

    if (!copy_host_vector(ws->x_par, *x_t)) {
        rollback_rejected_candidate();
        error = "Scalar-potential tie reduced solution copy failed";
        return false;
    }
    ws->x_contains_solution = true;
#else
    ws->configure(certification_solver_tolerance(rel_tol), abs_tol, max_iter);
    const bool used_cached_solution = ws->x_contains_solution;
    if (!used_cached_solution) {
        *x_t = 0.0;
        ctx.poisson_demag.fresh_zero_guess_count += 1;
        ctx.poisson_demag.fresh_zero_guess_count_current_step += 1;
    } else {
        ws->accepted_solution_backup = *x_t;
    }
    const auto rollback_rejected_candidate = [&]() {
        if (used_cached_solution) {
            *x_t = ws->accepted_solution_backup;
        } else {
            *x_t = 0.0;
        }
        ws->x_contains_solution = used_cached_solution;
    };
    const auto solver_apply_wall_start = FemSteadyClock::now();
    try {
        ws->solver.Mult(*rhs_t, *x_t);
    } catch (const std::exception &ex) {
        ctx.poisson_demag.last_solver_apply_wall_time_ns =
            elapsed_ns(solver_apply_wall_start);
        rollback_rejected_candidate();
        error = std::string("Scalar-potential tie solver apply failed: ") + ex.what();
        return false;
    } catch (...) {
        ctx.poisson_demag.last_solver_apply_wall_time_ns =
            elapsed_ns(solver_apply_wall_start);
        rollback_rejected_candidate();
        error = "Scalar-potential tie solver apply failed with an unknown error";
        return false;
    }
    ctx.poisson_demag.last_solver_apply_wall_time_ns =
        elapsed_ns(solver_apply_wall_start);
    const int iterations = ws->solver.GetNumIterations();
    auto *tie_matrix = static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.tie_matrix);
    mfem::Vector &residual = ws->residual;
    try {
        tie_matrix->Mult(*x_t, residual);
        residual -= *rhs_t;
    } catch (const std::exception &ex) {
        rollback_rejected_candidate();
        error = std::string("Scalar-potential tie residual certification failed: ") + ex.what();
        return false;
    } catch (...) {
        rollback_rejected_candidate();
        error = "Scalar-potential tie residual certification failed with an unknown error";
        return false;
    }
    const double absolute_residual = residual.Norml2();
    const double rhs_norm = rhs_t->Norml2();
    const double relative_residual = rhs_norm > 0.0
        ? absolute_residual / rhs_norm
        : absolute_residual;
    ctx.poisson_demag.last_iterations = iterations;
    ctx.poisson_demag.last_residual = relative_residual;

    DemagLinearSolveResult result;
    result.solver_kind = "cpu_poisson_tie/cg";
    result.solver_reported_converged = ws->solver.GetConverged();
    result.residual_independently_certified = std::isfinite(absolute_residual);
    result.iterations = iterations;
    result.relative_residual = relative_residual;
    result.has_absolute_residual = abs_tol > 0.0;
    result.absolute_residual = abs_tol > 0.0 ? absolute_residual : 0.0;
    result.relative_tolerance = rel_tol;
    result.has_absolute_tolerance = abs_tol > 0.0;
    result.absolute_tolerance = abs_tol;
    result.max_iterations = static_cast<uint32_t>(max_iter);
    if (!validate_demag_linear_solve_result(result, error)) {
        rollback_rejected_candidate();
        return false;
    }
    ws->x_contains_solution = true;
#endif

    mfem::Vector &lifted_solution = ws->full_solution;
    lift_vector_by_tie_classes(ctx, *x_t, lifted_solution);
    for (const int tdof : ctx.poisson_demag.ess_tdof_list) {
        if (tdof >= 0 && tdof < lifted_solution.Size()) {
            lifted_solution[tdof] = 0.0;
        }
    }
    solve_wall_time_ns = elapsed_ns(solve_wall_start);
    full_solution = &lifted_solution;
    return true;
}

#endif

} // namespace fullmag::fem
