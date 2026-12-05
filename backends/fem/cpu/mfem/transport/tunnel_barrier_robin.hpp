#pragma once

#include "cpu/mfem/interactions/interface_stt.hpp"
#include "cpu/mfem/transport/mtj_circuit_bridge.hpp"
#include "fullmag_fem_mtj_transport.h"

#include <array>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace fullmag::fem {
struct Context;
struct FemMeshRuntimeState;
} // namespace fullmag::fem

namespace fullmag::fem::transport {

struct TunnelBarrierRobinSession;
struct GpuTunnelTransportState;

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
 * Opaque persistent FEM CPU state for broken-H1 subdomain-P1 Robin tunnel transport
 * (`fem_charge_tunnel_broken_h1_robin.v1`), dynamic BarrierVoltageView updates,
 * breakdown monitoring, and coupled InterfaceCppSTT assembly (`interface_stt`).
 */
struct TunnelTransportRuntimeState {
    bool enabled = false;
    bool interface_stt_enabled = false;
    bool vcma_bound = false;
    bool has_valid_solution = false;
    bool unit_potential_valid = false;
    bool breakdown_triggered = false;
    bool last_converged = false;
    fullmag_mtj_tunnel_barrier_desc_v1 barrier{};
    double minus_terminal_potential_v = 0.0;
    double plus_terminal_potential_v = 0.0;
    double linear_rel_tol = 1.0e-12;
    double newton_rel_tol = 1.0e-10;
    uint32_t linear_max_iters = 2000u;
    uint32_t newton_max_iters = 30u;
    uint32_t last_newton_iterations = 0u;
    uint32_t last_linear_iterations = 0u;
    uint64_t solve_count = 0u;
    uint64_t cache_hit_count = 0u;
    uint64_t breakdown_warning_count = 0u;
    double current_a = 0.0;
    double terminal_current_a = 0.0;
    double mean_delta_phi_v = 0.0;
    double max_abs_delta_phi_v = 0.0;
    double resistance_ohm = 0.0;
    double breakdown_ratio = 0.0;
    double flux_balance_rel_error = 0.0;
    double unit_current_a = 0.0;
    double unit_terminal_current_a = 0.0;
    double unit_mean_delta_phi_v = 0.0;
    double unit_max_abs_delta_phi_v = 0.0;
    double unit_resistance_ohm = 0.0;
    double unit_flux_balance_rel_error = 0.0;
    double r_p_ref_4t_ohm = 0.0;
    double last_stage_time_s = 0.0;
    bool circuit_enabled = false;
    bool oersted_enabled = false;
    uint32_t oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
    std::string resolved_solver;
    std::vector<double> potential_v;
    std::vector<double> unit_potential_v;
    std::vector<double> delta_phi_per_facet;
    std::vector<double> unit_delta_phi_per_facet;
    std::vector<double> vcma_delta_phi_buffer;
    std::vector<uint32_t> vcma_facet_to_barrier_facet;
    std::vector<uint32_t> barrier_node_indices;
    std::vector<double> refresh_ref_m;
    std::vector<double> field_line_h_basis_xyz;
    std::vector<double> oersted_h_xyz;
    InterfaceSttRuntimeState stt{};
    std::shared_ptr<MtjCircuitBridge> circuit;
    std::shared_ptr<TunnelBarrierRobinSession> session;
    std::shared_ptr<GpuTunnelTransportState> gpu;
};

/*
 * Milestone 2.2a/2.2c FEM CPU steady broken-H1 Robin tunnel charge solver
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
    int *error_code_out = nullptr,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *volumetric = nullptr);

bool configure_tunnel_transport(
    Context &ctx,
    const fullmag_fem_mtj_tunnel_transport_config_v1 *config,
    std::string &error,
    int *error_code_out = nullptr,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *volumetric = nullptr);

bool configure_tunnel_circuit(
    Context &ctx,
    const fullmag_fem_mtj_circuit_config_v1 *config,
    std::string &error,
    int *error_code_out = nullptr);

bool evaluate_tunnel_transport_stage(
    Context &ctx,
    const std::vector<double> &m_xyz,
    double evaluation_time_s,
    uint64_t stage_identity,
    std::string &error);

void commit_tunnel_transport_accepted_step(
    Context &ctx,
    double t_n,
    double dt) noexcept;

void add_tunnel_transport_oersted_field(
    const Context &ctx,
    std::vector<double> &h_eff_xyz) noexcept;

bool query_tunnel_electrical_observables(
    const Context &ctx,
    fullmag_mtj_circuit_stage_state_v1 *out_stage_state,
    fullmag_mtj_electrical_observables_v1 *out_observables,
    double *out_r_p_ref_ohm,
    std::string &error);

} // namespace fullmag::fem::transport

namespace fullmag::fem {
using transport::TunnelTransportRuntimeState;
using transport::configure_tunnel_transport;
using transport::configure_tunnel_circuit;
using transport::evaluate_tunnel_transport_stage;
using transport::commit_tunnel_transport_accepted_step;
using transport::add_tunnel_transport_oersted_field;
using transport::query_tunnel_electrical_observables;
} // namespace fullmag::fem
