/*
 * Poisson demag Hypre solve source contract.
 *
 * This source owns non-periodic Hypre vector workspace, warm-start state, solver
 * setup, and parallel solve for the scalar potential system. It does not assemble RHS, construct boundary operators, recover H_demag, compute energy, or format telemetry.
 */

#include "cpu/mfem/interactions/demag_poisson_hypre.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/demag_poisson_error_bound.hpp"
#include "core/demag_linear_solve_validation.hpp"
#include "cpu/mfem/runtime/mfem_host_access.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <memory>
#include <stdexcept>
#include <string>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

namespace {

// Hypre reports a stopping norm that can differ from the independently
// recomputed unpreconditioned residual used by the demag contract. Solve to a
// stricter internal target and retain the requested tolerance as the explicit
// certification threshold.
constexpr double kCertificationSolverToleranceFactor = 0.1;

double certification_solver_tolerance(double requested) noexcept
{
    return requested > 0.0
        ? requested * kCertificationSolverToleranceFactor
        : requested;
}

} // namespace

#if FULLMAG_HAS_MFEM_STACK
#ifdef MFEM_USE_MPI
struct PoissonHypreWorkspace {
    PoissonHypreWorkspace(
        MPI_Comm comm,
        HYPRE_BigInt glob_size,
        HYPRE_BigInt *row_starts)
        : rhs_bc(static_cast<int>(glob_size))
        , residual(static_cast<int>(glob_size))
        , accepted_solution_backup(static_cast<int>(glob_size))
        , b_par(comm, glob_size, row_starts)
        , x_par(comm, glob_size, row_starts)
    {}

    mfem::Vector rhs_bc;
    mfem::Vector residual;
    mfem::Vector accepted_solution_backup;
    mfem::HypreParVector b_par;
    mfem::HypreParVector x_par;
    bool x_par_contains_solution = false;
};
#endif

namespace {

#ifdef MFEM_USE_MPI
// SetTol belongs to the cached Krylov object, so restore it on every exit,
// including failed solves. The matrix and preconditioner remain reusable.
class ScopedArmijoHypreTolerance {
public:
    ScopedArmijoHypreTolerance(mfem::HypreSolver &solver, int kind,
                               double ordinary, double requested)
        : solver_(solver), kind_(kind), ordinary_(ordinary),
          active_(requested > 0.0 && requested < ordinary)
    {
        if (active_) set(requested);
    }

    ~ScopedArmijoHypreTolerance()
    {
        if (active_) set(ordinary_);
    }

private:
    void set(double target)
    {
        const double internal = certification_solver_tolerance(target);
        if (kind_ == FULLMAG_FEM_LINEAR_SOLVER_CG) {
            static_cast<mfem::HyprePCG &>(solver_).SetTol(internal);
        } else {
            static_cast<mfem::HypreGMRES &>(solver_).SetTol(internal);
        }
    }

    mfem::HypreSolver &solver_;
    int kind_;
    double ordinary_;
    bool active_;
};

void configure_demag_amg(mfem::HypreBoomerAMG &amg, const Context &ctx)
{
    const auto &policy = ctx.demag.amg_policy;
    amg.SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
    amg.SetRelaxType(policy.relax_type);
    amg.SetCoarsening(policy.coarsening);
    amg.SetInterpolation(policy.interpolation);
    amg.SetAggressiveCoarsening(policy.aggressive_coarsening);
    if (policy.strength_threshold_is_set) amg.SetStrengthThresh(policy.strength_threshold);
    if (policy.max_levels_is_set) amg.SetMaxLevels(policy.max_levels);
}

void destroy_hypre_solver(mfem::HypreSolver *solver, int solver_kind) noexcept
{
    switch (solver_kind) {
    case FULLMAG_FEM_LINEAR_SOLVER_CG:
        delete static_cast<mfem::HyprePCG *>(solver);
        break;
    case FULLMAG_FEM_LINEAR_SOLVER_GMRES:
        delete static_cast<mfem::HypreGMRES *>(solver);
        break;
    default:
        break;
    }
}

void destroy_hypre_preconditioner(
    mfem::HypreSolver *preconditioner,
    int preconditioner_kind) noexcept
{
    switch (preconditioner_kind) {
    case FULLMAG_FEM_PRECONDITIONER_AMG:
        delete static_cast<mfem::HypreBoomerAMG *>(preconditioner);
        break;
    case FULLMAG_FEM_PRECONDITIONER_JACOBI:
        delete static_cast<mfem::HypreDiagScale *>(preconditioner);
        break;
    case FULLMAG_FEM_PRECONDITIONER_NONE:
        delete static_cast<mfem::HypreIdentity *>(preconditioner);
        break;
    default:
        break;
    }
}

bool copy_host_vector(
    const mfem::Vector &source,
    mfem::Vector &destination)
{
    if (source.Size() != destination.Size()) {
        return false;
    }
    const double *source_host = audited_host_read(source);
    double *destination_host = audited_host_write(destination);
    std::copy(source_host, source_host + source.Size(), destination_host);
    return true;
}
#endif

void zero_poisson_essential_values(const Context &ctx, mfem::Vector &vec) {
    for (const int tdof : ctx.poisson_demag.ess_tdof_list) {
        vec(tdof) = 0.0;
    }
}



} // namespace

