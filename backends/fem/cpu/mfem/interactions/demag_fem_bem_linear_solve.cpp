/*
 * FEM/BEM demag linear-solve source contract.
 *
 * This source owns sparse Hypre/MPI solve policy for FEM/BEM scalar systems,
 * cached Hypre operator/preconditioner/solver reuse, and CG/GMRES dispatch. It does not assemble boundary operators, prepare RHS, transfer boundary values, recover fields, compute energy, or publish telemetry.
 */

#include "cpu/mfem/interactions/demag_fem_bem_linear_solve.hpp"

#include "context.hpp"
#include "core/demag_linear_solve_validation.hpp"
#include "cpu/mfem/runtime/mfem_host_access.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <memory>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
namespace {

// Same margin as the CPU Poisson and GPU FEM/BEM solvers: the Krylov method
// stops below the tolerance that the true residual is certified against.
constexpr double kCertificationSolverToleranceFactor = 0.1;

// A Krylov method stops on its recursive residual, which can drift from b - A x.
// A restart from the current iterate recomputes the true residual.
constexpr int kMaxResidualReplacementRestarts = 2;

double euclidean_residual(
    const mfem::SparseMatrix &op,
    const mfem::Vector &solution,
    const mfem::Vector &rhs)
{
    mfem::Vector residual(rhs.Size());
    op.Mult(solution, residual);
    residual -= rhs;
    return residual.Norml2();
}

// Same stopping rule as the Krylov solver, applied to the true residual of the
// initial guess. A zero RHS stays with the solver.
bool initial_guess_is_converged(
    const Context &ctx,
    const mfem::SparseMatrix &op,
    const mfem::Vector &guess,
    const mfem::Vector &rhs,
    double &relative_residual)
{
    const double rhs_norm = rhs.Norml2();
    if (guess.Size() != rhs.Size() || !(rhs_norm > 0.0)) {
        return false;
    }
    const double absolute_residual = euclidean_residual(op, guess, rhs);
    const double relative_bound = kCertificationSolverToleranceFactor *
        ctx.demag.solver.relative_tolerance * rhs_norm;
    const double absolute_bound = ctx.demag.solver.has_absolute_tolerance
        ? ctx.demag.solver.absolute_tolerance
        : 0.0;
    relative_residual = absolute_residual / rhs_norm;
    return std::isfinite(absolute_residual) &&
        absolute_residual <= std::max(relative_bound, absolute_bound);
}

} // namespace

#ifdef MFEM_USE_MPI
struct FemBemHypreCache {
    std::unique_ptr<mfem::HypreParMatrix> A_par;
    std::unique_ptr<mfem::HypreSolver> preconditioner;
    std::unique_ptr<mfem::HypreSolver> solver;
    std::unique_ptr<mfem::HypreParVector> b_par;
    std::unique_ptr<mfem::HypreParVector> x_par;
    bool setup_done = false;
};

bool fem_bem_forced_hypre_solver()
{
    const char *solver = std::getenv("FULLMAG_FEM_FEM_BEM_LINEAR_SOLVER");
    return solver != nullptr &&
        (std::strcmp(solver, "hypre") == 0 || std::strcmp(solver, "HYPRE") == 0);
}

bool fem_bem_forced_serial_solver()
{
    const char *solver = std::getenv("FULLMAG_FEM_FEM_BEM_LINEAR_SOLVER");
    return solver != nullptr &&
        (std::strcmp(solver, "mfem_serial") == 0 ||
         std::strcmp(solver, "serial") == 0 ||
         std::strcmp(solver, "MFEM_SERIAL") == 0 ||
         std::strcmp(solver, "SERIAL") == 0);
}

bool should_use_hypre_fem_bem_solver()
{
    if (fem_bem_forced_hypre_solver()) {
        ensure_mpi_initialized();
        return true;
    }
    if (fem_bem_forced_serial_solver()) {
        return false;
    }
    ensure_mpi_initialized();
    int initialized = 0;
    MPI_Initialized(&initialized);
    return initialized != 0;
}
#endif

