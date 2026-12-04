#pragma once

#include "core/fem_mesh.hpp"
#include "fullmag_fem_mtj_transport.h"

#include <cstdint>
#include <string>
#include <vector>

namespace fullmag::fem::transport {

struct TunnelBarrierRobinSolution {
    std::vector<double> potential_v;
    double current_a = 0.0;
    double mean_delta_phi_v = 0.0;
    double max_abs_delta_phi_v = 0.0;
    double resistance_ohm = 0.0;
    double terminal_current_a = 0.0;
    double flux_balance_rel_error = 0.0;
    double final_residual_norm = 0.0;
    uint32_t newton_iterations = 0u;
    uint32_t linear_iterations_total = 0u;
    bool converged = false;
    std::string resolved_solver;
};

/*
 * Milestone 2.2a standalone FEM CPU broken-H1 Robin steady charge oracle
 * (`fem_charge_tunnel_broken_h1_robin.v1` / `fem_charge_tunnel_robin_hypre_cpu_v1`).
 *
 * Solves -div(sigma grad Phi) = 0 on split subdomain-P1 H1 space with nonlinear
 * Brinkman-Dynes-Rowell tunnel jump J = g(theta, dPhi) * dPhi (dPhi = Phi- - Phi+)
 * on coincident paired facets via Picard SPD initialization and damped Newton-Raphson
 * using hypre PCG + BoomerAMG without CPU/PETSc/serial fallback.
 */
bool solve_tunnel_barrier_robin_cpu(
    const fullmag_fem_tunnel_robin_problem_v1 &problem,
    const FemMeshRuntimeState &mesh_state,
    TunnelBarrierRobinSolution &out,
    std::string &error,
    int *error_code_out = nullptr);

} // namespace fullmag::fem::transport
