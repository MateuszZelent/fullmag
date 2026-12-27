#include "fullmag_fem_tier2_spin_transport.h"

#include "backend_handle.hpp"
#include "context.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "cpu/mfem/transport/tier2_spin_transport.hpp"
#include "gpu/cuda/transport/tier2_spin_transport_gpu.hpp"

#include <string>

void fullmag_fem_set_global_error(const std::string &message);
void fullmag_fem_clear_global_error();
void fullmag_fem_set_handle_error(fullmag_fem_backend *handle, const std::string &message);

extern "C" {

int fullmag_fem_tier2_configure_spin_transport_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_tier2_spin_config_v1 *config)
{
    if ((config) &&
        fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    fullmag_fem_clear_global_error();
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_tier2_configure_spin_transport_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();

    if (config && handle->context.base_plan.fe_order == 2u) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support spin transport");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }

    std::string msg;
    if (config != nullptr &&
        !fullmag::fem::validate_mtj_abi_prefix_v1(
            config->prefix,
            FULLMAG_FEM_TIER2_SPIN_CONFIG_V1_MIN_SIZE_V1,
            FULLMAG_FEM_TIER2_KNOWN_FEATURES_V1,
            "fullmag_fem_tier2_spin_config_v1",
            msg)) {
        fullmag_fem_set_handle_error(handle, msg);
        return FULLMAG_FEM_ERR_INVALID;
    }

    int err_code = FULLMAG_FEM_OK;
    if (!fullmag::fem::configure_tier2_spin_transport(
            handle->context, config, msg, &err_code)) {
        const int code = (err_code == FULLMAG_FEM_OK) ? FULLMAG_FEM_ERR_INVALID : err_code;
        fullmag_fem_set_handle_error(handle, msg);
        return code;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_tier2_evaluate_spin_transport_v1(
    fullmag_fem_backend *handle,
    double evaluation_time_s,
    fullmag_fem_tier2_spin_state_v1 *out_state,
    fullmag_fem_tier2_interface_obs_v1 *out_interface_obs,
    uint32_t interface_obs_cap)
{
    fullmag_fem_clear_global_error();
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_tier2_evaluate_spin_transport_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();

    std::string msg;
    if (out_state != nullptr &&
        !fullmag::fem::validate_mtj_abi_prefix_v1(
            out_state->prefix,
            FULLMAG_FEM_TIER2_SPIN_STATE_V1_MIN_SIZE_V1,
            FULLMAG_FEM_TIER2_KNOWN_FEATURES_V1,
            "fullmag_fem_tier2_spin_state_v1",
            msg)) {
        fullmag_fem_set_handle_error(handle, msg);
        return FULLMAG_FEM_ERR_INVALID;
    }

    auto &ctx = handle->context;
    auto &t2 = ctx.tier2_spin_transport;
    if (!t2.enabled) {
        fullmag_fem_set_handle_error(handle, "tier2 spin transport is not enabled");
        return FULLMAG_FEM_ERR_INVALID;
    }

    if (t2.resolved_on_gpu && t2.gpu != nullptr) {
        if (!fullmag::fem::gpu_tier2_spin_transport_evaluate_stage(
                ctx,
                ctx.gpu_state.device.magnetization.m,
                ctx.gpu_state.cuda.compute_stream,
                evaluation_time_s,
                msg)) {
            fullmag_fem_set_handle_error(handle, msg);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    } else {
        if (!fullmag::fem::evaluate_tier2_spin_transport_stage(
                ctx, ctx.state.m_xyz, evaluation_time_s, 0u, msg)) {
            fullmag_fem_set_handle_error(handle, msg);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    }

    if (!fullmag::fem::query_tier2_spin_transport_state(
            ctx, out_state, out_interface_obs, interface_obs_cap, msg)) {
        fullmag_fem_set_handle_error(handle, msg);
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_tier2_query_spin_transport_state_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_tier2_spin_state_v1 *out_state,
    fullmag_fem_tier2_interface_obs_v1 *out_interface_obs,
    uint32_t interface_obs_cap)
{
    fullmag_fem_clear_global_error();
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_tier2_query_spin_transport_state_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();

    std::string msg;
    if (out_state != nullptr &&
        !fullmag::fem::validate_mtj_abi_prefix_v1(
            out_state->prefix,
            FULLMAG_FEM_TIER2_SPIN_STATE_V1_MIN_SIZE_V1,
            FULLMAG_FEM_TIER2_KNOWN_FEATURES_V1,
            "fullmag_fem_tier2_spin_state_v1",
            msg)) {
        fullmag_fem_set_handle_error(handle, msg);
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!fullmag::fem::query_tier2_spin_transport_state(
            handle->context, out_state, out_interface_obs, interface_obs_cap, msg)) {
        fullmag_fem_set_handle_error(handle, msg);
        return FULLMAG_FEM_ERR_INVALID;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_tier2_copy_fields_v1(
    fullmag_fem_backend *handle,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_mu_s_xyz,
    uint64_t mu_s_len,
    double *out_torque_xyz,
    uint64_t torque_len)
{
    fullmag_fem_clear_global_error();
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_tier2_copy_fields_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();

    std::string msg;
    if (!fullmag::fem::copy_tier2_spin_transport_fields(
            handle->context,
            out_potential_v,
            potential_len,
            out_mu_s_xyz,
            mu_s_len,
            out_torque_xyz,
            torque_len,
            msg)) {
        fullmag_fem_set_handle_error(handle, msg);
        return FULLMAG_FEM_ERR_INVALID;
    }
    return FULLMAG_FEM_OK;
}

} // extern "C"
