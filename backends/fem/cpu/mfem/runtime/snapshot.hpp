#pragma once

#include "fullmag_fem.h"

#include <string>

namespace fullmag::fem {

struct Context;

/*
 * Capture native FEM scalar statistics and fill a public step-stats snapshot.
 *
 * This runtime path synchronizes the current magnetization to host, evaluates
 * the active effective-field stack without advancing time, computes the current
 * LLG/direct-torque RHS magnitude, fills common energy/field/torque metrics,
 * and records phase timings for the snapshot call.
 *
 * It does not own steady-state integration, state I/O primitives, common step
 * metrics, or field-refresh policy.
 *
 * accept_converged_demag_guess lets the CPU Fredkin-Koehler solver keep the
 * stored potentials when they already meet the solver tolerance, so a refresh
 * at an accepted state reproduces its field. Minimizers snapshot trial states
 * and must not request the extra residual evaluation.
 */
#if FULLMAG_HAS_MFEM_STACK
bool context_static_field_probe_mfem(
    Context &ctx,
    fullmag_fem_step_stats &stats,
    std::string &error);

bool context_snapshot_stats_mfem(
    Context &ctx,
    fullmag_fem_step_stats &stats,
    std::string &error,
    bool accept_converged_demag_guess = false);
#endif

} // namespace fullmag::fem
