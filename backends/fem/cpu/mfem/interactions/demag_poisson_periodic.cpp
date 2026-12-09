/*
 * Poisson demag periodic-reduction source contract.
 *
 * This source owns periodic Poisson reduction, reduced solve, and lift helpers
 * for the static periodic class space. It does not assemble RHS, recover fields, compute energy, or manage non-periodic Hypre state.
 */

#include "cpu/mfem/interactions/demag_poisson_periodic.hpp"

#include "context.hpp"
#include "core/demag_linear_solve_validation.hpp"
#include "cpu/mfem/interactions/periodic_potential_classes.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <cstdint>
#include <stdexcept>
#include <string>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

namespace {

// MFEM's iterative stopping test uses the preconditioned residual, while the
// demag contract certifies the unpreconditioned ||A x - b|| / ||b|| norm.
// Leave an explicit margin for that difference; the requested tolerance is
// still the acceptance threshold below.
constexpr double kCertificationSolverToleranceFactor = 0.1;

double certification_solver_tolerance(double requested) noexcept
{
    return requested > 0.0
        ? requested * kCertificationSolverToleranceFactor
        : requested;
}

} // namespace

bool demag_periodic_poisson_reduction_requested(const Context &ctx)
{
    if (!ctx.demag.enabled ||
        ctx.mesh.periodic_node_pairs.empty() ||
        ctx.mesh.periodic_reduced_node_count == 0 ||
        ctx.mesh.periodic_reduced_node.size() != static_cast<size_t>(ctx.mesh.n_nodes) ||
        ctx.mesh.periodic_representative_nodes.size() !=
            static_cast<size_t>(ctx.mesh.periodic_reduced_node_count)) {
        return false;
    }
    return std::all_of(
        ctx.mesh.periodic_reduced_node.begin(),
        ctx.mesh.periodic_reduced_node.end(),
        [&ctx](uint32_t reduced) {
            return reduced < ctx.mesh.periodic_reduced_node_count;
        });
}

#if FULLMAG_HAS_MFEM_STACK
struct PeriodicPoissonReducedWorkspace {
    explicit PeriodicPoissonReducedWorkspace(mfem::SparseMatrix &op)
        : preconditioner(op)
        , accepted_solution_backup(op.Height())
        , residual(op.Height())
    {
        solver.iterative_mode = true;
        solver.SetPreconditioner(preconditioner);
        solver.SetOperator(op);
        solver.SetPrintLevel(0);
    }

    void configure(double rel_tol, double abs_tol, int max_iter) {
        solver.SetRelTol(rel_tol);
        solver.SetAbsTol(abs_tol);
        solver.SetMaxIter(max_iter);
    }

    mfem::GSSmoother preconditioner;
    mfem::CGSolver solver;
    mfem::Vector full_solution;
    mfem::Vector accepted_solution_backup;
    mfem::Vector residual;
    bool x_p_contains_solution = false;
};

namespace {

mfem::SparseMatrix *reduce_sparse_matrix_by_periodic_classes(
    const mfem::SparseMatrix &A,
    const Context &ctx)
{
    const auto &dof_map = ctx.poisson_demag.periodic_potential_reduced_dof;
    const int nred = static_cast<int>(ctx.poisson_demag.periodic_potential_reduced_dof_count);
    auto *R = new mfem::SparseMatrix(nred, nred);

    mfem::Array<int> cols;
    mfem::Vector vals;
    for (int i = 0; i < A.Height(); ++i) {
        const int ri = static_cast<int>(dof_map[static_cast<size_t>(i)]);
        A.GetRow(i, cols, vals);
        for (int k = 0; k < cols.Size(); ++k) {
            const int rj = static_cast<int>(dof_map[static_cast<size_t>(cols[k])]);
            R->Add(ri, rj, vals[k]);
        }
    }
    R->Finalize();
    return R;
}

void reduce_vector_by_periodic_classes(
    const Context &ctx,
    const mfem::Vector &full,
    mfem::Vector &reduced)
{
    const auto &dof_map = ctx.poisson_demag.periodic_potential_reduced_dof;
    const size_t full_dofs = dof_map.size();
    reduced.SetSize(static_cast<int>(ctx.poisson_demag.periodic_potential_reduced_dof_count));
    reduced = 0.0;
    for (size_t dof = 0; dof < full_dofs; ++dof) {
        const uint32_t r = dof_map[dof];
        reduced[static_cast<int>(r)] += full[static_cast<int>(dof)];
    }
}

void lift_vector_by_periodic_classes(
    const Context &ctx,
    const mfem::Vector &reduced,
    mfem::Vector &full)
{
    const auto &dof_map = ctx.poisson_demag.periodic_potential_reduced_dof;
    const size_t full_dofs = dof_map.size();
    full.SetSize(static_cast<int>(full_dofs));
    for (size_t dof = 0; dof < full_dofs; ++dof) {
        const uint32_t r = dof_map[dof];
        full[static_cast<int>(dof)] = reduced[static_cast<int>(r)];
    }
}

} // namespace

