/*
 * RK stage RHS source contract.
 *
 * This source owns one RK-stage RHS evaluation from the current stage
 * magnetization, including effective-field composition, optional direct-torque
 * addition, and stage-local timing. It does not define RK tableau coefficients, allocate stepper workspace, accept/reject adaptive steps, or publish final step metrics.
 */

#include "cpu/mfem/integrators/rk_stage_rhs.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/interactions/stt.hpp"
#include "cpu/mfem/interactions/sot.hpp"
#include "cpu/mfem/interactions/transport_stage.hpp"
#include "cpu/mfem/interactions/interface_stt.hpp"
#include "cpu/mfem/transport/tunnel_barrier_robin.hpp"
#include "cpu/mfem/transport/tier2_spin_transport.hpp"
#include "cpu/mfem/integrators/llb_integrator.hpp"
#include "cpu/mfem/integrators/llg_rhs.hpp"
#include "cpu/mfem/mechanics/mechanics_runtime.hpp"
#include "cpu/mfem/runtime/phase_timings.hpp"
#include "cpu/mfem/runtime/step_metrics.hpp"
#include "fem_common.hpp"

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
void compose_rk_rhs_from_fields(
    Context &ctx, const std::vector<double> &m_state,
    const std::vector<double> &h_eff, double evaluation_time_s,
    SttWorkspace &stt_workspace, std::vector<double> &out_k, double &max_rhs, bool incoming)
{
    if (ctx.llb.enabled) {
        llb_rhs_aos(
            ctx,
            m_state,
            h_eff,
            ctx.adaptive_dt.current_dt,
            ctx.state.step_count,
            out_k,
            max_rhs);
    } else {
        llg_rhs_aos(m_state, h_eff,
                    ctx.material_fields.material.gyromagnetic_ratio, ctx.material_fields.material.damping,
                    ctx.material_fields.alpha_field.empty() ? nullptr : &ctx.material_fields.alpha_field,
                    ctx.base_plan.precession_enabled,
                    out_k, max_rhs, &ctx.mesh.magnetic_node_mask, false);
    }
    add_stt_rhs_aos(ctx, m_state, out_k, max_rhs, stt_workspace);
    add_sot_rhs_aos(
        ctx, m_state, out_k, max_rhs, evaluation_time_s, ctx.zeeman.stage_start_time_s, incoming);
    add_transport_stage_rhs(ctx, m_state, out_k, max_rhs);
    add_cpu_barnett_direct_torque_aos(ctx, m_state, out_k, max_rhs);
    add_interface_stt_rhs_aos(ctx, ctx.tunnel_transport.stt, m_state, out_k, max_rhs);
    add_tier2_spin_transport_rhs_aos(ctx, m_state, out_k, max_rhs);
    zero_non_magnetic_nodes_aos(out_k, ctx.mesh.magnetic_node_mask);
    if (ctx.material_fields.allow_zero_ms) {
        const size_t node_count = out_k.size() / 3u;
        const double uniform_ms = ctx.material_fields.material.saturation_magnetisation;
        for (size_t node = 0; node < node_count; ++node) {
            const double ms_i = scalar_field_value(
                ctx.material_fields.Ms_field, node, uniform_ms);
            if (!(ms_i > 0.0)) {
                const size_t base = node * 3u;
                out_k[base + 0] = 0.0;
                out_k[base + 1] = 0.0;
                out_k[base + 2] = 0.0;
            }
        }
    }
    if (ctx.frozen_spins.enabled()) {
        ctx.frozen_spins.zero_frozen_rhs(out_k);
    }
    max_rhs = max_norm_aos_masked(out_k, ctx.mesh.magnetic_node_mask);
}

bool evaluate_rk_stage_rhs(
    Context &ctx,
    const std::vector<double> &m_state,
    double evaluation_time_s,
    uint64_t stage_identity,
    StepperWorkspace &ws,
    std::vector<double> &out_k,
    double *out_max_rhs,
    double *out_exchange_energy,
    double *out_demag_energy,
    PhaseTimings *timings,
    std::string &error, bool incoming)
{
    if (!evaluate_tunnel_transport_stage(
            ctx,
            m_state,
            evaluation_time_s,
            stage_identity,
            error)) {
        return false;
    }
    if (!evaluate_tier2_spin_transport_stage(
            ctx,
            m_state,
            evaluation_time_s,
            stage_identity,
            error)) {
        return false;
    }
    if (!compute_effective_fields_for_magnetization(
            ctx,
            m_state,
            evaluation_time_s,
            ws.h_ex_tmp,
            ws.h_demag_tmp,
            ws.h_eff_tmp,
            out_exchange_energy,
            out_demag_energy,
            true,
            timings,
            error,
            stage_identity,
            DemagFieldEvaluation::FollowRefreshPolicy,
            incoming)) {
        return false;
    }
    if (!materialize_transport_stage_rhs(
            ctx,
            m_state,
            evaluation_time_s,
            stage_identity,
            error)) {
        return false;
    }
    double max_rhs = 0.0;
    {
        ScopedPhaseTimer timer(timings != nullptr ? &timings->rhs_wall_time_ns : nullptr);
        compose_rk_rhs_from_fields(ctx, m_state, ws.h_eff_tmp, evaluation_time_s,
                                   ws.stt, out_k, max_rhs, incoming);
    }
    if (out_max_rhs != nullptr) {
        *out_max_rhs = max_rhs;
    }
    return true;
}
#endif

} // namespace fullmag::fem
