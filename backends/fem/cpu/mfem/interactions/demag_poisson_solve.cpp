/*
 * Poisson demag solve orchestration source contract.
 *
 * This source owns one-call Poisson-demag assemble/solve/recover orchestration,
 * interrupt checkpoints, cache refresh integration, and phase timing
 * accumulation. It does not own RHS coefficient definitions, boundary operator construction, Hypre workspace internals, recovery kernels, energy formulas, or telemetry formatting.
 */

#include "cpu/mfem/interactions/demag_poisson_solve.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/demag_poisson_field.hpp"
#include "cpu/mfem/interactions/demag_poisson_hypre.hpp"
#include "cpu/mfem/interactions/demag_poisson_periodic.hpp"
#include "cpu/mfem/interactions/demag_poisson_tie.hpp"
#include "cpu/mfem/interactions/demag_poisson_recovery.hpp"
#include "cpu/mfem/interactions/demag_poisson_rhs.hpp"
#include "cpu/mfem/interactions/demag_poisson_telemetry.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"
#include "cpu/mfem/runtime/phase_timings.hpp"
#include "fem_common.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <string>
#include <vector>

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
namespace {

void debug_checkpoint(const char *stage)
{
    static const bool enabled = debug_startup_env_enabled();
    if (!enabled) {
        return;
    }
    std::fprintf(stderr, "[fullmag_fem][debug] %s\n", stage);
    std::fflush(stderr);
}

} // namespace