bool initialize_demag_periodic_potential_classes(
    Context &ctx,
    const mfem::Mesh &mesh,
    mfem::FiniteElementSpace &potential_fes,
    std::string &error)
{
    ctx.poisson_demag.periodic_potential_reduced_dof.clear();
    ctx.poisson_demag.periodic_potential_reduced_dof_count = 0;
    if (!demag_periodic_poisson_reduction_requested(ctx)) {
        return true;
    }
    std::vector<std::array<double, 3>> vertex_translations;
    if (!build_periodic_vertex_translations_from_mesh(
            mesh,
            ctx.mesh.periodic_reduced_node.data(),
            ctx.mesh.periodic_reduced_node_count,
            ctx.mesh.periodic_node_pairs.empty() ? nullptr : ctx.mesh.periodic_node_pairs.data(),
            ctx.mesh.periodic_node_pairs.size(),
            vertex_translations,
            error)) {
        return false;
    }
    std::vector<std::array<double, 3>> dof_translations;
    if (!build_periodic_potential_dof_classes(
            mesh,
            potential_fes,
            ctx.mesh.periodic_reduced_node.data(),
            ctx.mesh.periodic_reduced_node_count,
            vertex_translations,
            ctx.poisson_demag.periodic_potential_reduced_dof,
            dof_translations,
            ctx.poisson_demag.periodic_potential_reduced_dof_count,
            error)) {
        ctx.poisson_demag.periodic_potential_reduced_dof.clear();
        ctx.poisson_demag.periodic_potential_reduced_dof_count = 0;
        return false;
    }
    return true;
}

bool initialize_demag_periodic_poisson_reduction(
    Context &ctx,
    std::string &error)
{
    if (!demag_periodic_poisson_reduction_requested(ctx) ||
        ctx.mesh.periodic_reduced_node_count == 0) {
        return true;
    }

    auto *A_full = static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.poisson_bc_op);
    if (A_full == nullptr) {
        error = "Poisson BC operator is null when building periodic reduced system";
        return false;
    }
    const mfem::SparseMatrix &A = *A_full;
    if (ctx.poisson_demag.periodic_potential_reduced_dof.empty() &&
        ctx.mesh.periodic_reduced_node.size() == static_cast<size_t>(ctx.mesh.n_nodes) &&
        A.Height() == static_cast<int>(ctx.mesh.n_nodes) &&
        A.Width() == static_cast<int>(ctx.mesh.n_nodes)) {
        ctx.poisson_demag.periodic_potential_reduced_dof = ctx.mesh.periodic_reduced_node;
        ctx.poisson_demag.periodic_potential_reduced_dof_count =
            ctx.mesh.periodic_reduced_node_count;
    }
    const size_t expected_full_dofs = ctx.poisson_demag.periodic_potential_reduced_dof.size();
    const uint64_t reduced_dof_count = ctx.poisson_demag.periodic_potential_reduced_dof_count;
    if (expected_full_dofs == 0u || reduced_dof_count == 0u ||
        A.Height() != static_cast<int>(expected_full_dofs) ||
        A.Width() != static_cast<int>(expected_full_dofs)) {
        error = "Periodic Poisson operator dimensions (" +
            std::to_string(A.Height()) + "x" + std::to_string(A.Width()) +
            ") do not match the periodic potential DOF class map (" +
            std::to_string(expected_full_dofs) + " DOFs)";
        return false;
    }

    try {
        ctx.poisson_demag.periodic_matrix =
            reduce_sparse_matrix_by_periodic_classes(A, ctx);
        ctx.poisson_demag.periodic_rhs =
            new mfem::Vector(static_cast<int>(reduced_dof_count));
        auto *periodic_solution =
            new mfem::Vector(static_cast<int>(reduced_dof_count));
        *periodic_solution = 0.0;
        ctx.poisson_demag.periodic_solution = periodic_solution;
        ctx.poisson_demag.periodic_workspace =
            new PeriodicPoissonReducedWorkspace(
                *static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.periodic_matrix));
        ctx.poisson_demag.periodic_reduced_ready = true;
        return true;
    } catch (const std::exception &ex) {
        error = std::string("Periodic Poisson reduced-system initialization failed: ") + ex.what();
    } catch (...) {
        error = "Periodic Poisson reduced-system initialization failed with an unknown error";
    }
    destroy_demag_periodic_poisson_reduction(ctx);
    return false;
}

