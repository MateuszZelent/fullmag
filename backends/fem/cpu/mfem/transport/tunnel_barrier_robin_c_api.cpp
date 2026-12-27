#include "fullmag_fem_mtj_transport.h"

#include "backend_handle.hpp"
#include "context.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "cpu/mfem/transport/tunnel_barrier_robin.hpp"
#include "gpu/cuda/transport/tunnel_barrier_robin_gpu.hpp"

#include <algorithm>
#include <cstdint>
#include <cstring>
#include <string>

void fullmag_fem_set_global_error(const std::string &message);
void fullmag_fem_clear_global_error();
void fullmag_fem_set_handle_error(fullmag_fem_backend *handle, const std::string &message);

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

int solve_tunnel_robin_cpu_impl(
    const char *fn_name,
    uint64_t known_features,
    const fullmag_fem_tunnel_robin_problem_v1 *problem,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *volumetric,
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
            std::string(fn_name) + " received null problem pointer");
    }
    if (result == nullptr) {
        return fail_with(
            error,
            error_len,
            FULLMAG_FEM_ERR_INVALID,
            std::string(fn_name) + " received null result pointer");
    }

    std::string msg;
    if (!fullmag::fem::validate_mtj_abi_prefix_v1(
            problem->prefix,
            FULLMAG_FEM_TUNNEL_ROBIN_PROBLEM_V1_MIN_SIZE_V1,
            known_features,
            "fullmag_fem_tunnel_robin_problem_v1",
            msg)) {
        return fail_with(error, error_len, FULLMAG_FEM_ERR_INVALID, msg);
    }
    if (!fullmag::fem::validate_mtj_abi_prefix_v1(
            result->prefix,
            FULLMAG_FEM_TUNNEL_ROBIN_RESULT_V1_MIN_SIZE_V1,
            known_features,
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
            known_features,
            "fullmag_mtj_tunnel_barrier_desc_v1",
            msg)) {
        return fail_with(error, error_len, FULLMAG_FEM_ERR_INVALID, msg);
    }
    if (problem->barrier->barrier_formulation == FULLMAG_MTJ_BARRIER_VOLUMETRIC_SIGMA) {
        if (volumetric == nullptr) {
            return fail_with(
                error,
                error_len,
                FULLMAG_FEM_ERR_INVALID,
                "barrier_formulation=volumetric_effective_sigma requires non-null volumetric descriptor via v2 ABI");
        }
        if (!fullmag::fem::validate_mtj_abi_prefix_v1(
                volumetric->prefix,
                FULLMAG_FEM_MTJ_VOLUMETRIC_BARRIER_DESC_V1_MIN_SIZE_V1,
                known_features,
                "fullmag_fem_mtj_volumetric_barrier_desc_v1",
                msg)) {
            return fail_with(error, error_len, FULLMAG_FEM_ERR_INVALID, msg);
        }
    } else if (volumetric != nullptr) {
        return fail_with(
            error,
            error_len,
            FULLMAG_FEM_ERR_INVALID,
            "volumetric descriptor must be null when barrier_formulation is broken_h1_robin");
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
    if (!fullmag::fem::require_linear_solver_geometry(*problem->mesh, msg) ||
        !fullmag::fem::import_mesh_descriptor(*problem->mesh, mesh_state, msg)) {
        return fail_with(error, error_len, FULLMAG_FEM_ERR_INVALID, msg);
    }

    fullmag::fem::transport::TunnelBarrierRobinSolution sol;
    int err_code = FULLMAG_FEM_OK;
    if (!fullmag::fem::transport::solve_tunnel_barrier_robin_cpu(
            *problem, mesh_state, sol, msg, &err_code, volumetric)) {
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

int fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(
    const fullmag_fem_tunnel_robin_problem_v1 *problem,
    fullmag_fem_tunnel_robin_result_v1 *result,
    char *error,
    size_t error_len)
{
    return solve_tunnel_robin_cpu_impl(
        "fullmag_fem_mtj_tunnel_robin_solve_cpu_v1",
        FULLMAG_MTJ_KNOWN_FEATURES_V1,
        problem,
        nullptr,
        result,
        error,
        error_len);
}

int fullmag_fem_mtj_tunnel_robin_solve_cpu_v2(
    const fullmag_fem_tunnel_robin_problem_v1 *problem,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *volumetric,
    fullmag_fem_tunnel_robin_result_v1 *result,
    char *error,
    size_t error_len)
{
    return solve_tunnel_robin_cpu_impl(
        "fullmag_fem_mtj_tunnel_robin_solve_cpu_v2",
        FULLMAG_MTJ_KNOWN_FEATURES_V2,
        problem,
        volumetric,
        result,
        error,
        error_len);
}

int fullmag_fem_mtj_configure_tunnel_transport_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_tunnel_transport_config_v1 *config)
{
    if ((config) &&
        fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    fullmag_fem_clear_global_error();
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_mtj_configure_tunnel_transport_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (config && handle->context.base_plan.fe_order == 2u) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support tunnel transport");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    handle->last_error.clear();

    std::string msg;
    if (config != nullptr &&
        !fullmag::fem::validate_mtj_abi_prefix_v1(
            config->prefix,
            FULLMAG_FEM_MTJ_TUNNEL_TRANSPORT_CONFIG_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_fem_mtj_tunnel_transport_config_v1",
            msg)) {
        fullmag_fem_set_handle_error(handle, msg);
        return FULLMAG_FEM_ERR_INVALID;
    }
    int err_code = FULLMAG_FEM_OK;
    if (!fullmag::fem::configure_tunnel_transport(handle->context, config, msg, &err_code, nullptr)) {
        const int code = (err_code == FULLMAG_FEM_OK) ? FULLMAG_FEM_ERR_INVALID : err_code;
        fullmag_fem_set_handle_error(handle, msg);
        return code;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_mtj_configure_tunnel_transport_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_tunnel_transport_config_v1 *config,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *volumetric)
{
    if ((config || volumetric) &&
        fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    fullmag_fem_clear_global_error();
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_mtj_configure_tunnel_transport_v2 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if ((config || volumetric) && handle->context.base_plan.fe_order == 2u) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support tunnel transport");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    handle->last_error.clear();

    std::string msg;
    if (config != nullptr) {
        if (!fullmag::fem::validate_mtj_abi_prefix_v1(
                config->prefix,
                FULLMAG_FEM_MTJ_TUNNEL_TRANSPORT_CONFIG_V1_MIN_SIZE_V1,
                FULLMAG_MTJ_KNOWN_FEATURES_V2,
                "fullmag_fem_mtj_tunnel_transport_config_v1",
                msg)) {
            fullmag_fem_set_handle_error(handle, msg);
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (config->barrier == nullptr) {
            fullmag_fem_set_handle_error(
                handle, "fullmag_fem_mtj_tunnel_transport_config_v1.barrier is null");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (!fullmag::fem::validate_mtj_abi_prefix_v1(
                config->barrier->prefix,
                FULLMAG_MTJ_TUNNEL_BARRIER_DESC_V1_MIN_SIZE_V1,
                FULLMAG_MTJ_KNOWN_FEATURES_V2,
                "fullmag_mtj_tunnel_barrier_desc_v1",
                msg)) {
            fullmag_fem_set_handle_error(handle, msg);
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (config->barrier->barrier_formulation == FULLMAG_MTJ_BARRIER_VOLUMETRIC_SIGMA) {
            if (volumetric == nullptr) {
                fullmag_fem_set_handle_error(
                    handle,
                    "barrier_formulation=volumetric_effective_sigma requires non-null volumetric descriptor");
                return FULLMAG_FEM_ERR_INVALID;
            }
            if (!fullmag::fem::validate_mtj_abi_prefix_v1(
                    volumetric->prefix,
                    FULLMAG_FEM_MTJ_VOLUMETRIC_BARRIER_DESC_V1_MIN_SIZE_V1,
                    FULLMAG_MTJ_KNOWN_FEATURES_V2,
                    "fullmag_fem_mtj_volumetric_barrier_desc_v1",
                    msg)) {
                fullmag_fem_set_handle_error(handle, msg);
                return FULLMAG_FEM_ERR_INVALID;
            }
        } else if (volumetric != nullptr) {
            fullmag_fem_set_handle_error(
                handle,
                "volumetric descriptor must be null when barrier_formulation is broken_h1_robin");
            return FULLMAG_FEM_ERR_INVALID;
        }
    } else if (volumetric != nullptr) {
        fullmag_fem_set_handle_error(
            handle, "volumetric descriptor must be null when disabling tunnel transport");
        return FULLMAG_FEM_ERR_INVALID;
    }

    int err_code = FULLMAG_FEM_OK;
    if (!fullmag::fem::configure_tunnel_transport(
            handle->context, config, msg, &err_code, volumetric)) {
        const int code = (err_code == FULLMAG_FEM_OK) ? FULLMAG_FEM_ERR_INVALID : err_code;
        fullmag_fem_set_handle_error(handle, msg);
        return code;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_mtj_query_tunnel_transport_state_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mtj_tunnel_transport_state_v1 *out_state)
{
    fullmag_fem_clear_global_error();
    if (handle == nullptr || out_state == nullptr) {
        const std::string msg =
            "fullmag_fem_mtj_query_tunnel_transport_state_v1 received null handle or out_state";
        if (handle != nullptr) {
            fullmag_fem_set_handle_error(handle, msg);
        } else {
            fullmag_fem_set_global_error(msg);
        }
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();

    std::string msg;
    if (!fullmag::fem::validate_mtj_abi_prefix_v1(
            out_state->prefix,
            FULLMAG_FEM_MTJ_TUNNEL_TRANSPORT_STATE_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V2,
            "fullmag_fem_mtj_tunnel_transport_state_v1",
            msg)) {
        fullmag_fem_set_handle_error(handle, msg);
        return FULLMAG_FEM_ERR_INVALID;
    }

    auto &ctx = handle->context;
    auto &tt = ctx.tunnel_transport;
    if (tt.enabled && tt.gpu != nullptr) {
        if (!fullmag::fem::gpu_tunnel_transport_sync_host_state(ctx, msg)) {
            fullmag_fem_set_handle_error(handle, msg);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    }
    out_state->enabled = tt.enabled ? 1u : 0u;
    out_state->interface_stt_enabled = (tt.enabled && tt.interface_stt_enabled) ? 1u : 0u;
    out_state->vcma_bound = (tt.enabled && tt.vcma_bound) ? 1u : 0u;
    out_state->breakdown_triggered = tt.breakdown_triggered ? 1u : 0u;
    out_state->last_converged = tt.last_converged ? 1u : 0u;
    out_state->last_newton_iterations = tt.last_newton_iterations;
    out_state->last_linear_iterations = tt.last_linear_iterations;
    out_state->reserved0 = 0u;
    out_state->solve_count = tt.solve_count;
    out_state->cache_hit_count = tt.cache_hit_count;
    out_state->breakdown_warning_count = tt.breakdown_warning_count;
    out_state->voltage_view_revision =
        tt.vcma_bound ? ctx.interfacial_anisotropy.barrier_voltage_view.revision : 0u;
    out_state->current_a = tt.current_a;
    out_state->terminal_current_a = tt.terminal_current_a;
    out_state->mean_delta_phi_v = tt.mean_delta_phi_v;
    out_state->max_abs_delta_phi_v = tt.max_abs_delta_phi_v;
    out_state->resistance_ohm = tt.resistance_ohm;
    out_state->breakdown_ratio = tt.breakdown_ratio;
    out_state->flux_balance_rel_error = tt.flux_balance_rel_error;
    out_state->max_stt_torque_per_s = tt.stt.max_torque_per_s;
    std::memset(out_state->resolved_solver, 0, sizeof(out_state->resolved_solver));
    const size_t solver_copy = std::min(
        tt.resolved_solver.size(),
        sizeof(out_state->resolved_solver) - 1u);
    if (solver_copy > 0u) {
        std::memcpy(out_state->resolved_solver, tt.resolved_solver.data(), solver_copy);
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_mtj_copy_tunnel_potential_v1(
    fullmag_fem_backend *handle,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_delta_phi_per_facet,
    uint64_t facet_len)
{
    fullmag_fem_clear_global_error();
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_mtj_copy_tunnel_potential_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();

    auto &tt = handle->context.tunnel_transport;
    if (!tt.enabled) {
        fullmag_fem_set_handle_error(
            handle, "tunnel_transport is not enabled on this FEM backend");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (tt.gpu != nullptr) {
        std::string msg;
        if (!fullmag::fem::gpu_tunnel_transport_copy_potential_to_host(
                handle->context,
                out_potential_v,
                potential_len,
                out_delta_phi_per_facet,
                facet_len,
                msg)) {
            fullmag_fem_set_handle_error(handle, msg);
            return FULLMAG_FEM_ERR_INVALID;
        }
        return FULLMAG_FEM_OK;
    }
    if (out_potential_v != nullptr) {
        if (potential_len != tt.potential_v.size()) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_mtj_copy_tunnel_potential_v1 potential_len mismatch");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (!tt.potential_v.empty()) {
            std::memcpy(
                out_potential_v,
                tt.potential_v.data(),
                tt.potential_v.size() * sizeof(double));
        }
    }
    if (out_delta_phi_per_facet != nullptr) {
        if (facet_len != tt.delta_phi_per_facet.size()) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_mtj_copy_tunnel_potential_v1 facet_len mismatch");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (!tt.delta_phi_per_facet.empty()) {
            std::memcpy(
                out_delta_phi_per_facet,
                tt.delta_phi_per_facet.data(),
                tt.delta_phi_per_facet.size() * sizeof(double));
        }
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_mtj_configure_circuit_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_circuit_config_v1 *config)
{
    if ((config) &&
        fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    fullmag_fem_clear_global_error();
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_mtj_configure_circuit_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();

    std::string msg;
    int err_code = FULLMAG_FEM_OK;
    if (!fullmag::fem::configure_tunnel_circuit(handle->context, config, msg, &err_code)) {
        const int code = (err_code == FULLMAG_FEM_OK) ? FULLMAG_FEM_ERR_INVALID : err_code;
        fullmag_fem_set_handle_error(handle, msg);
        return code;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_mtj_query_electrical_observables_v1(
    fullmag_fem_backend *handle,
    fullmag_mtj_circuit_stage_state_v1 *out_stage_state,
    fullmag_mtj_electrical_observables_v1 *out_observables,
    double *out_r_p_ref_ohm)
{
    fullmag_fem_clear_global_error();
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_mtj_query_electrical_observables_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();

    std::string msg;
    if (!fullmag::fem::query_tunnel_electrical_observables(
            handle->context, out_stage_state, out_observables, out_r_p_ref_ohm, msg)) {
        fullmag_fem_set_handle_error(handle, msg);
        return FULLMAG_FEM_ERR_INVALID;
    }
    return FULLMAG_FEM_OK;
}

} // extern "C"