bool context_compute_demag_poisson(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_demag_xyz,
    double &demag_energy,
    bool allow_interrupt,
    PhaseTimings *timings,
    std::string &error)
{
    if (!demag_poisson_operator_dependencies_current(ctx, error)) {
        return false;
    }
    if (!ctx.poisson_demag.ready) {
        error = "Poisson demag requested before initialization";
        return false;
    }
    debug_checkpoint("context_compute_demag_poisson:enter");
    const uint64_t demag_call_index = ++ctx.demag.call_count;

    const auto assemble_wall_start = FemSteadyClock::now();
    mfem::Vector *rhs = nullptr;
    debug_checkpoint("context_compute_demag_poisson:assemble_rhs_enter");
    if (!assemble_demag_poisson_rhs(ctx, m_xyz, rhs, error)) {
        return false;
    }
    debug_checkpoint("context_compute_demag_poisson:assemble_rhs_done");
    if (rhs == nullptr) {
        error = "Poisson RHS assembly returned a null RHS vector";
        return false;
    }
    ++ctx.poisson_demag.operator_lifecycle.apply_count;
    if (ctx.poisson_demag.operator_lifecycle.apply_count > 1u) {
        ++ctx.poisson_demag.operator_lifecycle.reuse_count;
    }
    const uint64_t assemble_wall_time_ns = elapsed_ns(assemble_wall_start);
    if (allow_interrupt && poll_interrupt(ctx)) {
        return false;
    }

    if (demag_periodic_poisson_reduction_requested(ctx) &&
        ctx.poisson_demag.periodic_reduced_ready) {
        mfem::Vector *full_solution = nullptr;
        uint64_t solve_wall_time_ns_pbc = 0;
        if (!solve_demag_periodic_poisson_reduced(
                ctx,
                *rhs,
                full_solution,
                solve_wall_time_ns_pbc,
                error)) {
            return false;
        }
        if (full_solution == nullptr) {
            error = "Periodic Poisson reduced solve returned a null lifted solution";
            return false;
        }

        debug_checkpoint("context_compute_demag_poisson:solve_done");
        if (allow_interrupt && poll_interrupt(ctx)) {
            return false;
        }

        uint64_t energy_wall_time_ns_pbc = 0;
        const auto recover_wall_start_pbc = FemSteadyClock::now();
        debug_checkpoint("context_compute_demag_poisson:recover_enter");
        if (!recover_demag_poisson_field(
                ctx,
                *full_solution,
                h_demag_xyz,
                demag_energy,
                m_xyz,
                &energy_wall_time_ns_pbc,
                error,
                nullptr)) {
            return false;
        }
        const uint64_t recover_total_wall_time_ns_pbc = elapsed_ns(recover_wall_start_pbc);
        const uint64_t recover_wall_time_ns_pbc =
            recover_total_wall_time_ns_pbc > energy_wall_time_ns_pbc
                ? recover_total_wall_time_ns_pbc - energy_wall_time_ns_pbc
                : 0;
        debug_checkpoint("context_compute_demag_poisson:recover_done");

        // NOTE: finalize_demag_poisson_recovered_field is already called inside
        // recover_demag_poisson_field — no duplicate call needed here.

        if (allow_interrupt && poll_interrupt(ctx)) {
            return false;
        }

        auto *gf_potential_pbc =
            static_cast<mfem::GridFunction *>(ctx.poisson_demag.gf_potential);
        gf_potential_pbc->SetFromTrueDofs(*full_solution);

        log_demag_poisson_call_profile(
            ctx,
            demag_call_index,
            assemble_wall_time_ns,
            solve_wall_time_ns_pbc,
            recover_wall_time_ns_pbc,
            energy_wall_time_ns_pbc);
        accumulate_demag_poisson_phase_timings(
            timings != nullptr ? &timings->demag : nullptr,
            assemble_wall_time_ns,
            solve_wall_time_ns_pbc,
            ctx.poisson_demag.last_setup_wall_time_ns,
            ctx.poisson_demag.last_solver_apply_wall_time_ns,
            ctx.poisson_demag.last_solver_setup_reused,
            recover_wall_time_ns_pbc,
            energy_wall_time_ns_pbc);
        ctx.poisson_demag.solves_current_step += 1;
        note_successful_demag_linear_iterations(ctx.poisson_demag,
            static_cast<uint64_t>(std::max(0, ctx.poisson_demag.last_iterations)));
        return true;
    }

    if (demag_scalar_potential_tie_reduction_requested(ctx) &&
        ctx.poisson_demag.tie_reduced_ready) {
        mfem::Vector *full_solution = nullptr;
        uint64_t solve_wall_time_ns_tie = 0;
        if (!solve_demag_tie_poisson_reduced(
                ctx,
                *rhs,
                full_solution,
                solve_wall_time_ns_tie,
                error)) {
            return false;
        }
        if (full_solution == nullptr) {
            error = "Scalar-potential tie Poisson reduced solve returned a null lifted solution";
            return false;
        }

        debug_checkpoint("context_compute_demag_poisson:tie_solve_done");
        if (allow_interrupt && poll_interrupt(ctx)) {
            return false;
        }

        uint64_t energy_wall_time_ns_tie = 0;
        const auto recover_wall_start_tie = FemSteadyClock::now();
        debug_checkpoint("context_compute_demag_poisson:tie_recover_enter");
        if (!recover_demag_poisson_field(
                ctx,
                *full_solution,
                h_demag_xyz,
                demag_energy,
                m_xyz,
                &energy_wall_time_ns_tie,
                error,
                rhs)) {
            return false;
        }
        const uint64_t recover_total_wall_time_ns_tie = elapsed_ns(recover_wall_start_tie);
        const uint64_t recover_wall_time_ns_tie =
            recover_total_wall_time_ns_tie > energy_wall_time_ns_tie
                ? recover_total_wall_time_ns_tie - energy_wall_time_ns_tie
                : 0;
        debug_checkpoint("context_compute_demag_poisson:tie_recover_done");

        if (allow_interrupt && poll_interrupt(ctx)) {
            return false;
        }

        auto *gf_potential_tie =
            static_cast<mfem::GridFunction *>(ctx.poisson_demag.gf_potential);
        gf_potential_tie->SetFromTrueDofs(*full_solution);

        log_demag_poisson_call_profile(
            ctx,
            demag_call_index,
            assemble_wall_time_ns,
            solve_wall_time_ns_tie,
            recover_wall_time_ns_tie,
            energy_wall_time_ns_tie);
        accumulate_demag_poisson_phase_timings(
            timings != nullptr ? &timings->demag : nullptr,
            assemble_wall_time_ns,
            solve_wall_time_ns_tie,
            ctx.poisson_demag.last_setup_wall_time_ns,
            ctx.poisson_demag.last_solver_apply_wall_time_ns,
            ctx.poisson_demag.last_solver_setup_reused,
            recover_wall_time_ns_tie,
            energy_wall_time_ns_tie);
        ctx.poisson_demag.solves_current_step += 1;
        note_successful_demag_linear_iterations(ctx.poisson_demag,
            static_cast<uint64_t>(std::max(0, ctx.poisson_demag.last_iterations)));
        return true;
    }

    auto *gf_potential = static_cast<mfem::GridFunction *>(ctx.poisson_demag.gf_potential);
    auto *fes = static_cast<mfem::FiniteElementSpace *>(ctx.poisson_demag.potential_fes);
    auto *solution = static_cast<mfem::Vector *>(ctx.poisson_demag.solution_vec);
    if (gf_potential == nullptr || fes == nullptr || solution == nullptr) {
        error = "Poisson solution workspace is null during non-PBC demag solve";
        return false;
    }
    solution->SetSize(fes->GetTrueVSize());
    if (!demag_poisson_hypre_has_warm_start(ctx)) {
        gf_potential->GetTrueDofs(*solution);
    }

    const auto solve_wall_start = FemSteadyClock::now();
    debug_checkpoint("context_compute_demag_poisson:solve_enter_hypre");
    const mfem::Vector *solved_solution = nullptr;
    if (!solve_demag_poisson_hypre(ctx, *rhs, *solution, solved_solution, error)) {
        return false;
    }
    if (solved_solution == nullptr) {
        error = "Poisson Hypre solve returned a null solved vector";
        return false;
    }
    debug_checkpoint("context_compute_demag_poisson:solve_done_hypre");
    const uint64_t solve_wall_time_ns = elapsed_ns(solve_wall_start);
    debug_checkpoint("context_compute_demag_poisson:solve_done");
    if (allow_interrupt && poll_interrupt(ctx)) {
        return false;
    }

    uint64_t energy_wall_time_ns = 0;
    const auto recover_wall_start = FemSteadyClock::now();
    debug_checkpoint("context_compute_demag_poisson:recover_enter");
    if (!recover_demag_poisson_field(
            ctx,
            *solved_solution,
            h_demag_xyz,
            demag_energy,
            m_xyz,
            &energy_wall_time_ns,
            error,
            rhs)) {
        return false;
    }
    const uint64_t recover_total_wall_time_ns = elapsed_ns(recover_wall_start);
    const uint64_t recover_wall_time_ns =
        recover_total_wall_time_ns > energy_wall_time_ns
            ? recover_total_wall_time_ns - energy_wall_time_ns
            : 0;
    debug_checkpoint("context_compute_demag_poisson:recover_done");
    if (allow_interrupt && poll_interrupt(ctx)) {
        return false;
    }

    gf_potential->SetFromTrueDofs(*solved_solution);
    log_demag_poisson_call_profile(
        ctx,
        demag_call_index,
        assemble_wall_time_ns,
        solve_wall_time_ns,
        recover_wall_time_ns,
        energy_wall_time_ns);
    accumulate_demag_poisson_phase_timings(
        timings != nullptr ? &timings->demag : nullptr,
        assemble_wall_time_ns,
        solve_wall_time_ns,
        ctx.poisson_demag.last_setup_wall_time_ns,
        ctx.poisson_demag.last_solver_apply_wall_time_ns,
        ctx.poisson_demag.last_solver_setup_reused,
        recover_wall_time_ns,
        energy_wall_time_ns);
    ctx.poisson_demag.solves_current_step += 1;
    note_successful_demag_linear_iterations(ctx.poisson_demag,
        static_cast<uint64_t>(std::max(0, ctx.poisson_demag.last_iterations)));

    return true;
}
#endif

} // namespace fullmag::fem