bool solve_demag_fem_bem_serial_system(
    const Context &ctx,
    mfem::SparseMatrix &op,
    const mfem::Vector &rhs,
    mfem::Vector &solution,
    int &iterations,
    double &residual,
    std::string &error)
{
    mfem::Vector candidate(rhs.Size());
    if (solution.Size() == rhs.Size()) {
        candidate = solution;
    } else {
        candidate = 0.0;
    }

    const int max_iterations = std::max(1, static_cast<int>(ctx.demag.solver.max_iterations));
    const double rel_tol =
        ctx.demag.solver.relative_tolerance > 0.0 ? ctx.demag.solver.relative_tolerance : 1.0e-8;
    const double abs_tol =
        ctx.demag.solver.has_absolute_tolerance && ctx.demag.solver.absolute_tolerance > 0.0
            ? ctx.demag.solver.absolute_tolerance
            : 0.0;

    const double solver_tol = kCertificationSolverToleranceFactor * rel_tol;
    const double rhs_norm = rhs.Norml2();
    bool solver_reported_converged = false;
    double absolute_residual = 0.0;
    double relative_residual = 0.0;
    const char *solver_kind = "fem_bem_serial/unknown";
    // MFEM Krylov solvers stop relative to the preconditioned initial residual,
    // so the true residual ||b - A x||_2 / ||b||_2 decides about a restart.
    for (int attempt = 0; attempt <= kMaxResidualReplacementRestarts; ++attempt) {
        const int remaining_iterations = max_iterations - iterations;
        int attempt_iterations = 0;
        if (ctx.demag.solver.solver == FULLMAG_FEM_LINEAR_SOLVER_GMRES) {
            mfem::DSmoother preconditioner(op);
            mfem::GMRESSolver solver;
            solver.SetRelTol(solver_tol);
            solver.SetAbsTol(abs_tol);
            solver.SetMaxIter(remaining_iterations);
            solver.SetKDim(50);
            solver.SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
            solver.SetPreconditioner(preconditioner);
            solver.SetOperator(op);
            solver.Mult(rhs, candidate);
            attempt_iterations = solver.GetNumIterations();
            solver_reported_converged = solver.GetConverged();
            solver_kind = "fem_bem_serial/gmres";
        } else {
            mfem::GSSmoother preconditioner(op);
            mfem::CGSolver solver;
            solver.SetRelTol(solver_tol);
            solver.SetAbsTol(abs_tol);
            solver.SetMaxIter(remaining_iterations);
            solver.SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
            solver.SetPreconditioner(preconditioner);
            solver.SetOperator(op);
            solver.Mult(rhs, candidate);
            attempt_iterations = solver.GetNumIterations();
            solver_reported_converged = solver.GetConverged();
            solver_kind = "fem_bem_serial/cg";
        }
        iterations += attempt_iterations;
        absolute_residual = euclidean_residual(op, candidate, rhs);
        relative_residual = rhs_norm > 0.0
            ? absolute_residual / rhs_norm
            : absolute_residual;
        if (!solver_reported_converged ||
            !std::isfinite(relative_residual) ||
            relative_residual <= rel_tol ||
            attempt_iterations == 0 ||
            iterations >= max_iterations) {
            break;
        }
    }
    residual = relative_residual;
    if (!std::isfinite(candidate.Norml2())) {
        DemagLinearSolveResult nonfinite_result;
        nonfinite_result.solver_kind = solver_kind;
        nonfinite_result.solver_reported_converged = false;
        nonfinite_result.iterations = iterations;
        nonfinite_result.relative_residual = relative_residual;
        nonfinite_result.has_absolute_residual = true;
        nonfinite_result.absolute_residual = absolute_residual;
        nonfinite_result.relative_tolerance = rel_tol;
        nonfinite_result.has_absolute_tolerance = abs_tol > 0.0;
        nonfinite_result.absolute_tolerance = abs_tol;
        nonfinite_result.max_iterations = static_cast<uint32_t>(max_iterations);
        validate_demag_linear_solve_result(nonfinite_result, error);
        return false;
    }

    DemagLinearSolveResult result;
    result.solver_kind = solver_kind;
    result.solver_reported_converged = solver_reported_converged;
    result.residual_independently_certified = std::isfinite(absolute_residual);
    result.iterations = iterations;
    result.relative_residual = relative_residual;
    result.has_absolute_residual = true;
    result.absolute_residual = absolute_residual;
    result.relative_tolerance = rel_tol;
    result.has_absolute_tolerance = abs_tol > 0.0;
    result.absolute_tolerance = abs_tol;
    result.max_iterations = static_cast<uint32_t>(max_iterations);
    if (!validate_demag_linear_solve_result(result, error)) {
        return false;
    }
    solution = candidate;
    return true;
}

void destroy_fem_bem_hypre_cache(FemBemHypreCache *&cache)
{
#ifdef MFEM_USE_MPI
    if (cache != nullptr) {
        // Destroy solver before preconditioner before operator.
        cache->solver.reset();
        cache->preconditioner.reset();
        cache->x_par.reset();
        cache->b_par.reset();
        cache->A_par.reset();
    }
    delete cache;
    cache = nullptr;
#else
    (void)cache;
#endif
}

