// ── GPU CUDA RK RHS runtime source contract ───────────────────────────
// This source owns device-resident RHS assembly orchestration for GPU RK:
// exchange dispatch delegation, DMI field contribution dispatch, demag dispatch
// delegation, local-field contribution dispatch, H_eff accumulation, LLG RHS
// dispatch delegation, and direct torque dispatch. It does not own exchange
// validation/kernel dispatch, demag mode dispatch, fused LLG RHS launch, DMI
// field generation, local-field generation, direct torque RHS additions, RK
// step orchestration, final stats, stage kernels, adaptive policy, interaction
// kernels, or C ABI entrypoints.

#include "gpu/cuda/integrators/rk/rk_rhs_runtime.hpp"

#include "context.hpp"
#include "gpu/cuda/constraints/frozen_spins.cuh"
#include "gpu/cuda/integrators/rk/rk_demag_dispatch.hpp"
#include "gpu/cuda/integrators/rk/rk_direct_torques.hpp"
#include "gpu/cuda/integrators/rk/rk_dmi_fields.hpp"
#include "gpu/cuda/integrators/rk/rk_effective_field.hpp"
#include "gpu/cuda/integrators/rk/rk_exchange_dispatch.hpp"
#include "gpu/cuda/integrators/rk/rk_fsal_policy.hpp"
#include "gpu/cuda/integrators/rk/rk.hpp"
#include "gpu/cuda/integrators/llg/llg_rhs_kernels.hpp"
#include "gpu/cuda/integrators/rk/rk_llb_fp64.hpp"
#include "gpu/cuda/integrators/rk/rk_llg_rhs_dispatch.hpp"
#include "gpu/cuda/integrators/rk/rk_local_fields.hpp"
#include "gpu/cuda/relaxation/pgbb_kernels.hpp"
#include "gpu/cuda/runtime/execution_receipt.hpp"
#include "gpu/cuda/transport/tunnel_barrier_robin_gpu.hpp"
#include "gpu/cuda/transport/tier2_spin_transport_gpu.hpp"

#include <algorithm>

#include <string>
#include <vector>

namespace fullmag::fem {

namespace {

bool cuda_ok(cudaError_t rc, const char *operation, std::string &reason)
{
    if (rc == cudaSuccess) {
        return true;
    }
    reason = std::string(operation) + " failed: " + cudaGetErrorString(rc);
    return false;
}

struct GpuRkPhaseTimer {
    GpuRkPhaseTimingRuntimeState::EventPair *event = nullptr;
    cudaStream_t stream = nullptr;
    const char *label = nullptr;
    bool active = false;

    bool start(
        bool enabled,
        std::vector<GpuRkPhaseTimingRuntimeState::EventPair> &events,
        size_t &used_count,
        uint64_t &overflow_count,
        cudaStream_t phase_stream,
        const char *phase_label,
        std::string &reason)
    {
        if (!enabled) {
            return true;
        }
        stream = phase_stream;
        label = phase_label;
        if (used_count >= events.size()) {
            overflow_count += 1;
            return true;
        }
        event = &events[used_count];
        used_count += 1;
        if (event->start_event == nullptr || event->stop_event == nullptr) {
            reason = std::string(label) + " was not prepared before GPU RK hot loop";
            event = nullptr;
            return false;
        }
        if (!cuda_ok(
                cudaEventRecord(static_cast<cudaEvent_t>(event->start_event), stream),
                label,
                reason)) {
            event = nullptr;
            return false;
        }
        active = true;
        return true;
    }