bool demag_poisson_hypre_has_warm_start(const Context &ctx)
{
#ifdef MFEM_USE_MPI
    auto *workspace =
        static_cast<PoissonHypreWorkspace *>(ctx.poisson_demag.hypre_workspace);
    return workspace != nullptr && workspace->x_par_contains_solution;
#else
    (void)ctx;
    return false;
#endif
}

mfem::Vector *accepted_poisson_solution(Context &ctx)
{
#ifdef MFEM_USE_MPI
    auto *workspace =
        static_cast<PoissonHypreWorkspace *>(ctx.poisson_demag.hypre_workspace);
    if (workspace != nullptr && workspace->x_par_contains_solution) {
        return &workspace->x_par;
    }
#else
    (void)ctx;
#endif
    return nullptr;
}

void reset_demag_poisson_hypre_initial_guess(Context &ctx)
{
#ifdef MFEM_USE_MPI
    auto *workspace =
        static_cast<PoissonHypreWorkspace *>(ctx.poisson_demag.hypre_workspace);
    if (workspace != nullptr) {
        workspace->x_par = 0.0;
        workspace->x_par_contains_solution = true;
        ctx.poisson_demag.fresh_zero_guess_count += 1;
        ctx.poisson_demag.fresh_zero_guess_count_current_step += 1;
    }
    auto *potential =
        static_cast<mfem::GridFunction *>(ctx.poisson_demag.gf_potential);
    if (potential != nullptr) {
        *potential = 0.0;
    }
    auto *solution =
        static_cast<mfem::Vector *>(ctx.poisson_demag.solution_vec);
    if (solution != nullptr) {
        *solution = 0.0;
    }
#else
    (void)ctx;
#endif
}

void destroy_demag_poisson_hypre_workspace(Context &ctx)
{
#ifdef MFEM_USE_MPI
    delete static_cast<PoissonHypreWorkspace *>(ctx.poisson_demag.hypre_workspace);
    ctx.poisson_demag.hypre_workspace = nullptr;
    destroy_hypre_solver(
        ctx.poisson_demag.cached_hypre_solver,
        ctx.demag.solver.solver);
    ctx.poisson_demag.cached_hypre_solver = nullptr;
    destroy_hypre_preconditioner(
        ctx.poisson_demag.cached_hypre_preconditioner,
        ctx.demag.solver.preconditioner);
    ctx.poisson_demag.cached_hypre_preconditioner = nullptr;
    delete static_cast<mfem::HypreParMatrix *>(ctx.poisson_demag.cached_hypre_par);
    ctx.poisson_demag.cached_hypre_par = nullptr;
#else
    ctx.poisson_demag.hypre_workspace = nullptr;
    ctx.poisson_demag.cached_hypre_solver = nullptr;
    ctx.poisson_demag.cached_hypre_preconditioner = nullptr;
    ctx.poisson_demag.cached_hypre_par = nullptr;
#endif
    ctx.poisson_demag.solver_setup = false;
    ctx.poisson_demag.last_setup_wall_time_ns = 0;
    ctx.poisson_demag.last_solver_apply_wall_time_ns = 0;
    ctx.poisson_demag.last_solver_setup_reused = false;
    ctx.poisson_demag.setup_count = 0;
    ctx.poisson_demag.setup_count_current_step = 0;
    ctx.poisson_demag.fresh_zero_guess_count = 0;
    ctx.poisson_demag.fresh_zero_guess_count_current_step = 0;
}