bool solve_demag_fem_bem_sparse_system(
    const Context &ctx,
    mfem::SparseMatrix &op,
    const mfem::Vector &rhs,
    mfem::Vector &solution,
    int &iterations,
    double &residual,
    FemBemHypreCache *&cache,
    std::string &error,
    bool accept_converged_initial_guess)
{
    iterations = 0;
    residual = 0.0;
    // HYPRE PCG iterates at least once even from a converged guess, and the MFEM
    // CG tolerance is relative to the initial residual. A refresh at an unchanged
    // state would therefore replace one valid solution with another.
    if (accept_converged_initial_guess) {
        const bool converged = initial_guess_is_converged(ctx, op, solution, rhs, residual);
        if (converged) {
            return true;
        }
    }
#ifdef MFEM_USE_MPI
    if (!fem_bem_forced_serial_solver()) {
        ensure_mpi_initialized();
    }
    if (!should_use_hypre_fem_bem_solver()) {
        return solve_demag_fem_bem_serial_system(
            ctx, op, rhs, solution, iterations, residual, error);
    }
    const HYPRE_BigInt glob_size = static_cast<HYPRE_BigInt>(op.NumRows());
    HYPRE_BigInt row_starts[2] = {0, glob_size};

    // First call: build and cache the Hypre operator, preconditioner, and solver.
    if (cache == nullptr) {
        cache = new FemBemHypreCache();
    }
    if (!cache->setup_done) {
        cache->A_par = std::make_unique<mfem::HypreParMatrix>(
            fullmag_serial_comm(), glob_size, row_starts, &op);
        cache->b_par = std::make_unique<mfem::HypreParVector>(
            fullmag_serial_comm(), glob_size, row_starts);
        cache->x_par = std::make_unique<mfem::HypreParVector>(
            fullmag_serial_comm(), glob_size, row_starts);

        switch (ctx.demag.solver.preconditioner) {
        case FULLMAG_FEM_PRECONDITIONER_AMG: {
            auto amg = std::make_unique<mfem::HypreBoomerAMG>(*cache->A_par);
            amg->SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
            cache->preconditioner = std::move(amg);
            break;
        }
        case FULLMAG_FEM_PRECONDITIONER_JACOBI:
            cache->preconditioner =
                std::make_unique<mfem::HypreDiagScale>(*cache->A_par);
            break;
        case FULLMAG_FEM_PRECONDITIONER_NONE: {
            auto identity = std::make_unique<mfem::HypreIdentity>();
            cache->preconditioner = std::move(identity);
            break;
        }
        default:
            error = "FEM/BEM demag requested an unsupported preconditioner";
            return false;
        }

        if (ctx.demag.solver.solver == FULLMAG_FEM_LINEAR_SOLVER_GMRES) {
            auto gmres = std::make_unique<mfem::HypreGMRES>(fullmag_serial_comm());
            gmres->iterative_mode = true;
            gmres->SetTol(
                kCertificationSolverToleranceFactor * ctx.demag.solver.relative_tolerance);
            if (ctx.demag.solver.has_absolute_tolerance &&
                ctx.demag.solver.absolute_tolerance > 0.0) {
                gmres->SetAbsTol(ctx.demag.solver.absolute_tolerance);
            }
            gmres->SetMaxIter(static_cast<int>(ctx.demag.solver.max_iterations));
            gmres->SetKDim(50);
            gmres->SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
            gmres->SetOperator(*cache->A_par);
            gmres->SetPreconditioner(*cache->preconditioner);
            cache->solver = std::move(gmres);
        } else {
            auto pcg = std::make_unique<mfem::HyprePCG>(fullmag_serial_comm());
            pcg->iterative_mode = true;
            pcg->SetTol(
                kCertificationSolverToleranceFactor * ctx.demag.solver.relative_tolerance);
            if (ctx.demag.solver.has_absolute_tolerance &&
                ctx.demag.solver.absolute_tolerance > 0.0) {
                pcg->SetAbsTol(ctx.demag.solver.absolute_tolerance);
            }
            pcg->SetMaxIter(static_cast<int>(ctx.demag.solver.max_iterations));
            pcg->SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
            pcg->SetOperator(*cache->A_par);
            pcg->SetPreconditioner(*cache->preconditioner);
            // By default HYPRE PCG stops on <C r, r> / <C b, b> with the
            // preconditioner C. The result is certified in the Euclidean norm,
            // so the solver has to stop in that norm as well.
            const auto hypre_solver = static_cast<HYPRE_Solver>(*pcg);
            HYPRE_PCGSetTwoNorm(hypre_solver, 1);
            // Hypre returns sticky error flags even for a successful setter.
            // Verify the option without clearing errors owned by other calls.
            HYPRE_Int two_norm = 0;
            HYPRE_PCGGetTwoNorm(hypre_solver, &two_norm);
            if (two_norm != 1) {
                error = "FEM/BEM demag setup failed: solver_kind=fem_bem_hypre/cg, "
                        "Euclidean stopping norm was not configured";
                return false;
            }
            cache->solver = std::move(pcg);
        }
        cache->setup_done = true;
    }

    // Copy RHS and initial guess into cached Hypre vectors.
    const double *rhs_host = audited_host_read(rhs);
    const double *initial_solution_host = audited_host_read(solution);
    double *b_host = audited_host_write(*cache->b_par);
    double *x_host = audited_host_write(*cache->x_par);
    for (int i = 0; i < rhs.Size(); ++i) {
        b_host[i] = rhs_host[i];
        x_host[i] = initial_solution_host[i];
    }

    const int max_iterations = static_cast<int>(ctx.demag.solver.max_iterations);
    const double rhs_norm = rhs.Norml2();
    mfem::Vector candidate(rhs.Size());
    double absolute_residual = 0.0;
    double relative_residual = 0.0;
    bool solver_reported_converged = false;
    const char *solver_kind = "fem_bem_hypre/unknown";
    for (int attempt = 0; attempt <= kMaxResidualReplacementRestarts; ++attempt) {
        // The solver is cached, so the iteration budget is set on every attempt.
        const int remaining_iterations = max_iterations - iterations;
        int attempt_iterations = 0;
        HYPRE_Int converged = 0;
        if (ctx.demag.solver.solver == FULLMAG_FEM_LINEAR_SOLVER_GMRES) {
            auto *gmres = static_cast<mfem::HypreGMRES *>(cache->solver.get());
            gmres->SetMaxIter(remaining_iterations);
            gmres->Mult(*cache->b_par, *cache->x_par);
            gmres->GetNumIterations(attempt_iterations);
            HYPRE_GMRESGetConverged(static_cast<HYPRE_Solver>(*gmres), &converged);
            solver_kind = "fem_bem_hypre/gmres";
        } else {
            auto *pcg = static_cast<mfem::HyprePCG *>(cache->solver.get());
            pcg->SetMaxIter(remaining_iterations);
            pcg->Mult(*cache->b_par, *cache->x_par);
            pcg->GetNumIterations(attempt_iterations);
            HYPRE_PCGGetConverged(static_cast<HYPRE_Solver>(*pcg), &converged);
            solver_kind = "fem_bem_hypre/cg";
        }
        solver_reported_converged = converged != 0;
        iterations += attempt_iterations;

        // Certify a host candidate before publishing it to the caller.
        const double *solved_host = audited_host_read(*cache->x_par);
        double *candidate_host = audited_host_write(candidate);
        for (int i = 0; i < rhs.Size(); ++i) {
            candidate_host[i] = solved_host[i];
        }
        absolute_residual = euclidean_residual(op, candidate, rhs);
        relative_residual = rhs_norm > 0.0
            ? absolute_residual / rhs_norm
            : absolute_residual;
        if (!solver_reported_converged ||
            !std::isfinite(relative_residual) ||
            relative_residual <= ctx.demag.solver.relative_tolerance ||
            attempt_iterations == 0 ||
            iterations >= max_iterations) {
            break;
        }
    }
    residual = relative_residual;

    DemagLinearSolveResult result;
    result.solver_kind = solver_kind;
    result.solver_reported_converged = solver_reported_converged;
    result.residual_independently_certified = std::isfinite(absolute_residual);
    result.iterations = iterations;
    result.relative_residual = relative_residual;
    result.has_absolute_residual = true;
    result.absolute_residual = absolute_residual;
    result.relative_tolerance = ctx.demag.solver.relative_tolerance;
    result.has_absolute_tolerance =
        ctx.demag.solver.has_absolute_tolerance != 0 &&
        ctx.demag.solver.absolute_tolerance > 0.0;
    result.absolute_tolerance = ctx.demag.solver.absolute_tolerance;
    result.max_iterations = ctx.demag.solver.max_iterations;
    if (!validate_demag_linear_solve_result(result, error)) {
        *cache->x_par = 0.0;
        return false;
    }
    solution = candidate;
    return true;
#else
    (void)cache;
    return solve_demag_fem_bem_serial_system(
        ctx, op, rhs, solution, iterations, residual, error);
#endif
}
#endif

} // namespace fullmag::fem
