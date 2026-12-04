#include "fullmag_fem_mtj_transport.h"

#include "core/fem_mesh.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "cpu/mfem/transport/tunnel_barrier_robin.hpp"

#include <algorithm>
#include <cstdint>
#include <cstring>
#include <string>

void fullmag_fem_set_global_error(const std::string &message);
void fullmag_fem_clear_global_error();

namespace {

void write_error_message(char *buf, size_t len, const std::string &msg)
{
    if (buf == nullptr || len == 0u) {
        return;
    }
    const size_t copy_len = std::min(msg.size(), len - 1u);
    if (copy_len > 0u) {
        std::memcpy(buf, msg.data(), copy_len);
    }
    buf[copy_len] = '\0';
}

int fail_with(
    char *error,
    size_t error_len,
    int code,
    const std::string &msg)
{
    write_error_message(error, error_len, msg);
    fullmag_fem_set_global_error(msg);
    return code;
}

} // namespace

extern "C" {

int fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(
    const fullmag_fem_tunnel_robin_problem_v1 *problem,
    fullmag_fem_tunnel_robin_result_v1 *result,
    char *error,
    size_t error_len)
{
    fullmag_fem_clear_global_error();
    write_error_message(error, error_len, std::string());

    if (problem == nullptr) {
        return fail_with(
            error,
            error_len,
            FULLMAG_FEM_ERR_INVALID,
            "fullmag_fem_mtj_tunnel_robin_solve_cpu_v1 received null problem pointer");
    }
    if (result == nullptr) {
        return fail_with(
            error,
            error_len,
            FULLMAG_FEM_ERR_INVALID,
            "fullmag_fem_mtj_tunnel_robin_solve_cpu_v1 received null result pointer");
    }

    std::string msg;
    if (!fullmag::fem::validate_mtj_abi_prefix_v1(
            problem->prefix,
            FULLMAG_FEM_TUNNEL_ROBIN_PROBLEM_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_fem_tunnel_robin_problem_v1",
            msg)) {
        return fail_with(error, error_len, FULLMAG_FEM_ERR_INVALID, msg);
    }
    if (!fullmag::fem::validate_mtj_abi_prefix_v1(
            result->prefix,
            FULLMAG_FEM_TUNNEL_ROBIN_RESULT_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_fem_tunnel_robin_result_v1",
            msg)) {
        return fail_with(error, error_len, FULLMAG_FEM_ERR_INVALID, msg);
    }
    if (problem->barrier == nullptr) {
        return fail_with(
            error,
            error_len,
            FULLMAG_FEM_ERR_INVALID,
            "fullmag_fem_tunnel_robin_problem_v1.barrier is null");
    }
    if (!fullmag::fem::validate_mtj_abi_prefix_v1(
            problem->barrier->prefix,
            FULLMAG_MTJ_TUNNEL_BARRIER_DESC_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_mtj_tunnel_barrier_desc_v1",
            msg)) {
        return fail_with(error, error_len, FULLMAG_FEM_ERR_INVALID, msg);
    }
    if (problem->mesh == nullptr) {
        return fail_with(
            error,
            error_len,
            FULLMAG_FEM_ERR_INVALID,
            "fullmag_fem_tunnel_robin_problem_v1.mesh is null");
    }
    if (result->potential_out == nullptr && problem->node_count > 0u) {
        return fail_with(
            error,
            error_len,
            FULLMAG_FEM_ERR_INVALID,
            "fullmag_fem_tunnel_robin_result_v1.potential_out is null");
    }

    fullmag::fem::FemMeshRuntimeState mesh_state;
    if (!fullmag::fem::import_mesh_descriptor(*problem->mesh, mesh_state, msg)) {
        return fail_with(error, error_len, FULLMAG_FEM_ERR_INVALID, msg);
    }

    fullmag::fem::transport::TunnelBarrierRobinSolution sol;
    int err_code = FULLMAG_FEM_OK;
    if (!fullmag::fem::transport::solve_tunnel_barrier_robin_cpu(
            *problem, mesh_state, sol, msg, &err_code)) {
        return fail_with(
            error,
            error_len,
            err_code == FULLMAG_FEM_OK ? FULLMAG_FEM_ERR_INTERNAL : err_code,
            msg);
    }

    if (sol.potential_v.size() != static_cast<size_t>(problem->node_count)) {
        return fail_with(
            error,
            error_len,
            FULLMAG_FEM_ERR_INTERNAL,
            "tunnel Robin solver output potential size mismatch");
    }
    if (!sol.potential_v.empty()) {
        std::memcpy(
            result->potential_out,
            sol.potential_v.data(),
            sol.potential_v.size() * sizeof(double));
    }
    result->current_a = sol.current_a;
    result->mean_delta_phi_v = sol.mean_delta_phi_v;
    result->max_abs_delta_phi_v = sol.max_abs_delta_phi_v;
    result->resistance_ohm = sol.resistance_ohm;
    result->terminal_current_a = sol.terminal_current_a;
    result->flux_balance_rel_error = sol.flux_balance_rel_error;
    result->final_residual_norm = sol.final_residual_norm;
    result->newton_iterations = sol.newton_iterations;
    result->linear_iterations_total = sol.linear_iterations_total;
    result->converged = sol.converged ? 1u : 0u;
    result->reserved0 = 0u;
    std::memset(result->resolved_solver, 0, sizeof(result->resolved_solver));
    const size_t solver_copy = std::min(
        sol.resolved_solver.size(),
        sizeof(result->resolved_solver) - 1u);
    if (solver_copy > 0u) {
        std::memcpy(result->resolved_solver, sol.resolved_solver.data(), solver_copy);
    }

    return FULLMAG_FEM_OK;
}

} // extern "C"
