/*
 * Explicit RK step source contract.
 *
 * This source owns complete explicit RK step execution, including stage
 * accumulation, adaptive accept/reject loop integration, FSAL cache handling,
 * normalization, direct-torque addition, and final stats fill. It does not define tableau coefficients, own workspace allocation, compose H_eff internals, or publish standalone stage RHS.
 */

#include "cpu/mfem/integrators/rk_explicit_step.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/demag_poisson.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/interactions/oersted.hpp"
#include "cpu/mfem/interactions/stt.hpp"
#include "cpu/mfem/interactions/sot.hpp"
#include "cpu/mfem/interactions/transport_stage.hpp"
#include "cpu/mfem/transport/tunnel_barrier_robin.hpp"
#include "cpu/mfem/transport/tier2_spin_transport.hpp"
#include "cpu/mfem/mechanics/mechanics_runtime.hpp"
#include "cpu/mfem/integrators/adaptive_dt.hpp"
#include "cpu/mfem/integrators/llg_rhs.hpp"
#include "cpu/mfem/integrators/rk_explicit.hpp"
#include "cpu/mfem/integrators/rk_step_failure_injection.hpp"
#include "cpu/mfem/integrators/rk_step_transaction.hpp"
#include "cpu/mfem/integrators/rk_stage_rhs.hpp"
#include "cpu/mfem/runtime/aos_field.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "cpu/mfem/runtime/stage_completion.hpp"
#include "cpu/mfem/runtime/step_metrics.hpp"
#include "fem_common.hpp"
#include "gpu/cuda/integrators/rk/rk.hpp"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <limits>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

