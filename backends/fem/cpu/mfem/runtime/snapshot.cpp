/*
 * Snapshot runtime source contract.
 *
 * This source owns on-demand native FEM snapshot assembly for current
 * magnetization, fields, torques, energy, and stop metrics. It does not own steady-state integration, state I/O primitives, common step metrics, or field-refresh policy.
 */

#include "cpu/mfem/runtime/snapshot.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/interactions/stt.hpp"
#include "cpu/mfem/interactions/transport_stage.hpp"
#include "cpu/mfem/transport/tier2_spin_transport.hpp"
#include "cpu/mfem/interactions/sot.hpp"
#include "cpu/mfem/integrators/rk_stage_rhs.hpp"
#include "cpu/mfem/interactions/demag_poisson.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"
#include "cpu/mfem/runtime/state_io.hpp"
#include "cpu/mfem/runtime/step_metrics.hpp"
#include "fem_common.hpp"
#include "gpu/cuda/demag_poisson/stage_compute.hpp"
#include "gpu/cuda/integrators/rk/rk.hpp"
#include "gpu/cuda/runtime/execution_receipt.hpp"
#include "gpu/cuda/state/gpu_state.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"

#include <algorithm>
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

bool strict_gpu_snapshot_path(const fullmag::fem::Context &ctx)
{
    return ctx.gpu_state.device.lifecycle.allocated;
}

// Diagnostic calculations may update their scratch state even when they fail.
template <typename State>
class ScopedSnapshotState {
public:
    ScopedSnapshotState(State &slot, State replacement)
        : slot_(slot), saved_(std::move(slot))
    {
        slot_ = std::move(replacement);
    }

    ~ScopedSnapshotState() { slot_ = std::move(saved_); }
    ScopedSnapshotState(const ScopedSnapshotState &) = delete;
    ScopedSnapshotState &operator=(const ScopedSnapshotState &) = delete;

private:
    State &slot_;
    State saved_;
};

class ScopedFreshDemagInitialGuessIntent {
public:
    explicit ScopedFreshDemagInitialGuessIntent(fullmag::fem::Context &ctx)
        : ctx_(ctx), saved_(ctx.poisson_demag.fresh_initial_guess_required)
    {
    }

    ~ScopedFreshDemagInitialGuessIntent()
    {
        ctx_.poisson_demag.fresh_initial_guess_required = saved_;
    }

    ScopedFreshDemagInitialGuessIntent(const ScopedFreshDemagInitialGuessIntent &) = delete;
    ScopedFreshDemagInitialGuessIntent &operator=(
        const ScopedFreshDemagInitialGuessIntent &) = delete;

private:
    fullmag::fem::Context &ctx_;
    bool saved_;
};

void zero_disabled_host_field(std::vector<double> &host_xyz, size_t dof_len)
{
    if (host_xyz.size() != dof_len) {
        host_xyz.assign(dof_len, 0.0);
    } else {
        std::fill(host_xyz.begin(), host_xyz.end(), 0.0);
    }
}

