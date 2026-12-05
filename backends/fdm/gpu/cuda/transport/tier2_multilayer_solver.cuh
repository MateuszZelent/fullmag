/*
 * tier2_multilayer_solver.cuh — CUDA + cuDSS GPU realization for variable-dz
 * multilayer Tier-2 3D coupled (Phi, mu_s) Valet-Fert spin transport.
 */

#ifndef FULLMAG_FDM_TIER2_MULTILAYER_SOLVER_CUH
#define FULLMAG_FDM_TIER2_MULTILAYER_SOLVER_CUH

#include "mtj_tier2_abi_v1.h"

namespace fullmag {
namespace fdm {

struct Context;

struct Tier2MultilayerTransportState;

void context_destroy_multilayer_tier2_transport(Context &ctx);

bool context_tier2_has_torque(const Context &ctx);

bool context_configure_multilayer_tier2_transport_v1(
    Context &ctx,
    const fullmag_fdm_tier2_transport_desc_v1 *desc,
    bool &out_abi_error);

bool launch_multilayer_tier2_stage_eval_fp64(
    Context &ctx,
    double t_stage,
    double dt_stage,
    unsigned int stage_idx);

bool context_evaluate_multilayer_tier2_transport_v1(
    Context &ctx,
    double evaluation_time_s,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_mu_s_xyz,
    uint64_t mu_s_len,
    double *out_torque_g_xyz,
    uint64_t torque_len,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry,
    bool &out_abi_error);

bool context_get_multilayer_tier2_telemetry_v1(
    Context &ctx,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry,
    bool &out_abi_error);

} // namespace fdm
} // namespace fullmag

#endif /* FULLMAG_FDM_TIER2_MULTILAYER_SOLVER_CUH */