    bool finish(std::string &reason)
    {
        if (!active) {
            return true;
        }
        if (!cuda_ok(
                cudaEventRecord(static_cast<cudaEvent_t>(event->stop_event), stream),
                label,
                reason)) {
            active = false;
            event = nullptr;
            return false;
        }
        active = false;
        event = nullptr;
        return true;
    }
};

bool gpu_rk_accumulate_effective_field_for_magnetization(
    Context &ctx,
    const FemGpuComponentField &m,
    cudaStream_t stream,
    int n,
    double evaluation_time_s,
    const char *label,
    std::string &reason,
    bool fresh_demag_initial_guess = false,
    bool pass_rk_stage_time = false,
    bool compensated_exchange = true,
    bool incoming = false,
    bool accept_converged_demag_guess = false,
    bool reuse_current_demag = false)
{
    gpu_relax_invalidate_accepted_evaluation(ctx.gpu_state.device.relaxation);
    auto &timings = ctx.gpu_state.rk_phase_timings;
    // The reduced periodic exchange representation is valid only after the
    // local vector has been projected onto periodic classes. CPU RK enforces
    // this after every stage normalization; keep the same invariant on the
    // device before any interaction consumes m.
    if (ctx.gpu_state.device.mesh_regions.has_periodic_reduced_nodes) {
        const auto &mesh_regions = ctx.gpu_state.device.mesh_regions;
        if (mesh_regions.periodic_representative_nodes == nullptr) {
            reason = "GPU periodic RHS requires a representative-node projection map";
            return false;
        }
        fullmag_cuda_relax_project_static_periodic_field(
            m.x,
            m.y,
            m.z,
            mesh_regions.periodic_representative_nodes,
            n,
            stream);
        if (!cuda_ok(
                cudaPeekAtLastError(),
                "launch GPU periodic magnetization projection",
                reason)) {
            return false;
        }
    }
    GpuRkPhaseTimer exchange_timer;
    if (!exchange_timer.start(
            timings.enabled,
            timings.exchange_events,
            timings.exchange_used,
            timings.exchange_overflow_count,
            stream,
            "GPU RK exchange phase timing",
            reason)) {
        return false;
    }
    if (ctx.exchange.enabled) {
        if (!gpu_rk_compute_legacy_sparse_exchange(
                ctx.gpu_state.device,
                m,
                stream,
                reason,
                &ctx.gpu_state.execution_receipt,
                &ctx.gpu_state.performance_counters,
                compensated_exchange)) {
            return false;
        }
    } else {
        const size_t bytes = static_cast<size_t>(n) * sizeof(double);
        auto &h_ex = ctx.gpu_state.device.fields.h_ex;
        if (!cuda_ok(cudaMemsetAsync(h_ex.x, 0, bytes, stream), "zero h_ex.x", reason) ||
            !cuda_ok(cudaMemsetAsync(h_ex.y, 0, bytes, stream), "zero h_ex.y", reason) ||
            !cuda_ok(cudaMemsetAsync(h_ex.z, 0, bytes, stream), "zero h_ex.z", reason)) {
            return false;
        }
    }
    if (!exchange_timer.finish(reason)) {
        return false;
    }
    if (!gpu_rk_compute_dmi_field_contributions(ctx, m, stream, n, reason)) {
        return false;
    }
    if (pass_rk_stage_time && ctx.tunnel_transport.enabled) {
        const double dt_stage_s = std::max(0.0, evaluation_time_s - ctx.state.current_time);
        if (!gpu_tunnel_transport_evaluate_stage(
                ctx, m, stream, evaluation_time_s, dt_stage_s, false, reason)) {
            return false;
        }
    }
    if (pass_rk_stage_time && ctx.tier2_spin_transport.enabled) {
        if (!gpu_tier2_spin_transport_evaluate_stage(
                ctx, m, stream, evaluation_time_s, reason)) {
            return false;
        }
    }
    // Only the solve is skipped. All other contributions can differ from the last
    // evaluation at this m: noise, time, and the side of a drive jump.
    const bool reuse_demag = reuse_current_demag &&
        m.x == ctx.gpu_state.device.magnetization.m.x &&
        gpu_rk_demag_field_is_current(ctx);
    if (reuse_demag) {
        ctx.gpu_state.device.demag_poisson.reused_field_count += 1u;
    }
    const bool demag_ok = reuse_demag || (fresh_demag_initial_guess
        ? gpu_rk_compute_demag_for_device_stage_fresh(ctx, m, stream, reason)
        : (pass_rk_stage_time
               ? gpu_rk_compute_demag_for_device_stage(
                     ctx,
                     m,
                     stream,
                     evaluation_time_s,
                     ctx.gpu_state.device.rk.active_step_dt_s,
                     reason,
                     accept_converged_demag_guess)
               : gpu_rk_compute_demag_for_device_stage(ctx, m, stream, reason)));
    if (!demag_ok) {
        return false;
    }
    if (!gpu_rk_compute_local_field_contributions(ctx, m, stream, n, evaluation_time_s, reason)) {
        return false;
    }
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt) &&
        (gpu_rk_required_operator_mask(ctx) & FEM_GPU_OPERATOR_LOCAL_FIELDS) != 0) {
        gpu_execution_receipt_note_device(
            ctx.gpu_state.execution_receipt, FEM_GPU_OPERATOR_LOCAL_FIELDS);
    }
    if (!gpu_rk_accumulate_effective_field(ctx, stream, n, evaluation_time_s, label, reason, incoming)) {
        return false;
    }
    if (ctx.llb.enabled) {
        auto &gpu = ctx.gpu_state.device;
        fullmag_cuda_llb_add_longitudinal_field(
            m.x, m.y, m.z,
            gpu.fields.h_eff.x, gpu.fields.h_eff.y, gpu.fields.h_eff.z,
            gpu.mesh_regions.magnetic_node_mask,
            gpu.materials.ms,
            gpu.materials.tc_uploaded ? gpu.materials.tc : nullptr,
            ctx.llb.curie_temperature_k,
            ctx.llb.temperature_k,
            ctx.llb.spin_s,
            ctx.llb.mu_at_j_per_t,
            ctx.material_fields.allow_zero_ms,
            n,
            stream);
        if (!cuda_ok(
                cudaPeekAtLastError(),
                "launch GPU RK LLB longitudinal field",
                reason)) {
            return false;
        }
    }
    return true;
}

} // namespace