bool download_gpu_snapshot_fields(fullmag::fem::Context &ctx, std::string &error)
{
    auto &gpu = ctx.gpu_state.device;
    const size_t dof_len = static_cast<size_t>(gpu.lifecycle.dof_len);
    if (ctx.demag.enabled &&
        (ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
         ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM) &&
        !fullmag::fem::recover_device_demag_visual_field(
            ctx,
            ctx.gpu_state.cuda.compute_stream,
            error)) {
        error = "GPU snapshot full-domain demag recovery failed: " + error;
        return false;
    }

    const auto sync_or_zero = [&](bool active,
                                  const fullmag::fem::FemGpuComponentField &field,
                                  std::vector<double> &host_xyz,
                                  const char *label) -> bool {
        if (!active) {
            zero_disabled_host_field(host_xyz, dof_len);
            return true;
        }
        return fullmag::fem::gpu_state_download_component_aos_packed(
            gpu,
            field,
            host_xyz,
            ctx.transfer_audit.audit,
            ctx.gpu_state.cuda.compute_stream,
            label,
            error);
    };

    const bool has_interfacial_dmi =
        ctx.dmi.interfacial_enabled || ctx.dmi.rotated_interfacial_enabled;
    const bool has_oersted =
        ctx.oersted.has_cylinder || ctx.oersted.has_explicit_field ||
        ctx.oersted.has_stage_callback;
    const bool has_thermal = ctx.thermal_brown.temperature > 0.0;

    if (!sync_or_zero(ctx.exchange.enabled, gpu.fields.h_ex, ctx.exchange.h_xyz, "h_ex") ||
        !sync_or_zero(ctx.demag.enabled, gpu.fields.h_demag, ctx.demag.h_xyz, "h_demag") ||
        !sync_or_zero(ctx.zeeman.has_external_field, gpu.fields.h_ext, ctx.zeeman.h_ext_xyz, "h_ext") ||
        !sync_or_zero(true, gpu.fields.h_eff, ctx.effective_field.h_xyz, "h_eff") ||
        !sync_or_zero(ctx.anisotropy.uniaxial_enabled, gpu.fields.h_ani, ctx.anisotropy.h_uniaxial_xyz, "h_ani") ||
        !sync_or_zero(ctx.anisotropy.cubic_enabled, gpu.fields.h_cubic_ani, ctx.anisotropy.h_cubic_xyz, "h_cubic_ani") ||
        !sync_or_zero(has_interfacial_dmi, gpu.fields.h_dmi, ctx.dmi.h_interfacial_xyz, "h_dmi") ||
        !sync_or_zero(ctx.dmi.bulk_enabled, gpu.fields.h_bulk_dmi, ctx.dmi.h_bulk_xyz, "h_bulk_dmi") ||
        !sync_or_zero(has_oersted, gpu.fields.h_oe, ctx.oersted.h_xyz, "h_oe") ||
        !sync_or_zero(has_thermal, gpu.fields.h_therm, ctx.thermal_brown.h_xyz, "h_therm") ||
        !sync_or_zero(ctx.magnetoelastic.enabled, gpu.fields.h_mel, ctx.magnetoelastic.h_xyz, "h_mel")) {
        error = "GPU snapshot field readback failed: " + error;
        return false;
    }
    fullmag::fem::update_demag_poisson_visual_effective_field(
        ctx,
        ctx.effective_field.h_xyz,
        ctx.demag.h_xyz);
    return true;
}
#endif

} // namespace

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
bool context_static_field_probe_mfem(
    Context &ctx,
    fullmag_fem_step_stats &stats,
    std::string &error)
{
    if (!ctx.mfem_context.ready || ctx.state.step_count != 0 ||
        !has_any_field_or_direct_torque_term(ctx)) {
        error = "static FEM field probe requires an initialized magnetic state at step zero";
        return false;
    }
    if (!strict_gpu_snapshot_path(ctx)) {
        return context_snapshot_stats_mfem(ctx, stats, error);
    }
    const auto plan = gpu_rk_plan_device_resident(ctx, error);
    if (!gpu_rk_plan_is_strict_device_resident(plan, error)) {
        return false;
    }
    auto &receipt = ctx.gpu_state.execution_receipt;
    if (gpu_execution_receipt_attempt_active(receipt) ||
        gpu_execution_receipt_snapshot(receipt).plan_resolved) {
        error = "static FEM field probe requires a fresh device context";
        return false;
    }
    // The device snapshot evaluates the full RHS and scalar reductions.
    // It never invokes an RK advance or publishes an accepted step.
    const uint64_t required = plan.required_operator_mask & ~FEM_GPU_OPERATOR_RK_STEPPER;
    gpu_execution_receipt_resolve_plan(
        receipt, required, plan.resolved_device_operator_mask & ~FEM_GPU_OPERATOR_RK_STEPPER,
        plan.resolved_host_operator_mask, plan.resolved_unknown_operator_mask,
        plan.execution_class, ctx.mfem_context.selected_device_index,
        static_cast<uint32_t>(ctx.base_plan.precision),
        static_cast<uint32_t>(ctx.base_plan.integrator));
    auto &audit = ctx.transfer_audit.audit;
    gpu_execution_receipt_begin_attempt(receipt, audit.counters);
    if (!gpu_execution_receipt_attempt_active(receipt)) {
        error = "static FEM device accounting failed to start";
        return false;
    }
    bool complete = false;
    {
        ScopedFreshDemagInitialGuessIntent intent(ctx);
        TransferAuditScope hot_loop(audit, TransferAuditScopeKind::HotLoop);
        complete = gpu_rk_snapshot_current_state(
            ctx, stats, error, SnapshotPurpose::StaticFieldProbe);
    }
    if (!complete || audit.hot_loop_violation || stats.step != 0 ||
        !gpu_execution_receipt_update_attempt_transfer(receipt, audit.counters)) {
        gpu_execution_receipt_fail_attempt(receipt);
        if (error.empty()) {
            error = "static FEM field evaluation violated device accounting";
        }
        return false;
    }
    if (!gpu_execution_receipt_commit_static_probe(receipt)) {
        error = "static FEM device operators do not match the requested field plan";
        return false;
    }
    // The caller downloads only the requested variational field.
    return true;
}

