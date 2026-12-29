#pragma once

#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;
struct PhaseTimings;

#if FULLMAG_HAS_MFEM_STACK
/*
 * Compute one Fredkin-Koehler FEM/BEM demag field.
 *
 * This module owns active Fredkin-Koehler solve orchestration across the
 * extracted FEM/BEM leaf modules.
 * The active MFEM path solves the Neumann volume potential u1, applies the dense
 * BEM boundary operator for u2 boundary data, solves the Dirichlet correction,
 * recovers H_demag, and reports energy using the common demag convention.
 * It does not extract surfaces, assemble dense BEM operators, own sparse solver internals, define boundary-value helpers, own workspace lifecycle, or compute energy formula.
 *
 * accept_converged_initial_guess lets a refresh at an unchanged magnetization
 * keep the stored u1 and u2. It is ignored when a fresh initial guess is due.
 */
bool context_compute_demag_fem_bem(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_demag_xyz,
    double &demag_energy,
    bool allow_interrupt,
    PhaseTimings *timings,
    std::string &error,
    bool accept_converged_initial_guess = false);
#endif

} // namespace fullmag::fem
