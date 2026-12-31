// ── GPU CUDA RK attempt loop source contract ───────────────────────────
// This source owns the fixed/adaptive accepted-attempt loop for device RK,
// including stage-attempt dispatch, embedded error-norm evaluation, delegated
// accept/reject decisions, rejected-attempt restore, and accepted-attempt
// result publication. It does not own step preflight, RK planning, RHS
// assembly internals, per-integrator stage sequences, accepted-step
// finalization, final statistics, interaction kernels, or C ABI entrypoints.

#include "gpu/cuda/integrators/rk/rk_attempt_loop.hpp"

#include "context.hpp"
#include "core/fem_rk_stage_time.hpp"
#include "gpu/cuda/integrators/rk/rk_adaptive_decision_readback.hpp"
#include "gpu/cuda/integrators/rk/rk_adaptive_runtime.hpp"
#include "gpu/cuda/integrators/rk/rk_error_norm_runtime.hpp"
#include "gpu/cuda/integrators/rk/rk_component_copy.hpp"
#include "gpu/cuda/integrators/rk/rk_fsal_policy.hpp"
#include "gpu/cuda/integrators/rk/rk_rhs_runtime.hpp"
#include "gpu/cuda/integrators/rk/rk_stage_schedule.hpp"
#include "cpu/mfem/integrators/rk_step_transaction.hpp"
#include "gpu/cuda/mechanics/mechanical_state.hpp"
#include "gpu/cuda/runtime/execution_receipt.hpp"
#include "gpu/cuda/runtime/performance_counters.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <limits>
#include <memory>
#include <string>

namespace fullmag::fem {

namespace {

class ReceiptAttemptGuard {
public:
    ReceiptAttemptGuard(
        FemGpuExecutionReceiptRuntimeState &receipt,
        const fullmag_fem_transfer_audit &transfer)
        : receipt_(receipt)
    {
        gpu_execution_receipt_begin_attempt(receipt_, transfer);
    }

    ~ReceiptAttemptGuard()
    {
        if (active_) {
            gpu_execution_receipt_fail_attempt(receipt_);
        }
    }

    void reject()
    {
        gpu_execution_receipt_reject_attempt(receipt_);
        active_ = false;
    }

    void release()
    {
        active_ = false;
    }

private:
    FemGpuExecutionReceiptRuntimeState &receipt_;
    bool active_ = true;
};

class PerformanceAttemptGuard {
public:
    PerformanceAttemptGuard(GpuPerformanceCounterState &state, uint64_t step)
        : state_(state)
    {
        gpu_performance_begin_attempt(state_, step);
    }

    ~PerformanceAttemptGuard()
    {
        if (active_) {
            gpu_performance_fail_attempt(state_);
        }
    }

    void reject()
    {
        gpu_performance_reject_attempt(state_);
        active_ = false;
    }

    void release()
    {
        active_ = false;
    }

private:
    GpuPerformanceCounterState &state_;
    bool active_ = true;
};

class GpuMechStepScopeGuard {
public:
    GpuMechStepScopeGuard(Context &ctx, bool enabled)
        : ctx_(ctx), enabled_(enabled)
    {
    }

    ~GpuMechStepScopeGuard()
    {
        if (enabled_ && !committed_) {
            finish_gpu_mechanics_hermite_dc_pass(ctx_);
            std::string ignored;
            restore_gpu_mechanics_snapshot(ctx_, ignored);
        }
    }