bool solve_demag_poisson_hypre(
    Context &ctx,
    const mfem::Vector &rhs,
    const mfem::Vector &warm_start_solution,
    const mfem::Vector *&solved_solution,
    std::string &error)
{
    solved_solution = nullptr;
#ifdef MFEM_USE_MPI
    ctx.poisson_demag.last_setup_wall_time_ns = 0;
    ctx.poisson_demag.last_solver_apply_wall_time_ns = 0;
    ctx.poisson_demag.last_solver_setup_reused = ctx.poisson_demag.solver_setup;
    ctx.poisson_demag.last_residual_dual_norm = std::numeric_limits<double>::quiet_NaN();
    auto *A_bc = static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.poisson_bc_op);
    if (A_bc == nullptr) {
        error = "Poisson BC-eliminated operator is null during Hypre solve";
        return false;
    }

    ensure_mpi_initialized();
    // HypreParVector does not initialize HYPRE. The later matrix constructor
    // cannot establish the runtime before this function's vector workspace.
    mfem::Hypre::Init();

    HYPRE_Int observed_hypre_error = HYPRE_GetError();
    const auto trace_hypre_error = [&](const char *phase) {
        const HYPRE_Int current = HYPRE_GetError();
        if (current != observed_hypre_error) {
            std::fprintf(stderr,
                         "CPU Poisson HYPRE transition: phase=%s before=%d after=%d setup=%d iterations=%d\n",
                         phase, static_cast<int>(observed_hypre_error),
                         static_cast<int>(current), ctx.poisson_demag.solver_setup,
                         ctx.poisson_demag.last_iterations);
        }
        observed_hypre_error = current;
    };

    const HYPRE_BigInt glob_size = static_cast<HYPRE_BigInt>(A_bc->NumRows());
    HYPRE_BigInt row_starts[2] = {0, glob_size};

    std::unique_ptr<PoissonHypreWorkspace> staged_workspace;
    auto *poisson_hypre_workspace =
        static_cast<PoissonHypreWorkspace *>(ctx.poisson_demag.hypre_workspace);
    try {
        if (!ctx.poisson_demag.solver_setup && poisson_hypre_workspace == nullptr) {
            staged_workspace = std::make_unique<PoissonHypreWorkspace>(
                fullmag_serial_comm(),
                glob_size,
                row_starts);
            poisson_hypre_workspace = staged_workspace.get();
        }
    } catch (const std::exception &ex) {
        error = std::string("Hypre Poisson workspace setup failed: ") + ex.what();
        return false;
    } catch (...) {
        error = "Hypre Poisson workspace setup failed with an unknown error";
        return false;
    }
    if (poisson_hypre_workspace == nullptr) {
        error = "Poisson Hypre workspace is null during solver apply";
        return false;
    }

    trace_hypre_error("vector workspace setup");
    mfem::Vector &rhs_bc = poisson_hypre_workspace->rhs_bc;
    try {
        rhs_bc.SetSize(rhs.Size());
        rhs_bc = rhs;
        zero_poisson_essential_values(ctx, rhs_bc);
    } catch (const std::exception &ex) {
        error = std::string("Hypre Poisson RHS staging failed: ") + ex.what();
        return false;
    } catch (...) {
        error = "Hypre Poisson RHS staging failed with an unknown error";
        return false;
    }

    if (!ctx.poisson_demag.solver_setup) {
        const auto setup_wall_start = FemSteadyClock::now();
        mfem::HypreParMatrix *staged_A = nullptr;
        mfem::HypreSolver *staged_preconditioner = nullptr;
        mfem::HypreSolver *staged_solver = nullptr;
        const auto cleanup_staged = [&]() noexcept {
            destroy_hypre_solver(staged_solver, ctx.demag.solver.solver);
            destroy_hypre_preconditioner(
                staged_preconditioner,
                ctx.demag.solver.preconditioner);
            delete staged_A;
            staged_solver = nullptr;
            staged_preconditioner = nullptr;
            staged_A = nullptr;
        };
        try {
            staged_A = new mfem::HypreParMatrix(
                fullmag_serial_comm(),
                glob_size,
                row_starts,
                A_bc);

            switch (ctx.demag.solver.preconditioner) {
            case FULLMAG_FEM_PRECONDITIONER_AMG: {
                auto *amg = new mfem::HypreBoomerAMG(*staged_A);
                staged_preconditioner = amg;
                configure_demag_amg(*amg, ctx);
                break;
            }
            case FULLMAG_FEM_PRECONDITIONER_JACOBI:
                staged_preconditioner = new mfem::HypreDiagScale(*staged_A);
                break;
            case FULLMAG_FEM_PRECONDITIONER_NONE:
                staged_preconditioner = new mfem::HypreIdentity();
                break;
            default:
                error = "Unsupported native FEM demag preconditioner enum";
                throw std::runtime_error(error);
            }

            switch (ctx.demag.solver.solver) {
            case FULLMAG_FEM_LINEAR_SOLVER_CG: {
                auto *pcg = new mfem::HyprePCG(fullmag_serial_comm());
                staged_solver = pcg;
                pcg->iterative_mode = true;
                pcg->SetTol(certification_solver_tolerance(
                    ctx.demag.solver.relative_tolerance));
                if (ctx.demag.solver.has_absolute_tolerance &&
                    ctx.demag.solver.absolute_tolerance > 0.0) {
                    pcg->SetAbsTol(ctx.demag.solver.absolute_tolerance);
                }
                pcg->SetMaxIter(static_cast<int>(ctx.demag.solver.max_iterations));
                pcg->SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
                HYPRE_PCGSetTwoNorm(static_cast<HYPRE_Solver>(*pcg), 1);
                pcg->SetOperator(*staged_A);
                pcg->SetPreconditioner(*staged_preconditioner);
                break;
            }
            case FULLMAG_FEM_LINEAR_SOLVER_GMRES: {
                auto *gmres = new mfem::HypreGMRES(fullmag_serial_comm());
                staged_solver = gmres;
                gmres->iterative_mode = true;
                gmres->SetTol(certification_solver_tolerance(
                    ctx.demag.solver.relative_tolerance));
                if (ctx.demag.solver.has_absolute_tolerance &&
                    ctx.demag.solver.absolute_tolerance > 0.0) {
                    gmres->SetAbsTol(ctx.demag.solver.absolute_tolerance);
                }
                gmres->SetMaxIter(static_cast<int>(ctx.demag.solver.max_iterations));
                gmres->SetKDim(50);
                gmres->SetPrintLevel(static_cast<int>(ctx.demag.solver.print_level));
                gmres->SetOperator(*staged_A);
                gmres->SetPreconditioner(*staged_preconditioner);
                break;
            }
            default:
                error = "Unsupported native FEM demag linear solver enum";
                throw std::runtime_error(error);
            }
        } catch (const std::exception &ex) {
            cleanup_staged();
            if (error.empty()) {
                error = std::string("Hypre Poisson setup failed: ") + ex.what();
            }
            return false;
        } catch (...) {
            cleanup_staged();
            if (error.empty()) {
                error = "Hypre Poisson setup failed with an unknown error";
            }
            return false;
        }

        if (staged_workspace) {
            ctx.poisson_demag.hypre_workspace = staged_workspace.release();
        }
        ctx.poisson_demag.cached_hypre_par = staged_A;
        ctx.poisson_demag.cached_hypre_preconditioner = staged_preconditioner;
        ctx.poisson_demag.cached_hypre_solver = staged_solver;
        ctx.poisson_demag.solver_setup = true;
        build_demag_poisson_error_weights(ctx);
        ctx.poisson_demag.setup_count += 1;
        ctx.poisson_demag.setup_count_current_step += 1;
        ctx.poisson_demag.last_setup_wall_time_ns = elapsed_ns(setup_wall_start);
    }

    trace_hypre_error("operator and solver setup");
    auto *solver = static_cast<mfem::HypreSolver *>(ctx.poisson_demag.cached_hypre_solver);
    if (solver == nullptr) {
        error = "Poisson Hypre solver is null during solver apply";
        return false;
    }

    mfem::HypreParVector &b_par = poisson_hypre_workspace->b_par;
    mfem::HypreParVector &x_par = poisson_hypre_workspace->x_par;
    if (b_par.Size() != rhs_bc.Size() || x_par.Size() != warm_start_solution.Size()) {
        error = "Hypre vector size mismatch during Poisson solve";
        return false;
    }
    const bool used_cached_solution = poisson_hypre_workspace->x_par_contains_solution;
    const double *rhs_host = audited_host_read(rhs_bc);
    double *b_host = audited_host_write(b_par);
    for (int i = 0; i < rhs_bc.Size(); ++i) {
        b_host[i] = rhs_host[i];
    }
    if (!poisson_hypre_workspace->x_par_contains_solution) {
        if (!copy_host_vector(warm_start_solution, x_par)) {
            error = "Hypre warm-start vector size mismatch during Poisson solve";
            return false;
        }
    }
    if (used_cached_solution &&
        !copy_host_vector(
            x_par,
            poisson_hypre_workspace->accepted_solution_backup)) {
        error = "Hypre accepted-solution backup size mismatch during Poisson solve";
        return false;
    }
    if (!used_cached_solution) {
        ctx.poisson_demag.fresh_zero_guess_count += 1;
        ctx.poisson_demag.fresh_zero_guess_count_current_step += 1;
    }

    const auto rollback_rejected_candidate = [&]() {
        const bool restored = used_cached_solution
            ? copy_host_vector(
                poisson_hypre_workspace->accepted_solution_backup,
                x_par)
            : copy_host_vector(warm_start_solution, x_par);
        if (!restored) {
            x_par = 0.0;
            poisson_hypre_workspace->x_par_contains_solution = false;
            return false;
        }
        poisson_hypre_workspace->x_par_contains_solution = used_cached_solution;
        return true;
    };

    trace_hypre_error("input vector staging");
    const auto solver_apply_wall_start = FemSteadyClock::now();
    mfem::real_t final_residual = 0.0;
    int iterations = 0;
    bool solver_reported_converged = false;
    const char *solver_kind = "cpu_poisson_hypre/unknown";
    const double rhs_norm = b_par.Norml2();
    trace_hypre_error("RHS norm");
    bool residual_independently_certified = false;
    double absolute_residual = 0.0;
    auto *active_operator = static_cast<mfem::HypreParMatrix *>(
        ctx.poisson_demag.cached_hypre_par);
    if (active_operator == nullptr) {
        error = "independent CPU Poisson residual certification requires the cached Hypre operator";
        if (!rollback_rejected_candidate()) {
            error += "; accepted solution rollback failed";
        }
        return false;
    }

    const double configured = ctx.demag.solver.relative_tolerance;
    const double requested = ctx.poisson_demag.armijo_relative_tolerance;
    const double rel_tol = requested > 0.0 && requested < configured ? requested : configured;
    const ScopedArmijoHypreTolerance tolerance(
        *solver, ctx.demag.solver.solver, configured, rel_tol);
    constexpr int kMaxResidualReplacementRestarts = 2;
    const int max_total_iterations = static_cast<int>(ctx.demag.solver.max_iterations);
    for (int attempt = 0; attempt <= kMaxResidualReplacementRestarts; ++attempt) {
        try {
            solver->Mult(b_par, x_par);
            trace_hypre_error("solver Mult");
        } catch (const std::exception &ex) {
            ctx.poisson_demag.last_solver_apply_wall_time_ns =
                elapsed_ns(solver_apply_wall_start);
            const bool restored = rollback_rejected_candidate();
            error = std::string("Hypre Poisson solver apply failed: ") + ex.what();
            if (!restored) {
                error += "; accepted solution rollback failed";
            }
            return false;
        } catch (...) {
            ctx.poisson_demag.last_solver_apply_wall_time_ns =
                elapsed_ns(solver_apply_wall_start);
            const bool restored = rollback_rejected_candidate();
            error = "Hypre Poisson solver apply failed with an unknown error";
            if (!restored) {
                error += "; accepted solution rollback failed";
            }
            return false;
        }

        int attempt_iterations = 0;
        switch (ctx.demag.solver.solver) {
        case FULLMAG_FEM_LINEAR_SOLVER_CG: {
            auto *pcg = static_cast<mfem::HyprePCG *>(ctx.poisson_demag.cached_hypre_solver);
            pcg->GetNumIterations(attempt_iterations);
            pcg->GetFinalResidualNorm(final_residual);
            HYPRE_Int converged = 0;
            HYPRE_PCGGetConverged(static_cast<HYPRE_Solver>(*pcg), &converged);
            solver_reported_converged = converged != 0;
            solver_kind = "cpu_poisson_hypre/cg";
            break;
        }
        case FULLMAG_FEM_LINEAR_SOLVER_GMRES: {
            auto *gmres = static_cast<mfem::HypreGMRES *>(ctx.poisson_demag.cached_hypre_solver);
            gmres->GetNumIterations(attempt_iterations);
            gmres->GetFinalResidualNorm(final_residual);
            HYPRE_Int converged = 0;
            HYPRE_GMRESGetConverged(static_cast<HYPRE_Solver>(*gmres), &converged);
            solver_reported_converged = converged != 0;
            solver_kind = "cpu_poisson_hypre/gmres";
            break;
        }
        default:
            attempt_iterations = 0;
            final_residual = 0.0;
            break;
        }
        trace_hypre_error("solver result getters");
        iterations += attempt_iterations;

        try {
            active_operator->Mult(x_par, poisson_hypre_workspace->residual);
            trace_hypre_error("independent operator Mult");
            poisson_hypre_workspace->residual.Add(-1.0, b_par);
            absolute_residual = poisson_hypre_workspace->residual.Norml2();
            trace_hypre_error("independent residual norm");
        } catch (const std::exception &ex) {
            ctx.poisson_demag.last_solver_apply_wall_time_ns =
                elapsed_ns(solver_apply_wall_start);
            error = std::string("Hypre Poisson residual certification failed: ") + ex.what();
            if (!rollback_rejected_candidate()) {
                error += "; accepted solution rollback failed";
            }
            return false;
        } catch (...) {
            ctx.poisson_demag.last_solver_apply_wall_time_ns =
                elapsed_ns(solver_apply_wall_start);
            error = "Hypre Poisson residual certification failed with an unknown error";
            if (!rollback_rejected_candidate()) {
                error += "; accepted solution rollback failed";
            }
            return false;
        }
        final_residual = rhs_norm > 0.0
            ? static_cast<mfem::real_t>(absolute_residual / rhs_norm)
            : static_cast<mfem::real_t>(absolute_residual);
        residual_independently_certified = std::isfinite(absolute_residual);

        // Residual-replacement restart: Hypre PCG stops on its recursive
        // residual, which can drift from the true Euclidean residual ||Ax-b||/||b||
        // under tight rtol (<= 1e-12). Restarting from the current x_par resets
        // the recursive residual to the true residual while staying within the
        // original iteration budget.
        const bool needs_restart =
            attempt < kMaxResidualReplacementRestarts &&
            solver_reported_converged &&
            residual_independently_certified &&
            static_cast<double>(final_residual) > rel_tol &&
            iterations < max_total_iterations &&
            attempt_iterations > 0;
        if (!needs_restart) {
            break;
        }
    }
    ctx.poisson_demag.last_solver_apply_wall_time_ns = elapsed_ns(solver_apply_wall_start);
    ctx.poisson_demag.last_iterations = iterations;
    ctx.poisson_demag.last_residual = static_cast<double>(final_residual);

    DemagLinearSolveResult result;
    result.solver_kind = solver_kind;
    result.solver_reported_converged = solver_reported_converged;
    result.residual_independently_certified = residual_independently_certified;
    result.iterations = iterations;
    result.relative_residual = static_cast<double>(final_residual);
    result.has_absolute_residual = ctx.demag.solver.has_absolute_tolerance != 0;
    result.absolute_residual = result.has_absolute_residual
        ? (residual_independently_certified
            ? absolute_residual
            : result.relative_residual * rhs_norm)
        : 0.0;
    // With a residual norm in the acceptance bound, a tighter solve is best
    // effort: its actual error is charged and the configured tolerance still
    // rejects the solve. Without that norm the requested target is mandatory.
    result.relative_tolerance = ctx.poisson_demag.residual_dual_norm_requested &&
            !ctx.poisson_demag.error_inverse_diagonal.empty()
        ? configured : rel_tol;
    result.has_absolute_tolerance = ctx.demag.solver.has_absolute_tolerance != 0;
    result.absolute_tolerance = ctx.demag.solver.absolute_tolerance;
    result.max_iterations = ctx.demag.solver.max_iterations;
    if (!validate_demag_linear_solve_result(result, error)) {
        if (!rollback_rejected_candidate()) {
            error += "; accepted solution rollback failed";
        }
        return false;
    }

    zero_poisson_essential_values(ctx, x_par);
    trace_hypre_error("essential values finalization");
    solved_solution = &x_par;
    poisson_hypre_workspace->x_par_contains_solution = true;
    if (ctx.poisson_demag.residual_dual_norm_requested) {
        ctx.poisson_demag.last_residual_dual_norm = demag_poisson_error_norm(
            ctx, audited_host_read(rhs_bc), audited_host_read(x_par));
    }

    return true;
#else
    (void)ctx;
    (void)rhs;
    (void)warm_start_solution;
    error =
        "Poisson demag requires an MPI/Hypre-enabled MFEM runtime; legacy CPU-native fallback solvers were removed";
    return false;
#endif
}
#endif

} // namespace fullmag::fem