namespace {

#if FULLMAG_HAS_MFEM_STACK
void apply_phase_timings(
    fullmag_fem_step_stats &stats,
    const fullmag::fem::PhaseTimings &timings)
{
    stats.exchange_wall_time_ns = timings.exchange_wall_time_ns;
    fullmag::fem::fill_demag_poisson_phase_stats(timings.demag, stats);
    stats.rhs_wall_time_ns = timings.rhs_wall_time_ns;
    stats.extra_energy_wall_time_ns = timings.extra_energy_wall_time_ns;
    stats.snapshot_wall_time_ns = timings.snapshot_wall_time_ns;
}

bool rk_rhs_allows_fsal_reuse(const fullmag::fem::Context &ctx)
{
    if (ctx.thermal_brown.temperature > 0.0) {
        return false;
    }
    if (ctx.llb.enabled && ctx.llb.enable_thermal_noise) {
        return false;
    }
    // Stage callbacks publish a nonzero source_state_revision when their
    // realization is a deterministic function of (m, t).  A zero revision
    // is the conservative sentinel for uninitialized, mutable, or
    // discontinuous callback state and disables FSAL reuse.
    if (ctx.oersted.has_stage_callback || ctx.stage_transport.has_stage_callback) {
        const bool oersted_allows =
            !ctx.oersted.has_stage_callback ||
            ctx.oersted.stage_source_state_revision != 0u;
        const bool transport_allows =
            !ctx.stage_transport.has_stage_callback ||
            ctx.stage_transport.stage_source_state_revision != 0u;
        if (!oersted_allows || !transport_allows) {
            return false;
        }
    }
    if (ctx.tunnel_transport.enabled &&
        (ctx.tunnel_transport.circuit_enabled ||
         ctx.tunnel_transport.oersted_enabled ||
         ctx.tunnel_transport.barrier.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD)) {
        return false;
    }
    if (ctx.tier2_spin_transport.enabled) {
        return false;
    }
    if (ctx.cpu_mechanics != nullptr && ctx.cpu_mechanics->active) {
        return false;
    }
    return true;
}

bool last_stage_samples_accepted_endpoint(
    const fullmag::fem::ExplicitTableau &tab)
{
    if (tab.stages <= 0 || tab.stages > fullmag::fem::MAX_RK_STAGES) {
        return false;
    }
    return std::isfinite(tab.c[tab.stages - 1]) &&
        std::abs(tab.c[tab.stages - 1] - 1.0) <=
            64.0 * std::numeric_limits<double>::epsilon();
}

fullmag::fem::RkFinalRefreshReason endpoint_refresh_reason(
    const fullmag::fem::ExplicitTableau &tab,
    const fullmag::fem::EndpointCacheValidity &validity)
{
    if (validity.valid()) {
        return fullmag::fem::RkFinalRefreshReason::CacheHit;
    }
    if (!tab.fsal) {
        return fullmag::fem::RkFinalRefreshReason::NonFsalTableau;
    }
    if (!validity.state) {
        return fullmag::fem::RkFinalRefreshReason::CandidateStateMismatch;
    }
    if (!validity.time) {
        return fullmag::fem::RkFinalRefreshReason::EndpointTimeMismatch;
    }
    if (!validity.dynamic_sources) {
        return fullmag::fem::RkFinalRefreshReason::DynamicSourceChanged;
    }
    if (!validity.transport) {
        return fullmag::fem::RkFinalRefreshReason::TransportSourceChanged;
    }
    if (!validity.projection) {
        return fullmag::fem::RkFinalRefreshReason::ProjectionMismatch;
    }
    return fullmag::fem::RkFinalRefreshReason::CacheUnavailable;
}

uint64_t stage_identity(
    uint64_t target_step,
    uint64_t attempt_identity,
    uint64_t stage_index)
{
    // The upper word is the accepted-step target, the middle 16 bits identify
    // an adaptive attempt, and the low 16 bits identify the tableau stage.
    // The reserved 0xffff stage is used by the accepted-endpoint refresh.
    return (target_step << 32u) ^
        ((attempt_identity & 0xffffu) << 16u) ^ (stage_index & 0xffffu);
}
#endif

} // namespace

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
bool context_step_explicit_rk_mfem(
    Context &ctx,
    const ExplicitTableau &tab,
    double dt_seconds,
    fullmag_fem_step_stats &stats,
    std::string &error)
{
    const auto wall_start = FemSteadyClock::now();
    PhaseTimings timings;
    stats = {};
    ctx.poisson_demag.solves_current_step = 0;
    ctx.poisson_demag.linear_iterations_current_step = 0;
    ctx.poisson_demag.setup_count_current_step = 0;
    ctx.poisson_demag.fresh_zero_guess_count_current_step = 0;
    ctx.poisson_demag.event_wait_count_current_step = 0;
    ctx.poisson_demag.global_sync_count_current_step = 0;
    ctx.poisson_demag.step_assemble_wall_time_ns = 0;
    ctx.poisson_demag.step_solver_apply_wall_time_ns = 0;
    ctx.poisson_demag.step_recover_wall_time_ns = 0;
    ctx.poisson_demag.step_energy_wall_time_ns = 0;

    if (!ctx.mfem_context.ready) {
        error = "MFEM step requested before MFEM context initialization";
        return false;
    }
    if (!has_any_field_or_direct_torque_term(ctx)) {
        error = "native FEM stepper requires at least one effective-field term";
        return false;
    }
    if (dt_seconds <= 0.0) {
        error = "native FEM GPU stepper requires a positive dt";
        return false;
    }

    if (mfem_device_requests_gpu(ctx)) {
        if (ctx.oersted.has_stage_callback) {
            error = "GPU RK cannot use the CPU-only stage Oersted callback before a device-resident lane is qualified";
            return false;
        }
        if (ctx.stage_transport.has_stage_callback) {
            error = "GPU RK cannot use the CPU-only stage transport callback before a device-resident lane is qualified";
            return false;
        }
        std::string gpu_rk_reason;
        const auto gpu_rk_plan = gpu_rk_plan_device_resident(ctx, gpu_rk_reason);
        if (!gpu_rk_plan.enabled) {
            error = "GPU RK plan is disabled for a GPU-requested native FEM step: " +
                (gpu_rk_reason.empty() ? std::string("unspecified prerequisite failure")
                                       : gpu_rk_reason);
            return false;
        }
        if (!gpu_rk_device_resident_step(ctx, tab, dt_seconds, stats, gpu_rk_reason)) {
            error = gpu_rk_reason;
            return false;
        }
        stats.wall_time_ns = elapsed_ns(wall_start);
        return true;
    }

    ctx.adaptive_dt.current_dt = dt_seconds;
    static const std::vector<uint8_t> no_frozen_nodes;
    const auto &frozen_node_mask = ctx.frozen_spins.enabled()
        ? ctx.frozen_spins.mask()
        : no_frozen_nodes;
    ctx.stepper.attempt_trace.records.clear();

    const size_t dof_len = ctx.state.m_xyz.size();
    stepper_workspace_allocate(ctx.stepper.workspace, dof_len, tab.stages);
    auto &ws = ctx.stepper.workspace;
    ws.endpoint_telemetry = {};

    const bool adaptive = (tab.order_est > 0) && ctx.adaptive_dt.enabled;
    double dt = dt_seconds;
    uint32_t rejected = 0;
    uint32_t total_rhs = 0;
    bool fsal_used = false;
    bool final_stage_cache_valid = false;
    const uint64_t target_step = ctx.state.step_count + 1u;
    uint64_t attempt_identity = 0;
    const bool fsal_reuse_allowed = rk_rhs_allows_fsal_reuse(ctx);
    double exchange_energy_final = 0.0;
    double demag_energy_final = 0.0;
    RkAttemptCacheSnapshot *attempt_cache = nullptr;
    if (adaptive) {
        if (ws.attempt_checkpoint == nullptr) {
            error = "adaptive RK attempt checkpoint was not prepared during Context setup";
            return false;
        }
        attempt_cache = ws.attempt_checkpoint.get();
    }

    const bool mech_elasto_active =
        ctx.cpu_mechanics != nullptr &&
        ctx.cpu_mechanics->active &&
        ctx.cpu_mechanics->mode == kFemMechModeElastodynamic;
    const double mech_explicit_dt_cap =
        (adaptive && mech_elasto_active && ctx.cpu_mechanics->dynamic_stepper.is_explicit() &&
         std::isfinite(ctx.cpu_mechanics->dynamic_stepper.dt_cfl_s()) &&
         ctx.cpu_mechanics->dynamic_stepper.dt_cfl_s() > 0.0)
            ? (0.90 * ctx.cpu_mechanics->dynamic_stepper.dt_cfl_s())
            : std::numeric_limits<double>::infinity();
    if (std::isfinite(mech_explicit_dt_cap) && dt > mech_explicit_dt_cap) {
        dt = mech_explicit_dt_cap;
        ctx.adaptive_dt.current_dt = dt;
    }

    // RAII transaction scope guard: guarantees atomic rollback of all elastodynamic state
    // across EVERY early return, error, interrupt, or failure-injection exit path!
    struct MechStepScopeGuard {
        FemCpuMechanicsRuntime *rt = nullptr;
        bool active = false;
        bool committed = false;
        ElastodynamicsStateBackup backup{};
        mfem::Vector prev_u_curr;
        mfem::Vector prev_v_curr;
        mfem::Vector prev_p_curr;
        mfem::Vector prev_phi_curr;
        std::vector<double> prev_dm_dt_curr_soa;
        bool prev_barnett_synced = false;
        double prev_max_p_res = 0.0;
        double prev_e_el = 0.0;
        double prev_e_kin = 0.0;
        double prev_e_mel = 0.0;
        double prev_res = 0.0;
        double prev_e_elec = 0.0;
        double prev_h_piezo = 0.0;
        double prev_gauss_res = 0.0;
        double prev_max_phi = 0.0;

        void init(FemCpuMechanicsRuntime *runtime_ptr, bool is_active) {
            rt = runtime_ptr;
            active = is_active && (rt != nullptr);
            if (active) {
                backup = rt->dynamic_stepper.save_state();
                prev_u_curr = rt->u_curr;
                prev_v_curr = rt->v_curr;
                prev_p_curr = rt->p_curr;
                prev_phi_curr = rt->phi_curr;
                prev_dm_dt_curr_soa = rt->dm_dt_curr_soa;
                prev_barnett_synced = rt->barnett_initial_accel_synced;
                prev_max_p_res = rt->max_pressure_residual_rel;
                prev_e_el = rt->e_el_j;
                prev_e_kin = rt->e_kin_el_j;
                prev_e_mel = rt->e_mel_j;
                prev_res = rt->elastic_residual_norm;
                prev_e_elec = rt->e_elec_j;
                prev_h_piezo = rt->h_piezo_j;
                prev_gauss_res = rt->gauss_residual_norm;
                prev_max_phi = rt->max_abs_phi_e_v;
            }
        }
        void restore() {
            if (active && rt != nullptr) {
                rt->has_stage_u_override = false;
                rt->has_stage_v_override = false;
                rt->dynamic_stepper.restore_state(backup);
                rt->u_curr = prev_u_curr;
                rt->v_curr = prev_v_curr;
                rt->p_curr = prev_p_curr;
                rt->phi_curr = prev_phi_curr;
                rt->dm_dt_curr_soa = prev_dm_dt_curr_soa;
                rt->barnett_initial_accel_synced = prev_barnett_synced;
                rt->max_pressure_residual_rel = prev_max_p_res;
                rt->e_el_j = prev_e_el;
                rt->e_kin_el_j = prev_e_kin;
                rt->e_mel_j = prev_e_mel;
                rt->elastic_residual_norm = prev_res;
                rt->e_elec_j = prev_e_elec;
                rt->h_piezo_j = prev_h_piezo;
                rt->gauss_residual_norm = prev_gauss_res;
                rt->max_abs_phi_e_v = prev_max_phi;
            }
        }
        void commit() { committed = true; }
        ~MechStepScopeGuard() {
            if (!committed) {
                restore();
            } else if (active && rt != nullptr) {
                rt->has_stage_u_override = false;
                rt->has_stage_v_override = false;
            }
        }
    };
    MechStepScopeGuard mech_guard;
    mech_guard.init(ctx.cpu_mechanics, mech_elasto_active);
    auto reset_mech_stage_override = [&]() {
        if (mech_elasto_active) {
            ctx.cpu_mechanics->has_stage_u_override = false;
            ctx.cpu_mechanics->has_stage_v_override = false;
        }
    };

    for (;;) {
        if (mech_elasto_active) {
            mech_guard.restore();
        }
        ctx.adaptive_dt.current_dt = dt;
        if (!begin_oersted_stage_attempt(
                ctx,
                target_step,
                attempt_identity,
                ctx.state.current_time,
                dt,
                error)) {
            return false;
        }
        if (!begin_transport_stage_attempt(
                ctx,
                target_step,
                attempt_identity,
                ctx.state.current_time,
                dt,
                error)) {
            std::string rollback_error;
            rollback_oersted_stage_attempt(ctx, rollback_error);
            return false;
        }
        const uint32_t demag_solves_before_attempt = ctx.poisson_demag.solves_current_step;
        const double pre_attempt_prev_error_norm = ctx.adaptive_dt.prev_error_norm;
        const bool pre_attempt_has_prev_error_norm = ctx.adaptive_dt.has_prev_error_norm;
        const size_t attempt_trace_pre_size = ctx.stepper.attempt_trace.records.size();
        const uint32_t rhs_before_attempt = total_rhs;
        if (adaptive && !attempt_cache->capture(error)) {
            return false;
        }
        fsal_used = false;
        final_stage_cache_valid = false;

        if (tab.fsal && fsal_reuse_allowed && ws.fsal_valid) {
            fsal_used = true;
        } else {
            if (mech_elasto_active) {
                ctx.cpu_mechanics->dynamic_stepper.predict_displacement_at_stage(
                    tab.c[0], dt, ctx.cpu_mechanics->u_stage_override);
                ctx.cpu_mechanics->dynamic_stepper.predict_velocity_at_stage(
                    tab.c[0], dt, ctx.cpu_mechanics->v_stage_override);
                ctx.cpu_mechanics->has_stage_u_override = true;
                ctx.cpu_mechanics->has_stage_v_override = true;
            }
            double exchange_energy_s0 = 0.0;
            double demag_energy_s0 = 0.0;
            if (!evaluate_rk_stage_rhs(
                    ctx,
                    ctx.state.m_xyz,
                    ctx.state.current_time,
                    stage_identity(target_step, attempt_identity, 0u),
                    ws,
                    ws.k[0],
                    nullptr,
                    &exchange_energy_s0,
                    &demag_energy_s0,
                    &timings,
                    error)) {
                if (ctx.interrupt.step_interrupted) {
                    ws.fsal_valid = false;
                    return true;
                }
                return false;
            }
            total_rhs += 1;
        }
        if (poll_interrupt(ctx)) {
            ws.fsal_valid = false;
            return true;
        }

        for (int s = 1; s < tab.stages; ++s) {
            if (mech_elasto_active) {
                ctx.cpu_mechanics->dynamic_stepper.predict_displacement_at_stage(
                    tab.c[s], dt, ctx.cpu_mechanics->u_stage_override);
                ctx.cpu_mechanics->dynamic_stepper.predict_velocity_at_stage(
                    tab.c[s], dt, ctx.cpu_mechanics->v_stage_override);
                ctx.cpu_mechanics->has_stage_u_override = true;
                ctx.cpu_mechanics->has_stage_v_override = true;
            }
            for (size_t i = 0; i < dof_len; ++i) {
                double accum = 0.0;
                for (int j = 0; j < s; ++j) {
                    accum += tab.a[s][j] * ws.k[j][i];
                }
                ws.m_stage[i] = ctx.state.m_xyz[i] + dt * accum;
            }
            if (!normalize_active_magnetization_aos(ctx, ws.m_stage, error)) {
                ws.fsal_valid = false;
                error = "explicit RK stage candidate normalization failed: " + error;
                return false;
            }
            if (!project_static_periodic_aos_checked(ctx, ws.m_stage, error)) {
                ws.fsal_valid = false;
                error = "explicit RK stage periodic projection failed: " + error;
                return false;
            }
            if (ctx.frozen_spins.enabled()) {
                ctx.frozen_spins.project_onto_reference(ws.m_stage);
            }

            double *stage_exchange_energy = nullptr;
            double *stage_demag_energy = nullptr;
            if (tab.fsal && s == tab.stages - 1) {
                stage_exchange_energy = &exchange_energy_final;
                stage_demag_energy = &demag_energy_final;
            }
            if (!evaluate_rk_stage_rhs(
                                       ctx,
                                       ws.m_stage,
                                       ctx.state.current_time + tab.c[s] * dt,
                                       stage_identity(target_step, attempt_identity, static_cast<uint64_t>(s)),
                                       ws,
                                       ws.k[s],
                                       nullptr,
                                       stage_exchange_energy,
                                       stage_demag_energy,
                                       &timings,
                                       error)) {
                if (ctx.interrupt.step_interrupted) {
                    ws.fsal_valid = false;
                    return true;
                }
                return false;
            }
            if (poll_interrupt(ctx)) {
                ws.fsal_valid = false;
                return true;
            }
            if (tab.fsal && s == tab.stages - 1) {
                final_stage_cache_valid = true;
            }
            total_rhs += 1;
        }

        for (size_t i = 0; i < dof_len; ++i) {
            double accum = 0.0;
            for (int s = 0; s < tab.stages; ++s) {
                accum += tab.b_hi[s] * ws.k[s][i];
            }
            ws.m_candidate[i] = ctx.state.m_xyz[i] + dt * accum;
        }
        if (!project_static_periodic_aos_checked(ctx, ws.m_candidate, error)) {
            ws.fsal_valid = false;
            error = "explicit RK embedded candidate periodic projection failed: " + error;
            return false;
        }
        if (ctx.frozen_spins.enabled()) {
            ctx.frozen_spins.project_onto_reference(ws.m_candidate);
        }

        AdaptiveAttemptGuardMetrics guard_metrics{};
        double acceptance_metric = 0.0;
        if (adaptive) {
            for (size_t i = 0; i < dof_len; ++i) {
                double err_accum = 0.0;
                for (int s = 0; s < tab.stages; ++s) {
                    err_accum += (tab.b_hi[s] - tab.b_lo[s]) * ws.k[s][i];
                }
                ws.err[i] = dt * err_accum;
            }
            const std::vector<double> *norm_weights =
                &ctx.integration_weights.mfem_lumped_mass;
            if (norm_weights->empty()) {
                norm_weights = &ctx.mesh.node_volumes;
            }
            AdaptiveErrorNormMetrics norm_metrics{};
            double err_norm = compute_adaptive_error_norm_mass_weighted(
                ws.err,
                ctx.state.m_xyz,
                ws.m_candidate,
                *norm_weights,
                ctx.mesh.magnetic_node_mask,
                frozen_node_mask,
                ctx.adaptive_dt.atol,
                ctx.adaptive_dt.rtol,
                &norm_metrics);
            if (!compute_adaptive_attempt_guard_metric(
                    ctx.adaptive_dt,
                    err_norm,
                    ctx.state.m_xyz,
                    ws.m_candidate,
                    ctx.mesh.magnetic_node_mask,
                    frozen_node_mask,
                    acceptance_metric,
                    guard_metrics,
                    error,
                    ctx.llb.enabled,
                    &ctx.material_fields.Ms_field,
                    ctx.material_fields.material.saturation_magnetisation,
                    ctx.material_fields.allow_zero_ms)) {
                ws.fsal_valid = false;
                error = "adaptive RK candidate guard failed: " + error;
                return false;
            }
            auto result = adaptive_pi_step(ctx, dt, acceptance_metric, tab.order_est);
            if (ctx.stepper.attempt_trace.records.size() >= RkAttemptTraceState::max_records) {
                ws.fsal_valid = false;
                error = "adaptive RK attempt trace capacity exceeded";
                return false;
            }
            ctx.stepper.attempt_trace.records.push_back({
                static_cast<uint64_t>(ctx.stepper.attempt_trace.records.size()),
                ctx.state.step_count + 1u,
                ctx.state.current_time,
                dt,
                acceptance_metric,
                guard_metrics.max_norm_defect,
                guard_metrics.max_spin_rotation,
                result.kind == adaptive::AdaptiveDecisionKind::accepted
                    ? RkAttemptDecision::Accepted
                    : result.kind == adaptive::AdaptiveDecisionKind::retry
                        ? RkAttemptDecision::Retry
                        : RkAttemptDecision::Failed,
                static_cast<uint32_t>(result.reason) + 1u,
                std::min(result.dt_next, mech_explicit_dt_cap),
                ctx.poisson_demag.solves_current_step - demag_solves_before_attempt,
                static_cast<uint32_t>(std::max(0, ctx.poisson_demag.last_iterations)),
                ctx.poisson_demag.last_residual,
                total_rhs - rhs_before_attempt,
                tab.order_est,
            });
            auto &attempt_record = ctx.stepper.attempt_trace.records.back();
            attempt_record.error_norm_type = 2u; // mass_weighted_rms
            attempt_record.active_node_count = norm_metrics.active_node_count;
            attempt_record.active_measure = norm_metrics.active_measure;
            attempt_record.normalization_denominator =
                norm_metrics.normalization_denominator;
            attempt_record.max_scaled_error = norm_metrics.max_scaled_error;
            attempt_record.weighted_rms_error = norm_metrics.weighted_rms_error;
            if (result.kind == adaptive::AdaptiveDecisionKind::failed) {
                ws.fsal_valid = false;
                error = std::string("adaptive RK decision failed: ") +
                    adaptive::adaptive_decision_reason_id(result.reason);
                return false;
            }
            if (result.kind == adaptive::AdaptiveDecisionKind::retry) {
                attempt_cache->restore_preserving_attempt_counters();
                if (!rollback_transport_stage_attempt(ctx, error) ||
                    !rollback_oersted_stage_attempt(ctx, error)) {
                    ws.fsal_valid = false;
                    return false;
                }
                attempt_identity += 1u;
                dt = std::min(result.dt_next, mech_explicit_dt_cap);
                ctx.base_plan.dt_seconds = dt;
                ctx.adaptive_dt.current_dt = dt;
                ws.fsal_valid = false;
                rejected += 1;
                if (rejected > ctx.adaptive_dt.max_reject) {
                    error = "adaptive RK exceeded adaptive_config.max_reject rejected attempts before accepting a step";
                    return false;
                }
                continue;
            }
            if (poll_interrupt(ctx)) {
                ws.fsal_valid = false;
                return true;
            }
            const double suggested_dt = std::min(result.dt_next, mech_explicit_dt_cap);
            stats.error_estimate = acceptance_metric;
            stats.dt_suggested = suggested_dt;
            ctx.base_plan.dt_seconds = suggested_dt;
        } else {
            if (!compute_adaptive_attempt_guard_metric(
                    ctx.adaptive_dt,
                    0.0,
                    ctx.state.m_xyz,
                    ws.m_candidate,
                    ctx.mesh.magnetic_node_mask,
                    frozen_node_mask,
                    acceptance_metric,
                    guard_metrics,
                    error,
                    ctx.llb.enabled,
                    &ctx.material_fields.Ms_field,
                    ctx.material_fields.material.saturation_magnetisation,
                    ctx.material_fields.allow_zero_ms)) {
                ws.fsal_valid = false;
                error = "fixed RK candidate guard failed: " + error;
                return false;
            }
            stats.error_estimate = 0.0;
            stats.dt_suggested = dt;
            ctx.stepper.attempt_trace.records.push_back({
                0u,
                ctx.state.step_count + 1u,
                ctx.state.current_time,
                dt,
                acceptance_metric,
                guard_metrics.max_norm_defect,
                guard_metrics.max_spin_rotation,
                RkAttemptDecision::Accepted,
                1u,
                dt,
                ctx.poisson_demag.solves_current_step - demag_solves_before_attempt,
                static_cast<uint32_t>(std::max(0, ctx.poisson_demag.last_iterations)),
                ctx.poisson_demag.last_residual,
                total_rhs - rhs_before_attempt,
                tab.order_est,
            });
        }

        if (!normalize_active_magnetization_aos(ctx, ws.m_candidate, error)) {
            ws.fsal_valid = false;
            error = "explicit RK high-order candidate normalization failed: " + error;
            return false;
        }
        if (!project_static_periodic_aos_checked(ctx, ws.m_candidate, error)) {
            ws.fsal_valid = false;
            error = "explicit RK high-order candidate periodic projection failed: " + error;
            return false;
        }
        if (ctx.frozen_spins.enabled()) {
            ctx.frozen_spins.project_onto_reference(ws.m_candidate);
        }
        reset_mech_stage_override();

        // Advance FEM CPU bidirectional elastodynamics across [t_n, t_n + dt],
        // with optional 1-iteration Defect Correction (cubic Hermite U(s)) for implicit Generalized-alpha.
        if (mech_elasto_active) {
            auto &rt = *ctx.cpu_mechanics;
            const uint32_t n_nodes = ctx.mesh.n_nodes;
            const bool barnett_active = rt.operators.has_any_barnett();
            std::vector<double> m_cand_soa(3u * static_cast<size_t>(n_nodes));
            for (uint32_t i = 0; i < n_nodes; ++i) {
                m_cand_soa[0u * n_nodes + i] = ws.m_candidate[3u * i + 0u];
                m_cand_soa[1u * n_nodes + i] = ws.m_candidate[3u * i + 1u];
                m_cand_soa[2u * n_nodes + i] = ws.m_candidate[3u * i + 2u];
            }

            // Sync initial mechanical acceleration with exact initial dm/dt(t0) = ws.k[0] on step 0
            // when Barnett/EdH is active so f_prev(0) carries the exact initial EdH torque!
            std::vector<double> dm_dt_cand_soa;
            if (barnett_active) {
                if (!rt.barnett_initial_accel_synced) {
                    std::vector<double> m0_soa(3u * static_cast<size_t>(n_nodes));
                    std::vector<double> k0_soa(3u * static_cast<size_t>(n_nodes));
                    for (uint32_t i = 0; i < n_nodes; ++i) {
                        m0_soa[0u * n_nodes + i] = ctx.state.m_xyz[3u * i + 0u];
                        m0_soa[1u * n_nodes + i] = ctx.state.m_xyz[3u * i + 1u];
                        m0_soa[2u * n_nodes + i] = ctx.state.m_xyz[3u * i + 2u];
                        k0_soa[0u * n_nodes + i] = ws.k[0][3u * i + 0u];
                        k0_soa[1u * n_nodes + i] = ws.k[0][3u * i + 1u];
                        k0_soa[2u * n_nodes + i] = ws.k[0][3u * i + 2u];
                    }
                    if (!rt.dynamic_stepper.initialize_acceleration(
                            ctx.state.current_time,
                            m0_soa.data(),
                            n_nodes,
                            nullptr,
                            error,
                            k0_soa.data())) {
                        ws.fsal_valid = false;
                        return false;
                    }
                    rt.barnett_initial_accel_synced = true;
                    mech_guard.backup = rt.dynamic_stepper.save_state();
                    mech_guard.prev_barnett_synced = true;
                }

                // Evaluate exact dm/dt at candidate endpoint (ws.m_candidate, t + dt) for EdH stress.
                rt.dynamic_stepper.predict_displacement_at_stage(1.0, dt, rt.u_stage_override);
                rt.dynamic_stepper.predict_velocity_at_stage(1.0, dt, rt.v_stage_override);
                rt.has_stage_u_override = true;
                rt.has_stage_v_override = true;
                std::vector<double> k_cand_aos(dof_len, 0.0);
                if (!evaluate_rk_stage_rhs(
                        ctx,
                        ws.m_candidate,
                        ctx.state.current_time + dt,
                        stage_identity(target_step, attempt_identity, 0x200u),
                        ws,
                        k_cand_aos,
                        nullptr,
                        nullptr,
                        nullptr,
                        &timings,
                        error)) {
                    reset_mech_stage_override();
                    ws.fsal_valid = false;
                    if (ctx.interrupt.step_interrupted) {
                        return true;
                    }
                    return false;
                }
                reset_mech_stage_override();
                dm_dt_cand_soa.resize(3u * static_cast<size_t>(n_nodes));
                for (uint32_t i = 0; i < n_nodes; ++i) {
                    dm_dt_cand_soa[0u * n_nodes + i] = k_cand_aos[3u * i + 0u];
                    dm_dt_cand_soa[1u * n_nodes + i] = k_cand_aos[3u * i + 1u];
                    dm_dt_cand_soa[2u * n_nodes + i] = k_cand_aos[3u * i + 2u];
                }
            }

            ElastodynamicsStepDiagnostics mech_diag{};
            if (!rt.dynamic_stepper.advance_step(
                    ctx.state.current_time + dt,
                    dt,
                    m_cand_soa.data(),
                    n_nodes,
                    nullptr,
                    mech_diag,
                    error,
                    barnett_active ? dm_dt_cand_soa.data() : nullptr)) {
                ws.fsal_valid = false;
                return false;
            }
            bool retry_after_dc = false;
            if (rt.strong_coupling_corrector && !rt.dynamic_stepper.is_explicit()) {
                const mfem::Vector u_pred_end(rt.dynamic_stepper.u());
                const mfem::Vector v_pred_end(rt.dynamic_stepper.v());
                rt.dynamic_stepper.restore_state(mech_guard.backup);
                // Re-evaluate RK stages with cubic Hermite displacement U(c_s) and velocity V(c_s).
                for (int s = 0; s < tab.stages; ++s) {
                    GeneralizedAlphaStepper::hermite_interpolate_displacement(
                        mech_guard.backup.u, mech_guard.backup.v, u_pred_end, v_pred_end,
                        tab.c[s], dt, rt.u_stage_override);
                    GeneralizedAlphaStepper::hermite_interpolate_velocity(
                        mech_guard.backup.u, mech_guard.backup.v, u_pred_end, v_pred_end,
                        tab.c[s], dt, rt.v_stage_override);
                    rt.has_stage_u_override = true;
                    rt.has_stage_v_override = true;
                    if (s == 0) {
                        if (!evaluate_rk_stage_rhs(
                                ctx, ctx.state.m_xyz, ctx.state.current_time,
                                stage_identity(target_step, attempt_identity, 0x100u),
                                ws, ws.k[0], nullptr, nullptr, nullptr, &timings, error)) {
                            ws.fsal_valid = false;
                            if (ctx.interrupt.step_interrupted) {
                                return true;
                            }
                            return false;
                        }
                    } else {
                        for (size_t i = 0; i < dof_len; ++i) {
                            double accum = 0.0;
                            for (int j = 0; j < s; ++j) {
                                accum += tab.a[s][j] * ws.k[j][i];
                            }
                            ws.m_stage[i] = ctx.state.m_xyz[i] + dt * accum;
                        }
                        if (!normalize_active_magnetization_aos(ctx, ws.m_stage, error) ||
                            !project_static_periodic_aos_checked(ctx, ws.m_stage, error)) {
                            ws.fsal_valid = false;
                            return false;
                        }
                        if (ctx.frozen_spins.enabled()) {
                            ctx.frozen_spins.project_onto_reference(ws.m_stage);
                        }
                        if (!evaluate_rk_stage_rhs(
                                ctx, ws.m_stage, ctx.state.current_time + tab.c[s] * dt,
                                stage_identity(target_step, attempt_identity, 0x100u + static_cast<uint64_t>(s)),
                                ws, ws.k[s], nullptr, nullptr, nullptr, &timings, error)) {
                            ws.fsal_valid = false;
                            if (ctx.interrupt.step_interrupted) {
                                return true;
                            }
                            return false;
                        }
                    }
                    total_rhs += 1;
                }
                rt.has_stage_u_override = false;
                rt.has_stage_v_override = false;
                for (size_t i = 0; i < dof_len; ++i) {
                    double accum = 0.0;
                    for (int s = 0; s < tab.stages; ++s) {
                        accum += tab.b_hi[s] * ws.k[s][i];
                    }
                    ws.m_candidate[i] = ctx.state.m_xyz[i] + dt * accum;
                }
                if (!project_static_periodic_aos_checked(ctx, ws.m_candidate, error)) {
                    ws.fsal_valid = false;
                    return false;
                }
                if (ctx.frozen_spins.enabled()) {
                    ctx.frozen_spins.project_onto_reference(ws.m_candidate);
                }

                // Re-evaluate adaptive error norm and candidate guard metrics AFTER Defect Correction!
                // Replace the premature predictor attempt_trace record in-place so attempt_trace
                // never retains phantom/duplicate Accepted entries when DC retries or updates metrics.
                const auto update_dc_attempt_record = [&](
                    double final_eta,
                    const AdaptiveAttemptGuardMetrics &final_guard,
                    RkAttemptDecision final_decision,
                    uint32_t final_reason,
                    double final_dt_next,
                    const AdaptiveErrorNormMetrics *final_norm_metrics) {
                    if (attempt_trace_pre_size >= ctx.stepper.attempt_trace.records.size()) {
                        return;
                    }
                    ctx.stepper.attempt_trace.records.resize(attempt_trace_pre_size + 1u);
                    auto &rec = ctx.stepper.attempt_trace.records[attempt_trace_pre_size];
                    rec.eta = final_eta;
                    rec.max_norm_defect = final_guard.max_norm_defect;
                    rec.max_spin_rotation = final_guard.max_spin_rotation;
                    rec.decision = final_decision;
                    rec.reason = final_reason;
                    rec.dt_next_seconds = final_dt_next;
                    rec.demag_solve_count =
                        ctx.poisson_demag.solves_current_step - demag_solves_before_attempt;
                    rec.demag_linear_iterations =
                        static_cast<uint32_t>(std::max(0, ctx.poisson_demag.last_iterations));
                    rec.demag_linear_residual = ctx.poisson_demag.last_residual;
                    rec.rhs_evaluations = total_rhs - rhs_before_attempt;
                    if (final_norm_metrics != nullptr) {
                        rec.error_norm_type = 2u; // mass_weighted_rms
                        rec.active_node_count = final_norm_metrics->active_node_count;
                        rec.active_measure = final_norm_metrics->active_measure;
                        rec.normalization_denominator =
                            final_norm_metrics->normalization_denominator;
                        rec.max_scaled_error = final_norm_metrics->max_scaled_error;
                        rec.weighted_rms_error = final_norm_metrics->weighted_rms_error;
                    }
                };
                if (adaptive) {
                    for (size_t i = 0; i < dof_len; ++i) {
                        double err_accum = 0.0;
                        for (int s = 0; s < tab.stages; ++s) {
                            err_accum += (tab.b_hi[s] - tab.b_lo[s]) * ws.k[s][i];
                        }
                        ws.err[i] = dt * err_accum;
                    }
                    const std::vector<double> *norm_weights =
                        &ctx.integration_weights.mfem_lumped_mass;
                    if (norm_weights->empty()) {
                        norm_weights = &ctx.mesh.node_volumes;
                    }
                    AdaptiveErrorNormMetrics dc_norm_metrics{};
                    const double dc_err_norm = compute_adaptive_error_norm_mass_weighted(
                        ws.err,
                        ctx.state.m_xyz,
                        ws.m_candidate,
                        *norm_weights,
                        ctx.mesh.magnetic_node_mask,
                        frozen_node_mask,
                        ctx.adaptive_dt.atol,
                        ctx.adaptive_dt.rtol,
                        &dc_norm_metrics);
                    AdaptiveAttemptGuardMetrics dc_guard{};
                    double dc_acceptance = 0.0;
                    if (!compute_adaptive_attempt_guard_metric(
                            ctx.adaptive_dt,
                            dc_err_norm,
                            ctx.state.m_xyz,
                            ws.m_candidate,
                            ctx.mesh.magnetic_node_mask,
                            frozen_node_mask,
                            dc_acceptance,
                            dc_guard,
                            error,
                            ctx.llb.enabled,
                            &ctx.material_fields.Ms_field,
                            ctx.material_fields.material.saturation_magnetisation,
                            ctx.material_fields.allow_zero_ms)) {
                        ctx.adaptive_dt.prev_error_norm = pre_attempt_prev_error_norm;
                        ctx.adaptive_dt.has_prev_error_norm = pre_attempt_has_prev_error_norm;
                        update_dc_attempt_record(
                            dc_acceptance,
                            dc_guard,
                            RkAttemptDecision::Failed,
                            0u,
                            dt,
                            &dc_norm_metrics);
                        ws.fsal_valid = false;
                        error = "adaptive RK defect-correction guard failed: " + error;
                        return false;
                    }
                    // Restore pre-attempt PI controller history BEFORE evaluating post-DC adaptive_pi_step
                    // so PI sees the real previous accepted step's error (never the predictor error).
                    ctx.adaptive_dt.prev_error_norm = pre_attempt_prev_error_norm;
                    ctx.adaptive_dt.has_prev_error_norm = pre_attempt_has_prev_error_norm;
                    auto dc_result = adaptive_pi_step(ctx, dt, dc_acceptance, tab.order_est);
                    const double dc_dt_next = std::min(dc_result.dt_next, mech_explicit_dt_cap);
                    if (dc_result.kind == adaptive::AdaptiveDecisionKind::failed) {
                        ctx.adaptive_dt.prev_error_norm = pre_attempt_prev_error_norm;
                        ctx.adaptive_dt.has_prev_error_norm = pre_attempt_has_prev_error_norm;
                        update_dc_attempt_record(
                            dc_acceptance,
                            dc_guard,
                            RkAttemptDecision::Failed,
                            static_cast<uint32_t>(dc_result.reason) + 1u,
                            dc_dt_next,
                            &dc_norm_metrics);
                        ws.fsal_valid = false;
                        error = std::string("adaptive RK defect-correction decision failed: ") +
                            adaptive::adaptive_decision_reason_id(dc_result.reason);
                        return false;
                    }
                    if (dc_result.kind == adaptive::AdaptiveDecisionKind::retry) {
                        ctx.adaptive_dt.prev_error_norm = pre_attempt_prev_error_norm;
                        ctx.adaptive_dt.has_prev_error_norm = pre_attempt_has_prev_error_norm;
                        update_dc_attempt_record(
                            dc_acceptance,
                            dc_guard,
                            RkAttemptDecision::Retry,
                            static_cast<uint32_t>(dc_result.reason) + 1u,
                            dc_dt_next,
                            &dc_norm_metrics);
                        attempt_cache->restore_preserving_attempt_counters();
                        if (!rollback_transport_stage_attempt(ctx, error) ||
                            !rollback_oersted_stage_attempt(ctx, error)) {
                            ws.fsal_valid = false;
                            return false;
                        }
                        attempt_identity += 1u;
                        dt = dc_dt_next;
                        ctx.base_plan.dt_seconds = dt;
                        ctx.adaptive_dt.current_dt = dt;
                        ws.fsal_valid = false;
                        rejected += 1;
                        if (rejected > ctx.adaptive_dt.max_reject) {
                            error = "adaptive RK exceeded adaptive_config.max_reject after defect correction";
                            return false;
                        }
                        retry_after_dc = true;
                    } else {
                        update_dc_attempt_record(
                            dc_acceptance,
                            dc_guard,
                            RkAttemptDecision::Accepted,
                            static_cast<uint32_t>(dc_result.reason) + 1u,
                            dc_dt_next,
                            &dc_norm_metrics);
                        stats.error_estimate = dc_acceptance;
                        stats.dt_suggested = dc_dt_next;
                        ctx.base_plan.dt_seconds = dc_dt_next;
                    }
                } else {
                    AdaptiveAttemptGuardMetrics dc_guard{};
                    double dc_acceptance = 0.0;
                    if (!compute_adaptive_attempt_guard_metric(
                            ctx.adaptive_dt,
                            0.0,
                            ctx.state.m_xyz,
                            ws.m_candidate,
                            ctx.mesh.magnetic_node_mask,
                            frozen_node_mask,
                            dc_acceptance,
                            dc_guard,
                            error,
                            ctx.llb.enabled,
                            &ctx.material_fields.Ms_field,
                            ctx.material_fields.material.saturation_magnetisation,
                            ctx.material_fields.allow_zero_ms)) {
                        update_dc_attempt_record(
                            dc_acceptance, dc_guard, RkAttemptDecision::Failed, 0u, dt, nullptr);
                        ws.fsal_valid = false;
                        error = "fixed RK defect-correction guard failed: " + error;
                        return false;
                    }
                    update_dc_attempt_record(
                        dc_acceptance, dc_guard, RkAttemptDecision::Accepted, 1u, dt, nullptr);
                }

                if (!retry_after_dc) {
                    if (!normalize_active_magnetization_aos(ctx, ws.m_candidate, error) ||
                        !project_static_periodic_aos_checked(ctx, ws.m_candidate, error)) {
                        ws.fsal_valid = false;
                        return false;
                    }
                    if (ctx.frozen_spins.enabled()) {
                        ctx.frozen_spins.project_onto_reference(ws.m_candidate);
                    }
                    for (uint32_t i = 0; i < n_nodes; ++i) {
                        m_cand_soa[0u * n_nodes + i] = ws.m_candidate[3u * i + 0u];
                        m_cand_soa[1u * n_nodes + i] = ws.m_candidate[3u * i + 1u];
                        m_cand_soa[2u * n_nodes + i] = ws.m_candidate[3u * i + 2u];
                    }
                    if (barnett_active) {
                        rt.u_stage_override = u_pred_end;
                        rt.v_stage_override = v_pred_end;
                        rt.has_stage_u_override = true;
                        rt.has_stage_v_override = true;
                        std::vector<double> k_cand_aos(dof_len, 0.0);
                        if (!evaluate_rk_stage_rhs(
                                ctx,
                                ws.m_candidate,
                                ctx.state.current_time + dt,
                                stage_identity(target_step, attempt_identity, 0x300u),
                                ws,
                                k_cand_aos,
                                nullptr,
                                nullptr,
                                nullptr,
                                &timings,
                                error)) {
                            reset_mech_stage_override();
                            ws.fsal_valid = false;
                            if (ctx.interrupt.step_interrupted) {
                                return true;
                            }
                            return false;
                        }
                        reset_mech_stage_override();
                        for (uint32_t i = 0; i < n_nodes; ++i) {
                            dm_dt_cand_soa[0u * n_nodes + i] = k_cand_aos[3u * i + 0u];
                            dm_dt_cand_soa[1u * n_nodes + i] = k_cand_aos[3u * i + 1u];
                            dm_dt_cand_soa[2u * n_nodes + i] = k_cand_aos[3u * i + 2u];
                        }
                    }
                    if (!rt.dynamic_stepper.advance_step(
                            ctx.state.current_time + dt,
                            dt,
                            m_cand_soa.data(),
                            n_nodes,
                            nullptr,
                            mech_diag,
                            error,
                            barnett_active ? dm_dt_cand_soa.data() : nullptr)) {
                        ws.fsal_valid = false;
                        return false;
                    }
                }
            }
            if (retry_after_dc) {
                continue;
            }
            rt.u_curr = rt.dynamic_stepper.u();
            rt.v_curr = rt.dynamic_stepper.v();
            if (rt.taylor_hood_active) {
                rt.p_curr = rt.dynamic_stepper.p();
            }
            if (rt.piezo_active) {
                rt.phi_curr = rt.dynamic_stepper.phi();
                rt.e_elec_j = mech_diag.e_elec_j;
                rt.h_piezo_j = mech_diag.h_piezo_j;
                rt.gauss_residual_norm = mech_diag.gauss_residual_norm;
                rt.max_abs_phi_e_v = mech_diag.max_abs_phi_e_v;
            }
            if (barnett_active) {
                rt.dm_dt_curr_soa = dm_dt_cand_soa;
            }
            rt.e_el_j = mech_diag.e_el_j;
            rt.e_kin_el_j = mech_diag.e_kin_el_j;
            rt.elastic_residual_norm = mech_diag.linear_rel_residual;
            rt.max_pressure_residual_rel = std::max(
                rt.max_pressure_residual_rel, mech_diag.pressure_residual_rel);
            rt.interface_energy_j = mech_diag.interface_energy_j;
            if (rt.green_lagrange_active) {
                rt.last_newton_iterations = mech_diag.newton_iterations;
                rt.total_newton_iterations += mech_diag.newton_iterations;
                rt.last_newton_rel_residual = mech_diag.newton_rel_residual;
                rt.min_deformation_jacobian = std::min(
                    rt.min_deformation_jacobian, mech_diag.min_deformation_jacobian);
                rt.max_green_lagrange_strain = std::max(
                    rt.max_green_lagrange_strain, mech_diag.max_green_lagrange_strain);
            }
            rt.max_pcg_iters = std::max({
                rt.max_pcg_iters,
                static_cast<uint32_t>(std::max(0, mech_diag.linear_iterations)),
                rt.dynamic_stepper.max_pcg_iters(),
            });
            rt.dt_refactor_count = rt.dynamic_stepper.dt_refactor_count();
            if (!mech_diag.resolved_linear_solver.empty()) {
                rt.resolved_linear_solver = mech_diag.resolved_linear_solver;
            }
            final_stage_cache_valid = false;
        }
        if (final_stage_cache_valid) {
            auto &validity = ws.endpoint_telemetry.cache_validity;
            validity.state =
                ws.m_candidate.size() == ws.m_stage.size() &&
                std::equal(ws.m_candidate.cbegin(), ws.m_candidate.cend(), ws.m_stage.cbegin());
            validity.time = validity.state && last_stage_samples_accepted_endpoint(tab);
            // Brown noise is cached for the current accepted interval, so it
            // is valid for this endpoint but is deliberately excluded from
            // the next-step FSAL gate. Callback realizations are stage-identity
            // and mutable-source aware; they require an explicit endpoint
            // evaluation instead of assuming the last stage is reusable.
            // When a stage callback participates in the revision protocol
            // (nonzero stage_source_state_revision), the endpoint field is
            // deterministically reusable as long as the state m matches the
            // last-stage sample.  A zero revision is the legacy unknown
            // sentinel requiring a full refresh.
            validity.dynamic_sources = validity.time &&
                (!ctx.oersted.has_stage_callback ||
                 ctx.oersted.stage_source_state_revision != 0);
            validity.transport = validity.time &&
                (!ctx.stage_transport.has_stage_callback ||
                 ctx.stage_transport.stage_source_state_revision != 0) &&
                !(ctx.tunnel_transport.enabled &&
                  (ctx.tunnel_transport.circuit_enabled || ctx.tunnel_transport.oersted_enabled)) &&
                !ctx.tier2_spin_transport.enabled;
            validity.projection = validity.state;
            final_stage_cache_valid = validity.valid();
        }
        if (poll_interrupt(ctx)) {
            ws.fsal_valid = false;
            return true;
        }
        if (rk_step_inject_failure(
                ctx,
                RkStepFailurePoint::AfterCandidateMagnetization,
                error)) {
            ws.fsal_valid = false;
            return false;
        }

        // Re-check rk_rhs_allows_fsal_reuse(ctx) after stage evaluations have
        // populated stage_source_state_revision so Step 1 can already seed
        // FSAL for Step 2 when callbacks publish a nonzero revision.
        if (tab.fsal && rk_rhs_allows_fsal_reuse(ctx) && final_stage_cache_valid) {
            std::swap(ws.k[0], ws.k[tab.stages - 1]);
            ws.fsal_valid = true;
        } else {
            ws.fsal_valid = false;
        }

        break;
    }

    auto &endpoint_telemetry = ws.endpoint_telemetry;
    endpoint_telemetry.final_refresh_reason = endpoint_refresh_reason(
        tab,
        endpoint_telemetry.cache_validity);
    const uint32_t demag_solves_before_endpoint_refresh =
        ctx.poisson_demag.solves_current_step;
    if (final_stage_cache_valid) {
        endpoint_telemetry.endpoint_cache_hits += 1u;
        std::swap(ctx.exchange.h_xyz, ws.h_ex_tmp);
        std::swap(ctx.demag.h_xyz, ws.h_demag_tmp);
        std::swap(ctx.effective_field.h_xyz, ws.h_eff_tmp);
    } else {
        endpoint_telemetry.endpoint_refreshes += 1u;
        if (!evaluate_tunnel_transport_stage(
                ctx,
                ws.m_candidate,
                ctx.state.current_time + dt,
                stage_identity(target_step, attempt_identity, 0xffffu),
                error)) {
            if (ctx.interrupt.step_interrupted) {
                ws.fsal_valid = false;
                return true;
            }
            return false;
        }
        if (!evaluate_tier2_spin_transport_stage(
                ctx,
                ws.m_candidate,
                ctx.state.current_time + dt,
                stage_identity(target_step, attempt_identity, 0xffffu),
                error)) {
            if (ctx.interrupt.step_interrupted) {
                ws.fsal_valid = false;
                return true;
            }
            return false;
        }
        if (!compute_effective_fields_for_magnetization(
                ctx,
                ws.m_candidate,
                ctx.state.current_time + dt,
                ws.h_ex_tmp,
                ws.h_demag_tmp,
                ws.h_eff_tmp,
                &exchange_energy_final,
                &demag_energy_final,
                true,
                &timings,
                error,
                stage_identity(target_step, attempt_identity, 0xffffu))) {
            if (ctx.interrupt.step_interrupted) {
                ws.fsal_valid = false;
                return true;
            }
            return false;
        }
        endpoint_telemetry.extra_poisson_solves +=
            static_cast<uint64_t>(
                ctx.poisson_demag.solves_current_step -
                demag_solves_before_endpoint_refresh);
        if (rk_step_inject_failure(
                ctx,
                RkStepFailurePoint::DuringFinalFieldRefresh,
                error)) {
            ws.fsal_valid = false;
            return false;
        }
        std::swap(ctx.exchange.h_xyz, ws.h_ex_tmp);
        std::swap(ctx.demag.h_xyz, ws.h_demag_tmp);
        std::swap(ctx.effective_field.h_xyz, ws.h_eff_tmp);
    }
    if (final_stage_cache_valid && rk_step_inject_failure(
            ctx,
            RkStepFailurePoint::DuringFinalFieldRefresh,
            error)) {
        ws.fsal_valid = false;
        return false;
    }
    mech_guard.commit();
    ctx.state.m_xyz.swap(ws.m_candidate);
    if (ctx.frozen_spins.enabled()) {
        ctx.frozen_spins.project_onto_reference(ctx.state.m_xyz);
    }
    commit_tunnel_transport_accepted_step(ctx, ctx.state.current_time, dt);
    ctx.state.current_time += dt;
    ctx.state.step_count += 1;
    ctx.exchange.mfem.ready = true;

    double max_rhs_final = 0.0;
    if (final_stage_cache_valid) {
        const auto &final_rhs = ws.fsal_valid ? ws.k[0] : ws.k[tab.stages - 1];
        max_rhs_final = max_norm_aos_masked(final_rhs, ctx.mesh.magnetic_node_mask);
    } else {
        if (!materialize_transport_stage_rhs(
                ctx,
                ctx.state.m_xyz,
                ctx.state.current_time,
                stage_identity(target_step, attempt_identity, 0xffffu),
                error)) {
            ws.fsal_valid = false;
            return false;
        }
        ScopedPhaseTimer timer(&timings.rhs_wall_time_ns);
        llg_rhs_aos(ctx.state.m_xyz, ctx.effective_field.h_xyz,
                    ctx.material_fields.material.gyromagnetic_ratio, ctx.material_fields.material.damping,
                    ctx.material_fields.alpha_field.empty() ? nullptr : &ctx.material_fields.alpha_field,
                    ctx.base_plan.precession_enabled,
                    ws.k[0], max_rhs_final, &ctx.mesh.magnetic_node_mask);
        add_stt_rhs_aos(ctx, ctx.state.m_xyz, ws.k[0], max_rhs_final, ws.stt);
        add_sot_rhs_aos(
            ctx,
            ctx.state.m_xyz,
            ws.k[0],
            max_rhs_final,
            ctx.state.current_time,
            ctx.zeeman.stage_start_time_s);
        add_transport_stage_rhs(ctx, ctx.state.m_xyz, ws.k[0], max_rhs_final);
        add_cpu_barnett_direct_torque_aos(ctx, ctx.state.m_xyz, ws.k[0], max_rhs_final);
        add_interface_stt_rhs_aos(ctx, ctx.tunnel_transport.stt, ctx.state.m_xyz, ws.k[0], max_rhs_final);
        add_tier2_spin_transport_rhs_aos(ctx, ctx.state.m_xyz, ws.k[0], max_rhs_final);
        zero_non_magnetic_nodes_aos(ws.k[0], ctx.mesh.magnetic_node_mask);
        if (ctx.frozen_spins.enabled()) {
            ctx.frozen_spins.zero_frozen_rhs(ws.k[0]);
        }
        max_rhs_final = max_norm_aos_masked(ws.k[0], ctx.mesh.magnetic_node_mask);
        total_rhs += 1;
        endpoint_telemetry.final_rhs_evaluations += 1u;
    }

    stats.step = ctx.state.step_count;
    stats.time_seconds = ctx.state.current_time;
    stats.dt_seconds = dt;
    stats.exchange_energy_joules = exchange_energy_final;
    stats.demag_energy_joules = demag_energy_final;
    fill_common_step_metrics(ctx, stats, max_rhs_final, &timings);
    stats.rejected_attempts = rejected;
    stats.rhs_evaluations = total_rhs;
    stats.fsal_reused = fsal_used ? 1 : 0;
    apply_phase_timings(stats, timings);
    stats.wall_time_ns = elapsed_ns(wall_start);
    endpoint_telemetry.accepted_step_wall_time_ns = stats.wall_time_ns;
    update_stage_completion_from_stats(ctx, stats);

    return true;
}
#endif

} // namespace fullmag::fem