bool context_snapshot_stats_mfem(
    Context &ctx,
    fullmag_fem_step_stats &stats,
    std::string &error,
    bool accept_converged_demag_guess)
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
        error = "MFEM snapshot requested before MFEM context initialization";
        return false;
    }
    if (!has_any_field_or_direct_torque_term(ctx)) {
        error = "native FEM snapshot requires at least one effective-field term";
        return false;
    }
    if (strict_gpu_snapshot_path(ctx)) {
        {
            // Snapshot RHS assembly intentionally refreshes observable fields,
            // reduction results, and reusable RK workspace. Those values are
            // snapshot outputs or are overwritten by the first solver stage.
            // The pending fresh Poisson guess is solver-control intent, so an
            // observation must preserve it on both success and failure.
            ScopedFreshDemagInitialGuessIntent fresh_demag_intent(ctx);
            if (!gpu_rk_snapshot_current_state(ctx, stats, error)) {
                error = "strict FEM GPU snapshot failed: " + error;
                return false;
            }
        }
        if (!download_gpu_snapshot_fields(ctx, error)) {
            return false;
        }
        stats.snapshot_wall_time_ns = elapsed_ns(wall_start);
        stats.wall_time_ns = stats.snapshot_wall_time_ns;
        return true;
    }
    if (!context_sync_gpu_magnetization_to_host(ctx, error)) {
        return false;
    }

    // A normal stage callback may update external history. Only the explicitly
    // read-only evaluator may be used for a diagnostic observation.
    if (ctx.stage_transport.has_stage_callback &&
        ctx.stage_transport.snapshot_callback.evaluate == nullptr) {
        error = "FEM snapshot requires a read-only stage transport evaluator";
        return false;
    }
    const bool has_stage_transport = ctx.stage_transport.has_stage_callback;
    TransportStageRuntimeState snapshot_transport;
    if (has_stage_transport) {
        snapshot_transport.has_stage_callback = true;
        snapshot_transport.stage_callback = ctx.stage_transport.snapshot_callback;
    }
    ScopedSnapshotState<TransportStageRuntimeState> transport_scope(
        ctx.stage_transport, std::move(snapshot_transport));

    Tier2SpinTransportRuntimeState snapshot_tier2;
    if (ctx.tier2_spin_transport.enabled &&
        !clone_tier2_spin_transport_for_snapshot(ctx.tier2_spin_transport, snapshot_tier2, error)) {
        return false;
    }
    ScopedSnapshotState<Tier2SpinTransportRuntimeState> tier2_scope(
        ctx.tier2_spin_transport, std::move(snapshot_tier2));
    if (!evaluate_tier2_spin_transport_stage(ctx, ctx.state.m_xyz, ctx.state.current_time, 0u, error)) {
        return false;
    }

    std::vector<double> h_ex_current;
    std::vector<double> h_demag_current;
    std::vector<double> h_eff_current;
    double exchange_energy = 0.0;
    double demag_energy = 0.0;
    if (!compute_effective_fields_for_magnetization(
            ctx,
            ctx.state.m_xyz,
            ctx.state.current_time,
            h_ex_current,
            h_demag_current,
            h_eff_current,
            &exchange_energy,
            &demag_energy,
            false,
            &timings,
            error,
            /*stage_identity=*/0,
            accept_converged_demag_guess
                ? DemagFieldEvaluation::RefreshUnchangedState
                : DemagFieldEvaluation::FollowRefreshPolicy)) {
        return false;
    }
    if (poll_interrupt(ctx)) {
        return true;
    }

    ctx.exchange.h_xyz = std::move(h_ex_current);
    ctx.demag.h_xyz = std::move(h_demag_current);
    ctx.effective_field.h_xyz = std::move(h_eff_current);
    ctx.exchange.mfem.ready = true;

    if (has_stage_transport && !materialize_transport_stage_rhs(
            ctx, ctx.state.m_xyz, ctx.state.current_time, 0u, error)) {
        return false;
    }

    std::vector<double> rhs_current;
    double max_rhs_current = 0.0;
    {
        ScopedPhaseTimer timer(&timings.rhs_wall_time_ns);
        SttWorkspace stt_workspace;
        prepare_stt_workspace(stt_workspace, ctx.state.m_xyz.size(), ctx.state.m_xyz.size() / 3u);
        compose_rk_rhs_from_fields(ctx, ctx.state.m_xyz, ctx.effective_field.h_xyz,
            ctx.state.current_time, stt_workspace, rhs_current, max_rhs_current);
    }

    stats.step = ctx.state.step_count;
    stats.time_seconds = ctx.state.current_time;
    stats.dt_seconds = 0.0;
    stats.exchange_energy_joules = exchange_energy;
    stats.demag_energy_joules = demag_energy;
    fill_common_step_metrics(ctx, stats, max_rhs_current, &timings);
    timings.snapshot_wall_time_ns = elapsed_ns(wall_start);
    apply_phase_timings(stats, timings);
    stats.wall_time_ns = timings.snapshot_wall_time_ns;
    return true;
}
#endif

} // namespace fullmag::fem