void destroy_demag_periodic_poisson_reduction(Context &ctx)
{
    delete static_cast<PeriodicPoissonReducedWorkspace *>(ctx.poisson_demag.periodic_workspace);
    ctx.poisson_demag.periodic_workspace = nullptr;
    delete static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.periodic_matrix);
    ctx.poisson_demag.periodic_matrix = nullptr;
    delete static_cast<mfem::Vector *>(ctx.poisson_demag.periodic_rhs);
    ctx.poisson_demag.periodic_rhs = nullptr;
    delete static_cast<mfem::Vector *>(ctx.poisson_demag.periodic_solution);
    ctx.poisson_demag.periodic_solution = nullptr;
    ctx.poisson_demag.periodic_potential_reduced_dof.clear();
    ctx.poisson_demag.periodic_potential_reduced_dof_count = 0;
    ctx.poisson_demag.periodic_reduced_ready = false;
}

bool solve_demag_periodic_poisson_reduced(
    Context &ctx,
    const mfem::Vector &rhs,
    mfem::Vector *&full_solution,
    uint64_t &solve_wall_time_ns,
    std::string &error)
{
    full_solution = nullptr;
    solve_wall_time_ns = 0;
    auto *rhs_p = static_cast<mfem::Vector *>(ctx.poisson_demag.periodic_rhs);
    auto *x_p = static_cast<mfem::Vector *>(ctx.poisson_demag.periodic_solution);
    auto *periodic_workspace =
        static_cast<PeriodicPoissonReducedWorkspace *>(ctx.poisson_demag.periodic_workspace);
    if (ctx.poisson_demag.periodic_matrix == nullptr ||
        rhs_p == nullptr ||
        x_p == nullptr ||
        periodic_workspace == nullptr) {
        error = "Periodic Poisson reduced system is not properly initialised";
        return false;
    }

    const auto solve_wall_start = FemSteadyClock::now();
    reduce_vector_by_periodic_classes(ctx, rhs, *rhs_p);
    // Eliminated (essential) rows of P^T A P carry the prescribed value 0;
    // the device path zeroes the same reduced classes.
    const auto &dof_map = ctx.poisson_demag.periodic_potential_reduced_dof;
    for (const int tdof : ctx.poisson_demag.ess_tdof_list) {
        if (tdof < 0 || static_cast<size_t>(tdof) >= dof_map.size()) {
            error = "Periodic Poisson essential potential DOF is out of range";
            return false;
        }
        (*rhs_p)[static_cast<int>(dof_map[static_cast<size_t>(tdof)])] = 0.0;
    }

    const double rel_tol = ctx.demag.solver.relative_tolerance > 0.0
                               ? ctx.demag.solver.relative_tolerance
                               : 1e-10;
    const int max_iter = ctx.demag.solver.max_iterations > 0
                             ? static_cast<int>(ctx.demag.solver.max_iterations)
                             : 1000;
    const double abs_tol =
        ctx.demag.solver.has_absolute_tolerance &&
        ctx.demag.solver.absolute_tolerance > 0.0
            ? ctx.demag.solver.absolute_tolerance
            : 0.0;
    periodic_workspace->configure(
        certification_solver_tolerance(rel_tol), abs_tol, max_iter);
    ctx.poisson_demag.last_setup_wall_time_ns = 0;
    ctx.poisson_demag.last_solver_setup_reused = true;
    const bool used_cached_solution = periodic_workspace->x_p_contains_solution;
    if (!used_cached_solution) {
        *x_p = 0.0;
        ctx.poisson_demag.fresh_zero_guess_count += 1;
        ctx.poisson_demag.fresh_zero_guess_count_current_step += 1;
    } else {
        periodic_workspace->accepted_solution_backup = *x_p;
    }
    const auto rollback_rejected_candidate = [&]() {
        if (used_cached_solution) {
            *x_p = periodic_workspace->accepted_solution_backup;
        } else {
            *x_p = 0.0;
        }
        periodic_workspace->x_p_contains_solution = used_cached_solution;
    };
    const auto solver_apply_wall_start = FemSteadyClock::now();
    try {
        periodic_workspace->solver.Mult(*rhs_p, *x_p);
    } catch (const std::exception &ex) {
        ctx.poisson_demag.last_solver_apply_wall_time_ns =
            elapsed_ns(solver_apply_wall_start);
        rollback_rejected_candidate();
        error = std::string("Periodic Poisson solver apply failed: ") + ex.what();
        return false;
    } catch (...) {
        ctx.poisson_demag.last_solver_apply_wall_time_ns =
            elapsed_ns(solver_apply_wall_start);
        rollback_rejected_candidate();
        error = "Periodic Poisson solver apply failed with an unknown error";
        return false;
    }
    ctx.poisson_demag.last_solver_apply_wall_time_ns =
        elapsed_ns(solver_apply_wall_start);
    const int iterations = periodic_workspace->solver.GetNumIterations();
    auto *periodic_matrix =
        static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.periodic_matrix);
    mfem::Vector &residual = periodic_workspace->residual;
    try {
        periodic_matrix->Mult(*x_p, residual);
        residual -= *rhs_p;
    } catch (const std::exception &ex) {
        rollback_rejected_candidate();
        error = std::string("Periodic Poisson residual certification failed: ") + ex.what();
        return false;
    } catch (...) {
        rollback_rejected_candidate();
        error = "Periodic Poisson residual certification failed with an unknown error";
        return false;
    }
    const double absolute_residual = residual.Norml2();
    const double rhs_norm = rhs_p->Norml2();
    const double relative_residual = rhs_norm > 0.0
        ? absolute_residual / rhs_norm
        : absolute_residual;
    ctx.poisson_demag.last_iterations = iterations;
    ctx.poisson_demag.last_residual = relative_residual;

    DemagLinearSolveResult result;
    result.solver_kind = "cpu_poisson_periodic/cg";
    result.solver_reported_converged = periodic_workspace->solver.GetConverged();
    result.iterations = iterations;
    result.relative_residual = relative_residual;
    result.has_absolute_residual = true;
    result.absolute_residual = absolute_residual;
    result.relative_tolerance = rel_tol;
    result.has_absolute_tolerance = abs_tol > 0.0;
    result.absolute_tolerance = abs_tol;
    result.max_iterations = static_cast<uint32_t>(max_iter);
    if (!validate_demag_linear_solve_result(result, error)) {
        rollback_rejected_candidate();
        return false;
    }

    mfem::Vector &lifted_solution = periodic_workspace->full_solution;
    lift_vector_by_periodic_classes(ctx, *x_p, lifted_solution);
    periodic_workspace->x_p_contains_solution = true;
    solve_wall_time_ns = elapsed_ns(solve_wall_start);
    full_solution = &lifted_solution;
    return true;
}
#endif

} // namespace fullmag::fem