bool gpu_rk_compute_effective_field_for_magnetization(
    Context &ctx,
    const FemGpuComponentField &m,
    cudaStream_t stream,
    int n,
    double evaluation_time_s,
    const char *label,
    std::string &reason)
{
    return gpu_rk_accumulate_effective_field_for_magnetization(
        ctx, m, stream, n, evaluation_time_s, label, reason, false, false, false);
}

bool gpu_rk_compute_effective_field_for_magnetization_fresh_demag(
    Context &ctx,
    const FemGpuComponentField &m,
    cudaStream_t stream,
    int n,
    double evaluation_time_s,
    const char *label,
    std::string &reason)
{
    return gpu_rk_accumulate_effective_field_for_magnetization(
        ctx, m, stream, n, evaluation_time_s, label, reason, true, false, true);
}

bool gpu_rk_compute_rhs_for_magnetization(
    Context &ctx,
    const FemGpuComponentField &m,
    FemGpuComponentField &rhs,
    cudaStream_t stream,
    int n,
    double evaluation_time_s,
    const char *label,
    std::string &reason,
    bool compute_metric,
    bool incoming,
    bool accept_converged_demag_guess,
    bool reuse_current_demag)
{
    if (!gpu_rk_accumulate_effective_field_for_magnetization(
            ctx, m, stream, n, evaluation_time_s, label, reason, false, true, false, incoming,
            accept_converged_demag_guess, reuse_current_demag)) {
        return false;
    }

    auto &timings = ctx.gpu_state.rk_phase_timings;
    GpuRkPhaseTimer rhs_timer;
    if (!rhs_timer.start(
            timings.enabled,
            timings.rhs_events,
            timings.rhs_used,
            timings.rhs_overflow_count,
            stream,
            "GPU RK RHS phase timing",
            reason)) {
        return false;
    }
    // The default compatibility call remains metric-free:
    // gpu_rk_compute_llg_rhs(ctx, m, rhs, stream, n, reason)
    const bool has_post_llg_rhs_mutations =
        (gpu_rk_required_operator_mask(ctx) & FEM_GPU_OPERATOR_DIRECT_TORQUES) != 0 ||
        ctx.frozen_spins.enabled();
    const bool fuse_llg_metric = compute_metric && !has_post_llg_rhs_mutations;
    if (!gpu_rk_compute_llg_rhs(ctx, m, rhs, stream, n, reason, fuse_llg_metric)) {
        return false;
    }
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        gpu_execution_receipt_note_device(
            ctx.gpu_state.execution_receipt, FEM_GPU_OPERATOR_LLG_RHS);
    }
    if (!gpu_rk_add_direct_torques(ctx, m, rhs, stream, n, evaluation_time_s, reason, incoming)) {
        return false;
    }
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt) &&
        (gpu_rk_required_operator_mask(ctx) & FEM_GPU_OPERATOR_DIRECT_TORQUES) != 0) {
        gpu_execution_receipt_note_device(
            ctx.gpu_state.execution_receipt, FEM_GPU_OPERATOR_DIRECT_TORQUES);
    }
    if (ctx.frozen_spins.enabled()) {
        gpu_zero_frozen_rhs(rhs, ctx.gpu_state.device.mesh_regions.frozen_mask, n, stream);
    }
    if (compute_metric && has_post_llg_rhs_mutations) {
        auto &gpu = ctx.gpu_state.device;
        const uint8_t *active_mask =
            (ctx.frozen_spins.enabled() && gpu.mesh_regions.free_node_mask != nullptr)
                ? gpu.mesh_regions.free_node_mask
                : gpu.mesh_regions.magnetic_node_mask;
        fullmag_cuda_rhs_norm_blocks(
            rhs.x, rhs.y, rhs.z,
            active_mask,
            gpu.reductions.scalar_workspace,
            n,
            stream);
        if (!cuda_ok(cudaPeekAtLastError(), "launch GPU RK post-mutation RHS metric blocks", reason)) {
            return false;
        }
    }
    if (!rhs_timer.finish(reason)) {
        return false;
    }
    return true;
}

} // namespace fullmag::fem