    void commit() noexcept { committed_ = true; }

private:
    Context &ctx_;
    bool enabled_ = false;
    bool committed_ = false;
};

std::string format_scientific(double value)
{
    char buffer[64];
    std::snprintf(buffer, sizeof(buffer), "%.6e", value);
    return std::string(buffer);
}

} // namespace

bool gpu_rk_run_accepted_attempt_loop(
    Context &ctx,
    const ExplicitTableau &tableau,
    cudaStream_t stream,
    int n,
    int blocks,
    bool is_heun,
    bool is_rk4,
    bool is_rk23,
    bool is_rk45,
    bool adaptive,
    bool fsal_method,
    double dt_seconds,
    GpuRkAcceptedAttemptResult &result,
    std::string &reason)
{
    result = {};
    auto &gpu = ctx.gpu_state.device;
    double active_dt = dt_seconds;
    double error_estimate = 0.0;
    double suggested_dt = dt_seconds;
    uint32_t rejected_attempts = 0;
    uint32_t total_stage_rhs_evaluations = 0;
    bool fsal_reused = false;
    ctx.stepper.attempt_trace.records.clear();

    const bool mech_active = gpu_mechanics_is_active(ctx);
    const bool mech_elasto_active =
        mech_active && ctx.gpu_mechanics->mode == kFemMechModeElastodynamics;
    const double mech_explicit_dt_cap =
        (adaptive && mech_elasto_active &&
         ctx.gpu_mechanics->time_scheme == kFemMechTimeSchemeCentralDifference &&
         std::isfinite(ctx.gpu_mechanics->cfl_max_dt_s) &&
         ctx.gpu_mechanics->cfl_max_dt_s > 0.0)
            ? (0.90 * ctx.gpu_mechanics->cfl_max_dt_s)
            : std::numeric_limits<double>::infinity();
    if (std::isfinite(mech_explicit_dt_cap) && active_dt > mech_explicit_dt_cap) {
        active_dt = mech_explicit_dt_cap;
        ctx.adaptive_dt.current_dt = active_dt;
    }
    if (mech_active) {
        if (!capture_gpu_mechanics_snapshot(ctx, reason)) {
            return false;
        }
    }
    GpuMechStepScopeGuard mech_guard(ctx, mech_active);

    for (;;) {
        if (mech_active) {
            if (!restore_gpu_mechanics_snapshot(ctx, reason)) {
                return false;
            }
        }
        ReceiptAttemptGuard receipt_attempt(
            ctx.gpu_state.execution_receipt,
            ctx.transfer_audit.audit.counters);
        PerformanceAttemptGuard performance_attempt(
            ctx.gpu_state.performance_counters,
            ctx.state.step_count + 1u);
        ctx.adaptive_dt.current_dt = active_dt;
        const uint32_t demag_solves_before_attempt = ctx.poisson_demag.solves_current_step;
        const double pre_attempt_prev_error_norm = ctx.adaptive_dt.prev_error_norm;
        const bool pre_attempt_has_prev_error_norm = ctx.adaptive_dt.has_prev_error_norm;
        const size_t attempt_trace_pre_size = ctx.stepper.attempt_trace.records.size();
        const uint32_t rhs_before_attempt = total_stage_rhs_evaluations;
        std::unique_ptr<RkAttemptCacheSnapshot> attempt_cache;
        if (adaptive) {
            attempt_cache = std::make_unique<RkAttemptCacheSnapshot>(ctx);
        }
        GpuRkStageAttemptResult stage_attempt{};
        if (!gpu_rk_run_stage_attempt(
                ctx,
                stream,
                n,
                is_heun,
                is_rk4,
                is_rk23,
                is_rk45,
                adaptive,
                fsal_method,
                active_dt,
                stage_attempt,
                reason)) {
            const std::string failure_reason = reason;
            if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                return false;
            }
            reason = failure_reason;
            return false;
        }
        total_stage_rhs_evaluations += stage_attempt.rhs_evaluations;
        fsal_reused = stage_attempt.fsal_reused;
        GpuPerformanceCounterDelta performance_delta{};
        performance_delta.rhs_evaluations = stage_attempt.rhs_evaluations;
        if (ctx.poisson_demag.gpu_demag_mode != FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON &&
            ctx.poisson_demag.gpu_demag_mode != FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM) {
            // Device Poisson and device FEM/BEM report each solve at their
            // owner; other demag families retain stage-level accounting.
            performance_delta.demag_solves =
                ctx.poisson_demag.solves_current_step - demag_solves_before_attempt;
        }
        gpu_performance_note(ctx.gpu_state.performance_counters, performance_delta);

        if (adaptive) {
            if (!gpu_rk_reduce_adaptive_error_norm_device(
                    ctx,
                    tableau,
                    active_dt,
                    stream,
                    n,
                    blocks,
                    reason)) {
                const std::string failure_reason = reason;
                if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                    return false;
                }
                reason = failure_reason;
                return false;
            }
            GpuAdaptiveDecisionReadback adaptive_decision{};
            if (!gpu_rk_read_adaptive_error_norm_decision_host(
                    ctx,
                    stream,
                    active_dt,
                    tableau.order_est,
                    adaptive_decision,
                    reason)) {
                const std::string failure_reason = reason;
                if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                    return false;
                }
                reason = failure_reason;
                return false;
            }
            error_estimate = adaptive_decision.error_norm;
            const auto adaptive_result = adaptive_decision.adaptive_result;
            suggested_dt = adaptive_result.dt_next;
            if (ctx.stepper.attempt_trace.records.size() >= RkAttemptTraceState::max_records) {
                reason = "adaptive GPU RK attempt trace capacity exceeded";
                return false;
            }
            ctx.stepper.attempt_trace.records.push_back({
                static_cast<uint64_t>(ctx.stepper.attempt_trace.records.size()),
                ctx.state.step_count + 1u,
                ctx.state.current_time,
                active_dt,
                error_estimate,
                adaptive_decision.max_norm_defect,
                adaptive_decision.max_spin_rotation,
                adaptive_result.kind == adaptive::AdaptiveDecisionKind::accepted
                    ? RkAttemptDecision::Accepted
                    : adaptive_result.kind == adaptive::AdaptiveDecisionKind::retry
                        ? RkAttemptDecision::Retry
                        : RkAttemptDecision::Failed,
                static_cast<uint32_t>(adaptive_result.reason) + 1u,
                adaptive_result.dt_next,
                ctx.poisson_demag.solves_current_step - demag_solves_before_attempt,
                static_cast<uint32_t>(ctx.poisson_demag.last_iterations > 0
                    ? ctx.poisson_demag.last_iterations : 0),
                ctx.poisson_demag.last_residual,
                total_stage_rhs_evaluations - rhs_before_attempt,
                tableau.order_est,
            });
            if (adaptive_result.kind == adaptive::AdaptiveDecisionKind::failed) {
                if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                    return false;
                }
                reason = std::string("GPU adaptive RK decision failed: ") +
                    adaptive::adaptive_decision_reason_id(adaptive_result.reason);
                return false;
            }
            if (adaptive_result.kind == adaptive::AdaptiveDecisionKind::retry) {
                if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                    return false;
                }
                attempt_cache->restore_preserving_attempt_counters();
                if (!rk_restore_active_step_device_checkpoint(ctx, reason)) {
                    return false;
                }
                // The checkpoint restored the same accepted m, time and k0.
                // Keep an already valid derivative only under the existing
                // source policy; fields and Poisson guesses stay invalid.
                gpu_rk_retain_restored_fsal_on_retry(ctx);
                active_dt = std::min(adaptive_result.dt_next, mech_explicit_dt_cap);
                ctx.base_plan.dt_seconds = active_dt;
                ctx.adaptive_dt.current_dt = active_dt;
                rejected_attempts += 1;
                receipt_attempt.reject();
                performance_attempt.reject();
                if (rejected_attempts > ctx.adaptive_dt.max_reject) {
                    reason =
                        "adaptive GPU RK exceeded adaptive_config.max_reject rejected attempts "
                        "before accepting a step; last error_norm=" +
                        format_scientific(error_estimate) +
                        ", dt=" + format_scientific(active_dt) +
                        ", dt_min=" + format_scientific(ctx.adaptive_dt.dt_min);
                    gpu.rk.fsal_valid = false;
                    return false;
                }
                continue;
            }
            if (std::isfinite(mech_explicit_dt_cap) && suggested_dt > mech_explicit_dt_cap) {
                suggested_dt = mech_explicit_dt_cap;
            }
            ctx.base_plan.dt_seconds = suggested_dt;
        } else {
            error_estimate = 0.0;
            suggested_dt = active_dt;
            ctx.stepper.attempt_trace.records.push_back({
                0u,
                ctx.state.step_count + 1u,
                ctx.state.current_time,
                active_dt,
                0.0,
                0.0,
                0.0,
                RkAttemptDecision::Accepted,
                1u,
                active_dt,
                ctx.poisson_demag.solves_current_step - demag_solves_before_attempt,
                static_cast<uint32_t>(ctx.poisson_demag.last_iterations > 0
                    ? ctx.poisson_demag.last_iterations : 0),
                ctx.poisson_demag.last_residual,
                total_stage_rhs_evaluations - rhs_before_attempt,
                tableau.order_est,
            });
        }
        if (is_rk45 && gpu.rk.endpoint_valid) {
            gpu_rk_forget_demag_field(gpu.rk);
            if (!gpu_rk_copy_component_device(
                    gpu.rk.error,
                    gpu.magnetization.m,
                    gpu.lifecycle.node_count,
                    stream,
                    "cudaMemcpyAsync GPU DP54 exact endpoint promotion",
                    reason)) {
                return false;
            }
            // Keep the endpoint token alive until accepted-step finalization
            // consumes k6.  The copy makes the authoritative state bitwise
            // identical to the normalized endpoint used for that RHS.
        }
        if (mech_elasto_active) {
            auto resolve_barnett_dm_dt_next =
                [&](FemGpuComponentField &scratch_view,
                    const FemGpuComponentField *&out_dm_dt_next) -> bool {
                out_dm_dt_next = nullptr;
                if (!ctx.gpu_mechanics->has_barnett) {
                    return true;
                }
                if (is_rk45) {
                    out_dm_dt_next = &gpu.rk.k[6];
                    return true;
                }
                if (is_rk23 && adaptive) {
                    out_dm_dt_next = &gpu.rk.k[3];
                    return true;
                }
                // Heun / RK4 / fixed RK23: evaluate exact endpoint dm/dt at (m_{n+1}, t_n + dt)
                // directly into the pre-allocated Barnett buffer (zero allocations, zero D2H!).
                double *buf = ctx.gpu_mechanics->d_dm_dt_parent;
                const int np = ctx.gpu_mechanics->n_parent_nodes;
                if (buf != nullptr && np == n) {
                    scratch_view.x = buf;
                    scratch_view.y = buf + np;
                    scratch_view.z = buf + 2 * np;
                    if (!gpu_rk_compute_rhs_for_magnetization(
                            ctx,
                            gpu.magnetization.m,
                            scratch_view,
                            stream,
                            n,
                            rk_stage_time(ctx, active_dt),
                            "launch GPU RK Barnett endpoint dm/dt",
                            reason, false, /*incoming=*/true)) {
                        return false;
                    }
                    out_dm_dt_next = &scratch_view;
                }
                return true;
            };

            FemGpuComponentField barnett_dmdt_scratch{};
            const FemGpuComponentField *dm_dt_next_ptr = nullptr;
            if (!resolve_barnett_dm_dt_next(barnett_dmdt_scratch, dm_dt_next_ptr)) {
                const std::string failure_reason = reason;
                if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                    return false;
                }
                reason = failure_reason;
                return false;
            }

            bool used_fpcg = false;
            if (!advance_gpu_mechanics_elastodynamics(
                    ctx,
                    gpu.magnetization.m,
                    ctx.state.current_time,
                    active_dt,
                    used_fpcg,
                    reason,
                    dm_dt_next_ptr,
                    &gpu.rk.m_backup,
                    &gpu.rk.k[0])) {
                const std::string failure_reason = reason;
                if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                    return false;
                }
                reason = failure_reason;
                return false;
            }
            if (ctx.gpu_mechanics->strong_coupling_corrector &&
                ctx.gpu_mechanics->time_scheme != kFemMechTimeSchemeCentralDifference) {
                gpu_rk_forget_demag_field(gpu.rk);
                if (!prepare_gpu_mechanics_hermite_dc_pass(
                        ctx, ctx.state.current_time, active_dt, reason) ||
                    !gpu_rk_copy_component_device(
                        gpu.rk.m_backup,
                        gpu.magnetization.m,
                        gpu.lifecycle.node_count,
                        stream,
                        "cudaMemcpyAsync GPU RK DC restore m_n",
                        reason)) {
                    finish_gpu_mechanics_hermite_dc_pass(ctx);
                    return false;
                }
                GpuRkStageAttemptResult dc_stage_attempt{};
                const bool dc_stage_ok = gpu_rk_run_stage_attempt(
                    ctx,
                    stream,
                    n,
                    is_heun,
                    is_rk4,
                    is_rk23,
                    is_rk45,
                    adaptive,
                    false,
                    active_dt,
                    dc_stage_attempt,
                    reason);
                if (!dc_stage_ok) {
                    finish_gpu_mechanics_hermite_dc_pass(ctx);
                    const std::string failure_reason = reason;
                    if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                        return false;
                    }
                    reason = failure_reason;
                    return false;
                }
                total_stage_rhs_evaluations += dc_stage_attempt.rhs_evaluations;
                GpuPerformanceCounterDelta dc_perf_delta{};
                dc_perf_delta.rhs_evaluations = dc_stage_attempt.rhs_evaluations;
                gpu_performance_note(ctx.gpu_state.performance_counters, dc_perf_delta);

                if (adaptive) {
                    ctx.adaptive_dt.prev_error_norm = pre_attempt_prev_error_norm;
                    ctx.adaptive_dt.has_prev_error_norm = pre_attempt_has_prev_error_norm;
                    if (!gpu_rk_reduce_adaptive_error_norm_device(
                            ctx, tableau, active_dt, stream, n, blocks, reason)) {
                        finish_gpu_mechanics_hermite_dc_pass(ctx);
                        const std::string failure_reason = reason;
                        if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                            return false;
                        }
                        reason = failure_reason;
                        return false;
                    }
                    GpuAdaptiveDecisionReadback dc_decision{};
                    if (!gpu_rk_read_adaptive_error_norm_decision_host(
                            ctx, stream, active_dt, tableau.order_est, dc_decision, reason)) {
                        finish_gpu_mechanics_hermite_dc_pass(ctx);
                        const std::string failure_reason = reason;
                        if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                            return false;
                        }
                        reason = failure_reason;
                        return false;
                    }
                    error_estimate = dc_decision.error_norm;
                    const auto dc_res = dc_decision.adaptive_result;
                    suggested_dt = dc_res.dt_next;
                    if (std::isfinite(mech_explicit_dt_cap) && suggested_dt > mech_explicit_dt_cap) {
                        suggested_dt = mech_explicit_dt_cap;
                    }
                    if (attempt_trace_pre_size < ctx.stepper.attempt_trace.records.size()) {
                        ctx.stepper.attempt_trace.records.resize(attempt_trace_pre_size + 1u);
                        auto &rec = ctx.stepper.attempt_trace.records[attempt_trace_pre_size];
                        rec.eta = error_estimate;
                        rec.max_norm_defect = dc_decision.max_norm_defect;
                        rec.max_spin_rotation = dc_decision.max_spin_rotation;
                        rec.decision = dc_res.kind == adaptive::AdaptiveDecisionKind::accepted
                            ? RkAttemptDecision::Accepted
                            : dc_res.kind == adaptive::AdaptiveDecisionKind::retry
                                ? RkAttemptDecision::Retry
                                : RkAttemptDecision::Failed;
                        rec.reason = static_cast<uint32_t>(dc_res.reason) + 1u;
                        rec.dt_next_seconds = suggested_dt;
                        rec.rhs_evaluations = total_stage_rhs_evaluations - rhs_before_attempt;
                    }
                    if (dc_res.kind == adaptive::AdaptiveDecisionKind::failed) {
                        finish_gpu_mechanics_hermite_dc_pass(ctx);
                        if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                            return false;
                        }
                        reason = std::string("GPU adaptive RK DC decision failed: ") +
                            adaptive::adaptive_decision_reason_id(dc_res.reason);
                        return false;
                    }
                    if (dc_res.kind == adaptive::AdaptiveDecisionKind::retry) {
                        finish_gpu_mechanics_hermite_dc_pass(ctx);
                        if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                            return false;
                        }
                        attempt_cache->restore_preserving_attempt_counters();
                        if (!rk_restore_active_step_device_checkpoint(ctx, reason)) {
                            return false;
                        }
                        gpu_rk_retain_restored_fsal_on_retry(ctx);
                        active_dt = suggested_dt;
                        ctx.base_plan.dt_seconds = active_dt;
                        ctx.adaptive_dt.current_dt = active_dt;
                        rejected_attempts += 1;
                        receipt_attempt.reject();
                        performance_attempt.reject();
                        if (rejected_attempts > ctx.adaptive_dt.max_reject) {
                            reason =
                                "adaptive GPU RK DC exceeded adaptive_config.max_reject rejected attempts";
                            gpu.rk.fsal_valid = false;
                            return false;
                        }
                        continue;
                    }
                    ctx.base_plan.dt_seconds = suggested_dt;
                }
                if (is_rk45 && gpu.rk.endpoint_valid) {
                    gpu_rk_forget_demag_field(gpu.rk);
                    if (!gpu_rk_copy_component_device(
                            gpu.rk.error,
                            gpu.magnetization.m,
                            gpu.lifecycle.node_count,
                            stream,
                            "cudaMemcpyAsync GPU DP54 DC endpoint promotion",
                            reason)) {
                        finish_gpu_mechanics_hermite_dc_pass(ctx);
                        return false;
                    }
                }
                const FemGpuComponentField *dc_dm_dt_next_ptr = nullptr;
                const bool dc_dmdt_ok = resolve_barnett_dm_dt_next(barnett_dmdt_scratch, dc_dm_dt_next_ptr);
                finish_gpu_mechanics_hermite_dc_pass(ctx);
                if (!dc_dmdt_ok) {
                    const std::string failure_reason = reason;
                    if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                        return false;
                    }
                    reason = failure_reason;
                    return false;
                }
                if (!advance_gpu_mechanics_elastodynamics(
                        ctx,
                        gpu.magnetization.m,
                        ctx.state.current_time,
                        active_dt,
                        used_fpcg,
                        reason,
                        dc_dm_dt_next_ptr,
                        &gpu.rk.m_backup,
                        &gpu.rk.k[0])) {
                    const std::string failure_reason = reason;
                    if (!gpu_rk_restore_adaptive_reject_magnetization_device(gpu, stream, reason)) {
                        return false;
                    }
                    reason = failure_reason;
                    return false;
                }
            }
        }
        mech_guard.commit();
        performance_attempt.release();
        receipt_attempt.release();
        break;
    }

    result.active_dt = active_dt;
    result.error_estimate = error_estimate;
    result.suggested_dt = suggested_dt;
    result.rejected_attempts = rejected_attempts;
    result.total_stage_rhs_evaluations = total_stage_rhs_evaluations;
    result.fsal_reused = fsal_reused;
    return true;
}

} // namespace fullmag::fem
