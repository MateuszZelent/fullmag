/*
 * api.cpp — Public C ABI implementation for the FDM backend.
 *
 * This file dispatches to the internal Context and kernel implementations.
 * It is the sole file that exposes symbols matching fullmag_fdm.h.
 */

#include "fullmag_fdm.h"
#include "fullmag_time_expression.h"
#include "fullmag_adaptive_step_decision.hpp"
#include "context.hpp"
#include "cuda_wait_mode_policy.hpp"
#include "plan_ingestion_v2.hpp"
#include "../gpu/cuda/integrators/fsal_policy.hpp"
#include "../gpu/cuda/runtime/step_transaction_controller.hpp"
#include "../cpu/elastodynamics/elastodynamics_cpu.hpp"
#include "../cpu/elastodynamics/floquet_dispersion_1d.hpp"

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iomanip>
#include <new>
#include <memory>
#include <optional>
#include <sstream>
#include <algorithm>
#include <random>
#include <array>
#include <cmath>
#include <limits>
#include <vector>

using namespace fullmag::fdm;

// Forward declarations from .cu files — must be in correct namespace
namespace fullmag { namespace fdm {
extern void launch_heun_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_llb_heun_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_heun_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_dp45_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_dp45_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_abm3_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_abm3_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_rk4_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_rk4_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_rk23_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_rk23_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern bool launch_rk23_adaptive_batch_fp64(
    Context &, double, double, uint32_t, AdaptiveDeviceControl *, uint32_t,
    uint32_t &);
extern bool launch_rk23_adaptive_batch_fp32(
    Context &, double, double, uint32_t, AdaptiveDeviceControl *, uint32_t,
    uint32_t &);
extern bool launch_dp45_adaptive_batch_fp64(
    Context &, double, double, uint32_t, AdaptiveDeviceControl *, uint32_t,
    uint32_t &, bool);
extern bool launch_dp45_adaptive_batch_fp32(
    Context &, double, double, uint32_t, AdaptiveDeviceControl *, uint32_t,
    uint32_t &, bool);
extern void launch_multilayer_demag_field_fp64(Context &ctx);
extern void launch_multilayer_demag_field_fp32(Context &ctx);
extern void launch_multilayer_exchange_field_fp64(Context &ctx);
extern void launch_multilayer_exchange_field_fp32(Context &ctx);
extern bool launch_multilayer_dmi_field_fp64(Context &ctx);
extern bool launch_multilayer_dmi_field_fp32(Context &ctx);
extern bool launch_multilayer_anisotropy_field_fp64(Context &ctx);
extern bool launch_multilayer_anisotropy_field_fp32(Context &ctx);
extern bool launch_multilayer_mtj_field_fp64(Context &ctx);
extern bool launch_multilayer_mtj_field_fp32(Context &ctx);
extern bool launch_multilayer_effective_field_fp64(Context &ctx);
extern bool launch_multilayer_effective_field_fp32(Context &ctx);
extern void launch_multilayer_heun_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_multilayer_heun_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
namespace elastodynamics {
extern bool elasto_bind_workspace_ext_c(
    Context &ctx,
    const fullmag_fdm_elastodynamics_desc_v1 &desc,
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext_c);
extern bool elasto_set_v21_physics_c(
    Context &ctx,
    const fullmag_fdm_elastodynamics_v21_physics_desc_v1 &desc);
extern bool elasto_set_v22_c(
    Context &ctx,
    const fullmag_fdm_elastodynamics_v22_desc_v1 &desc);
extern bool elasto_get_v22_telemetry_c(
    const Context &ctx,
    fullmag_fdm_elastodynamics_v22_telemetry_v1 &out_telemetry);
extern bool elasto_set_piezo_v1(
    Context &ctx,
    const fullmag_fdm_piezo_desc_v1 &desc);
extern bool elasto_get_piezo_scalars(
    Context &ctx,
    fullmag_fdm_piezo_scalars_v1 &out_scalars);
extern int elasto_get_mech_checkpoint_v1_struct(
    Context &ctx,
    fullmag_fdm_mech_checkpoint_v1 *out_ckpt);
extern int elasto_set_mech_checkpoint_v1_struct(
    Context &ctx,
    const fullmag_fdm_mech_checkpoint_v1 *ckpt);
extern bool elasto_last_load_potential(const Context &ctx, double &potential_j);
extern bool elasto_get_scalars(
    Context &ctx,
    double &e_el,
    double &e_kin_el,
    double &e_mel,
    double &residual_norm,
    double &max_disp_m,
    double &max_strain);
extern bool elasto_reconstruct_and_copy_field_f64(
    Context &ctx,
    uint32_t field_id,
    double *host_out,
    uint64_t host_len);
#if FULLMAG_HAS_CUDA
extern bool elasto_solve_quasistatic(
    Context &ctx,
    double time_s,
    bool is_multilayer,
    cudaStream_t stream);
extern bool elasto_advance_stage_subcycled(
    Context &ctx,
    double t_start,
    double dt_stage,
    const double *d_m_start,
    const double *d_m_end,
    cudaStream_t stream);
extern bool elasto_compute_h_mel_and_energies(
    Context &ctx,
    double time_s,
    bool write_mag_h_mel,
    cudaStream_t stream);
#endif
extern bool elasto_run_gpu_mechanics_probe(
    const char *case_name,
    std::string &out_json,
    std::string &err_out);
} // namespace elastodynamics
extern void launch_multilayer_rk4_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_multilayer_rk4_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_multilayer_rk23_step_fp64(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
extern void launch_multilayer_rk23_step_fp32(Context &ctx, double dt, fullmag_fdm_step_stats *stats);
#if FULLMAG_HAS_CUDA
extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);
#endif
} }

namespace fullmag { namespace fdm {

void context_record_adaptive_numerics_terminal(
    Context &ctx,
    const AdaptiveDeviceControl &control,
    int order_estimate,
    bool bounded_rk45_endpoint)
{
    const auto checked_increment = [&ctx](uint64_t &counter) {
        if (counter == std::numeric_limits<uint64_t>::max()) {
            ctx.adaptive_numerics_accounting_valid = false;
            return false;
        }
        ++counter;
        return true;
    };
    checked_increment(ctx.adaptive_numerics_terminal_observation_count);
    ctx.adaptive_numerics_last_terminal_error = control.embedded_error;
    ctx.adaptive_numerics_last_terminal_norm_defect =
        control.last_max_norm_defect;
    ctx.adaptive_numerics_last_terminal_spin_rotation =
        control.last_max_spin_rotation_radians;
    ctx.adaptive_numerics_max_attempt_error = fmax(
        ctx.adaptive_numerics_max_attempt_error,
        control.max_attempt_error);
    ctx.adaptive_numerics_max_attempt_norm_defect = fmax(
        ctx.adaptive_numerics_max_attempt_norm_defect,
        control.max_attempt_norm_defect);
    ctx.adaptive_numerics_max_attempt_spin_rotation = fmax(
        ctx.adaptive_numerics_max_attempt_spin_rotation,
        control.max_attempt_spin_rotation_radians);

    if (control.reason == ADAPTIVE_DEVICE_REASON_RETRY_LIMIT_EXHAUSTED) {
        return;
    }
    const adaptive::Policy policy{
        order_estimate,
        ctx.adaptive_dt_min,
        ctx.adaptive_dt_max,
        ctx.adaptive_safety,
        ctx.adaptive_growth_limit,
        ctx.adaptive_shrink_limit};
    const adaptive::Input input{
        control.dt_attempt,
        control.error,
        control.decision_input_previous_error,
        control.decision_input_has_previous_error != 0};
    const auto interval = bounded_rk45_endpoint && control.attempt_index == 0
        ? adaptive::AttemptInterval::bounded_rk45_stage_end
        : adaptive::AttemptInterval::ordinary;
    const auto expected = adaptive::decide(policy, input, interval);
    checked_increment(ctx.adaptive_numerics_decision_comparison_count);

    const uint32_t expected_decision =
        expected.kind == adaptive::DecisionKind::accepted
            ? ADAPTIVE_DEVICE_DECISION_ACCEPTED
            : expected.kind == adaptive::DecisionKind::retry
                ? ADAPTIVE_DEVICE_DECISION_RETRY
                : ADAPTIVE_DEVICE_DECISION_FAILED;
    uint32_t expected_reason = ADAPTIVE_DEVICE_REASON_INVALID_CURRENT_ERROR;
    switch (expected.reason) {
        case adaptive::DecisionReason::within_tolerance:
            expected_reason = ADAPTIVE_DEVICE_REASON_WITHIN_TOLERANCE;
            break;
        case adaptive::DecisionReason::error_above_tolerance:
            expected_reason = ADAPTIVE_DEVICE_REASON_ERROR_ABOVE_TOLERANCE;
            break;
        case adaptive::DecisionReason::dt_min_exhausted:
            expected_reason = ADAPTIVE_DEVICE_REASON_DT_MIN_EXHAUSTED;
            break;
        case adaptive::DecisionReason::invalid_timestep:
            expected_reason = ADAPTIVE_DEVICE_REASON_INVALID_TIMESTEP;
            break;
        case adaptive::DecisionReason::invalid_previous_error:
            expected_reason = ADAPTIVE_DEVICE_REASON_INVALID_PREVIOUS_ERROR;
            break;
        default:
            expected_reason = ADAPTIVE_DEVICE_REASON_INVALID_CURRENT_ERROR;
            break;
    }
    if (control.bounded_rk45_endpoint != static_cast<uint32_t>(bounded_rk45_endpoint) ||
        control.decision != expected_decision || control.reason != expected_reason) {
        checked_increment(ctx.adaptive_numerics_decision_divergence_count);
    }
}

} }

namespace {

// The existing step-transaction injection slot is also used by the native
// setter regression below.  Keep the marker out of the public ABI and reserve
// the all-ones value, which cannot be a valid StepTransactionPhase.
constexpr uint32_t ROTATED_DMI_REFRESH_FAILURE_TEST_INJECTION =
    std::numeric_limits<uint32_t>::max();

bool reject_static_probe_mutation(Context &ctx, const char *operation)
{
    if (!ctx.static_field_probe) return false;
    ctx.last_error = std::string("static field probe cannot ") + operation;
    return true;
}

bool reject_step_transaction_mutation(Context &ctx, const char *operation)
{
    if (!ctx.gpu_workspace_step_active) return false;
    ctx.last_error = std::string(operation) + "_during_step_transaction";
    return true;
}

class GpuStepTransportAccess {
public:
    explicit GpuStepTransportAccess(Context &ctx)
        : busy_(ctx.gpu_step_transport_busy),
          acquired_(!busy_.test_and_set(std::memory_order_acquire)) {}

    ~GpuStepTransportAccess() {
        if (acquired_) busy_.clear(std::memory_order_release);
    }

    GpuStepTransportAccess(const GpuStepTransportAccess &) = delete;
    GpuStepTransportAccess &operator=(const GpuStepTransportAccess &) = delete;

    bool acquired() const { return acquired_; }

private:
    std::atomic_flag &busy_;
    bool acquired_;
};

class ReceiptSolverPhaseGuard {
public:
    explicit ReceiptSolverPhaseGuard(Context &context)
        : context_(context), previous_(fullmag_fdm_set_solver_phase_active(
              *context.execution_receipt, true)),
          previous_local_pipeline_phase_(context.local_pipeline_solver_phase_active)
    {
        context_.local_pipeline_solver_phase_active = true;
        fullmag_fdm_begin_operator_execution_attempt(*context.execution_receipt);
    }

    ~ReceiptSolverPhaseGuard() {
        if (!committed_) {
            fullmag_fdm_discard_operator_execution_attempt(
                *context_.execution_receipt);
        }
        fullmag_fdm_accumulate_execution_receipt_audit(context_);
        context_.local_pipeline_solver_phase_active =
            previous_local_pipeline_phase_;
        fullmag_fdm_set_solver_phase_active(*context_.execution_receipt, previous_);
    }

    void commit() {
        fullmag_fdm_commit_operator_execution_attempt(*context_.execution_receipt);
        committed_ = true;
    }

    ReceiptSolverPhaseGuard(const ReceiptSolverPhaseGuard &) = delete;
    ReceiptSolverPhaseGuard &operator=(const ReceiptSolverPhaseGuard &) = delete;

private:
    Context &context_;
    bool previous_;
    bool previous_local_pipeline_phase_;
    bool committed_ = false;
};

class ReceiptSnapshotPhaseGuard {
public:
    // A nested snapshot contributes to its solver attempt; it must not reset
    // or commit that attempt's pending operator evidence.
    explicit ReceiptSnapshotPhaseGuard(Context &context)
        : context_(context), owns_attempt_(
              !fullmag_fdm_solver_phase_active(*context.execution_receipt))
    {
        if (owns_attempt_) {
            fullmag_fdm_begin_operator_execution_attempt(*context_.execution_receipt);
        }
    }

    ~ReceiptSnapshotPhaseGuard() {
        if (owns_attempt_ && !committed_) {
            fullmag_fdm_discard_operator_execution_attempt(
                *context_.execution_receipt);
        }
    }

    void commit() {
        if (owns_attempt_) {
            fullmag_fdm_commit_operator_execution_attempt(
                *context_.execution_receipt);
        }
        committed_ = true;
    }

    ReceiptSnapshotPhaseGuard(const ReceiptSnapshotPhaseGuard &) = delete;
    ReceiptSnapshotPhaseGuard &operator=(const ReceiptSnapshotPhaseGuard &) = delete;

private:
    Context &context_;
    bool owns_attempt_;
    bool committed_ = false;
};

thread_local std::optional<int> g_thread_cuda_device_override = std::nullopt;
thread_local std::string g_thread_last_create_error;

std::optional<int> selected_cuda_device_from_env() {
    const char *specific = std::getenv("FULLMAG_FDM_GPU_INDEX");
    const char *generic = std::getenv("FULLMAG_CUDA_DEVICE_INDEX");
    const char *raw = specific != nullptr ? specific : generic;
    if (raw != nullptr && *raw != '\0') {
        char *end = nullptr;
        long parsed = std::strtol(raw, &end, 10);
        if (end != raw && *end == '\0' && parsed >= 0) {
            return static_cast<int>(parsed);
        }
    }
    return g_thread_cuda_device_override;
}

#if FULLMAG_HAS_CUDA
bool select_cuda_device_if_requested(Context &ctx) {
    int device = -1;
    auto selected = selected_cuda_device_from_env();
    if (selected.has_value()) {
        device = *selected;
    } else {
        cudaError_t get_err = cudaGetDevice(&device);
        if (get_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaGetDevice", get_err);
            return false;
        }
    }
    cudaError_t err = cudaSetDevice(device);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaSetDevice", err);
        return false;
    }
    return true;
}

// Capture the requested policy and the schedule flags CUDA reports after
// applying it. CUDA's auto policy is a runtime heuristic, not a fixed wait mode.
bool apply_cuda_wait_mode_if_requested(Context &ctx) {
    const char *raw = std::getenv("FULLMAG_CUDA_WAIT_MODE");
    constexpr unsigned int kWritableNonScheduleFlags =
        static_cast<unsigned int>(cudaDeviceLmemResizeToMax)
#ifdef cudaDeviceSyncMemops
        | static_cast<unsigned int>(cudaDeviceSyncMemops)
#endif
        ;
    const CudaWaitModeMaskConfig mask_cfg{
        static_cast<unsigned int>(cudaDeviceScheduleMask),
        static_cast<unsigned int>(cudaDeviceScheduleAuto),
        static_cast<unsigned int>(cudaDeviceScheduleSpin),
        static_cast<unsigned int>(cudaDeviceScheduleYield),
        static_cast<unsigned int>(cudaDeviceScheduleBlockingSync),
        kWritableNonScheduleFlags};
    const CudaWaitModePolicyOps ops{
        nullptr,
        +[](void *, int *dev) -> int {
            return static_cast<int>(cudaGetDevice(dev));
        },
        +[](void *, int dev) -> int {
            return static_cast<int>(cudaSetDevice(dev));
        },
        +[](void *, unsigned int *flags) -> int {
            return static_cast<int>(cudaGetDeviceFlags(flags));
        },
        +[](void *, unsigned int flags) -> int {
            return static_cast<int>(cudaSetDeviceFlags(flags));
        },
        +[](void *, int code) -> const char * {
            return cudaGetErrorString(static_cast<cudaError_t>(code));
        }};
    int device = -1;
    fullmag_cuda_wait_mode_provenance_v1 provenance{
        FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1,
        static_cast<uint32_t>(sizeof(fullmag_cuda_wait_mode_provenance_v1)),
        FULLMAG_CUDA_WAIT_MODE_REQUEST_DEFAULT,
        FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT,
        FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_UNKNOWN,
        0};
    std::string error;
    if (!resolve_and_apply_cuda_wait_mode(
            selected_cuda_device_from_env(),
            raw,
            mask_cfg,
            ops,
            device,
            provenance,
            error)) {
        ctx.last_error = error;
        return false;
    }
    ctx.cuda_wait_mode_provenance = provenance;
    ctx.cuda_wait_mode_provenance_valid = true;
    const char *requested_name = raw == nullptr || *raw == '\0' ? "default" : raw;
    const char *resolution_name = provenance.resolution == FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT
        ? "cuda_default" : "requested";
    const char *effective_name = provenance.effective_mode == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_AUTO ? "auto"
        : provenance.effective_mode == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_SPIN ? "spin"
        : provenance.effective_mode == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_YIELD ? "yield"
        : provenance.effective_mode == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_BLOCKING ? "blocking" : "unknown";
    std::fprintf(stderr,
                 "[fullmag] FDM CUDA wait mode: requested=%s resolution=%s effective=%s schedule_flags=0x%x\n",
                 requested_name, resolution_name, effective_name, provenance.effective_schedule_flags);
    return true;
}

bool refresh_multilayer_transaction_observables(
    Context &ctx,
    bool force_dmi_observable_refresh = false,
    bool allow_endpoint_cache = false)
{
    ctx.last_error.clear();
    const bool skip_demag =
        allow_endpoint_cache &&
        ctx.enable_demag &&
        context_endpoint_fields_are_fresh(ctx, OBSERVABLE_ENDPOINT_H_DEMAG);
    const bool skip_exchange =
        allow_endpoint_cache &&
        ctx.enable_exchange &&
        context_endpoint_fields_are_fresh(ctx, OBSERVABLE_ENDPOINT_H_EX);
    if (skip_demag || skip_exchange) {
        ++ctx.endpoint_field_cache.refresh_cache_hit_count;
    }
    if (ctx.enable_demag && !skip_demag) {
        if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
            launch_multilayer_demag_field_fp64(ctx);
        } else {
            launch_multilayer_demag_field_fp32(ctx);
        }
        if (!ctx.last_error.empty()) return false;
    }
    if (ctx.enable_exchange && !skip_exchange) {
        if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
            launch_multilayer_exchange_field_fp64(ctx);
        } else {
            launch_multilayer_exchange_field_fp32(ctx);
        }
        if (!ctx.last_error.empty()) return false;
    }
    if (force_dmi_observable_refresh || ctx.has_interfacial_dmi ||
        ctx.has_rotated_interfacial_dmi || ctx.has_bulk_dmi) {
        const bool ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_multilayer_dmi_field_fp64(ctx)
            : launch_multilayer_dmi_field_fp32(ctx);
        if (!ok) return false;
    }
    bool has_anisotropy = false;
    for (const auto &layer : ctx.multilayer_layers) {
        has_anisotropy = has_anisotropy || layer.has_uniaxial_anisotropy ||
            layer.has_cubic_anisotropy;
    }
    if (has_anisotropy) {
        const bool ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_multilayer_anisotropy_field_fp64(ctx)
            : launch_multilayer_anisotropy_field_fp32(ctx);
        if (!ok) return false;
    }
    if (ctx.mtj_transport != nullptr && ctx.mtj_circuit != nullptr &&
        ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE &&
        (ctx.step_count == 0 || !context_mtj_circuit_is_initialized(ctx))) {
        if (!launch_multilayer_mtj_stage_eval_fp64(ctx, ctx.current_time, 0.0, 0u)) {
            return false;
        }
        if (!launch_multilayer_interface_stt_fp64(ctx)) {
            return false;
        }
        if (ctx.mtj_oersted != nullptr && !launch_multilayer_oersted_fp64(ctx)) {
            return false;
        }
    }
    if (ctx.has_multilayer_mtj) {
        const bool mtj_ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_multilayer_mtj_field_fp64(ctx)
            : launch_multilayer_mtj_field_fp32(ctx);
        if (!mtj_ok) return false;
    }
    const bool ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
        ? launch_multilayer_effective_field_fp64(ctx)
        : launch_multilayer_effective_field_fp32(ctx);
    if (!ok) return false;
    context_publish_endpoint_fields(
        ctx,
        OBSERVABLE_ENDPOINT_H_DEMAG |
            OBSERVABLE_ENDPOINT_H_EX |
            OBSERVABLE_ENDPOINT_H_ANI |
            OBSERVABLE_ENDPOINT_H_EFF);
    return true;
}

struct RotatedDmiMutationSnapshot {
    struct LayerState {
        bool has_rotated_interfacial_dmi = false;
        double D_rotated_interfacial = 0.0;
    };

    bool has_rotated_interfacial_dmi = false;
    double D_rotated_interfacial = 0.0;
    std::vector<LayerState> layers;
    bool observables_valid = false;
    EndpointFieldCache endpoint_field_cache{};
    MultilayerDemagStageCounters multilayer_demag_stage_counters{};
    uint64_t pending_device_operator_mask = 0;
};

bool capture_rotated_dmi_mutation_snapshot(
    const Context &ctx,
    RotatedDmiMutationSnapshot &snapshot,
    std::string &error)
{
    snapshot = RotatedDmiMutationSnapshot{};
    snapshot.has_rotated_interfacial_dmi = ctx.has_rotated_interfacial_dmi;
    snapshot.D_rotated_interfacial = ctx.D_rotated_interfacial;
    snapshot.observables_valid = ctx.observables_valid;
    snapshot.endpoint_field_cache = ctx.endpoint_field_cache;
    snapshot.multilayer_demag_stage_counters =
        ctx.multilayer_demag_stage_counters;
    try {
        snapshot.layers.reserve(ctx.multilayer_layers.size());
        for (const auto &layer : ctx.multilayer_layers) {
            snapshot.layers.push_back({
                layer.has_rotated_interfacial_dmi,
                layer.D_rotated_interfacial});
        }
    } catch (const std::exception &exception) {
        error = "rotated DMI mutation snapshot could not copy layer state: "
            + std::string(exception.what());
        return false;
    } catch (...) {
        error = "rotated DMI mutation snapshot could not copy layer state";
        return false;
    }
    if (ctx.execution_receipt) {
        const auto &receipt = *ctx.execution_receipt;
        std::lock_guard<std::mutex> lock(receipt.accounting_mutex);
        snapshot.pending_device_operator_mask =
            receipt.pending_device_operator_mask;
    }
    return true;
}

void restore_rotated_dmi_pending_receipt(
    Context &ctx,
    uint64_t pending_device_operator_mask)
{
    if (!ctx.execution_receipt) return;
    auto &receipt = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(receipt.accounting_mutex);
    receipt.pending_device_operator_mask = pending_device_operator_mask;
}

bool rollback_rotated_dmi_mutation(
    Context &ctx,
    const RotatedDmiMutationSnapshot &snapshot,
    const std::string &primary_error)
{
    ctx.has_rotated_interfacial_dmi = snapshot.has_rotated_interfacial_dmi;
    ctx.D_rotated_interfacial = snapshot.D_rotated_interfacial;
    if (ctx.multilayer_layers.size() != snapshot.layers.size()) {
        ctx.last_error = primary_error
            + "; rotated DMI rollback layer count changed unexpectedly";
        context_invalidate_observables(ctx);
        restore_rotated_dmi_pending_receipt(
            ctx, snapshot.pending_device_operator_mask);
        return false;
    }
    for (std::size_t index = 0; index < snapshot.layers.size(); ++index) {
        ctx.multilayer_layers[index].has_rotated_interfacial_dmi =
            snapshot.layers[index].has_rotated_interfacial_dmi;
        ctx.multilayer_layers[index].D_rotated_interfacial =
            snapshot.layers[index].D_rotated_interfacial;
    }

    // Recompute the old observable fields before restoring cache metadata.  A
    // forced DMI launch is required when the old state had no DMI: the kernel
    // then clears stale buffers produced by the failed candidate update.
    context_invalidate_observables(ctx);
    const bool observables_restored =
        refresh_multilayer_transaction_observables(ctx, true);

    ctx.multilayer_demag_stage_counters =
        snapshot.multilayer_demag_stage_counters;
    if (observables_restored) {
        ctx.endpoint_field_cache = snapshot.endpoint_field_cache;
        ctx.observables_valid = snapshot.observables_valid;
    } else {
        // Never advertise the old cache as fresh when the device restore did
        // not complete.
        context_invalidate_observables(ctx);
    }
    restore_rotated_dmi_pending_receipt(
        ctx, snapshot.pending_device_operator_mask);
    ctx.last_error = primary_error;
    return observables_restored;
}

bool consume_rotated_dmi_refresh_failure_injection(Context &ctx)
{
    if (ctx.step_transaction_test_failure_phase !=
        ROTATED_DMI_REFRESH_FAILURE_TEST_INJECTION) {
        return false;
    }
    ctx.step_transaction_test_failure_phase = 0;
    return true;
}

// Setup can populate H_eff before the deformation has been bound or
// equilibrated. The time and magnetization alone then identify a stale RHS.
void note_mechanical_field_change(Context &ctx)
{
    context_note_field_source_revision_change(ctx);
    context_invalidate_observables(ctx);
}

bool rollback_step_transaction(Context &ctx)
{
    const std::string primary_error = ctx.last_error;
    const bool state_restored = context_rollback_pre_step_state(ctx);
    context_invalidate_fsal_cache(
        ctx, FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR);
    const bool transport_restored = context_rollback_gpu_transport_step(ctx);
    context_invalidate_observables(ctx);
    const bool observables_restored = state_restored &&
        (ctx.has_multilayer_plan_v2
            ? refresh_multilayer_transaction_observables(ctx)
            : context_refresh_observables(ctx));
    const bool rollback_succeeded =
        state_restored && transport_restored && observables_restored;
    if (rollback_succeeded) {
        (void)context_commit_step_transaction_rollback_sample(ctx);
    } else {
        context_discard_step_transaction_rollback_sample(ctx);
    }
    ctx.last_error = primary_error;
    return rollback_succeeded;
}

int execute_single_grid_step_transaction(
    Context &ctx,
    double dt_seconds,
    fullmag_fdm_step_stats &trial_stats,
    fullmag_fdm_step_stats &out_stats,
    ReceiptSolverPhaseGuard &receipt_solver_phase)
{
    uint64_t transport_attempt_id = 0;
    const uint32_t injected_phase = ctx.step_transaction_test_failure_phase;
    ctx.step_transaction_test_failure_phase = 0;
    StepTransactionController transaction(
        static_cast<StepTransactionPhase>(injected_phase),
        injected_phase != 0,
        FULLMAG_FDM_ERR_CUDA);
    const int status = transaction.run(
        [&]() {
            ctx.step_fsal_reused = false;
            ctx.accepted_step_pending = false;
            ctx.fsal_pending = false;
            if (!context_begin_step_transaction_attempt(ctx)) {
                return FULLMAG_FDM_ERR_INVALID;
            }
            if (ctx.gpu_transport_rhs.active) {
                if (ctx.gpu_transport_attempt_generation == UINT64_MAX) {
                    ctx.last_error = "bound spin-transport attempt identity exhausted";
                    return FULLMAG_FDM_ERR_INVALID;
                }
                transport_attempt_id = ++ctx.gpu_transport_attempt_generation;
                ctx.gpu_transport_active_attempt_id = transport_attempt_id;
            }
            if (!context_begin_gpu_transport_step(ctx, transport_attempt_id)) {
                ctx.gpu_transport_active_attempt_id = 0;
                ctx.last_error = "failed to begin bound spin-transport step transaction";
                return FULLMAG_FDM_ERR_CUDA;
            }
            return FULLMAG_FDM_OK;
        },
        [&]() {
            if (!context_capture_pre_step_state(ctx)) return FULLMAG_FDM_ERR_CUDA;
            ctx.trial_dt = dt_seconds;
            return FULLMAG_FDM_OK;
        },
        [&]() {
            if (ctx.elasto_ws != nullptr &&
                (ctx.integrator == FULLMAG_FDM_INTEGRATOR_ABM3 ||
                 (ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK4 &&
                  ctx.precision == FULLMAG_FDM_PRECISION_SINGLE))) {
                ctx.last_error =
                    "fdm_gpu_integrator_elastodynamics_unsupported: bound elastodynamics is not supported for ABM3 or RK4+SINGLE on fdm_gpu_cuda";
                return FULLMAG_FDM_ERR_UNSUPPORTED;
            }
            if (ctx.has_llb) {
                if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE) {
                    ctx.last_error =
                        "vdw_thermo_llb_requires_fp64: LLB dynamics requires FP64 double precision";
                    return FULLMAG_FDM_ERR_UNSUPPORTED;
                }
                if (ctx.integrator != FULLMAG_FDM_INTEGRATOR_HEUN) {
                    ctx.last_error =
                        "llb_dynamics_requires_heun_integrator: LLB dynamics currently requires Heun integrator";
                    return FULLMAG_FDM_ERR_UNSUPPORTED;
                }
                launch_llb_heun_step_fp64(ctx, dt_seconds, &trial_stats);
            } else if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                switch (ctx.integrator) {
                    case FULLMAG_FDM_INTEGRATOR_DP45:
                        launch_dp45_step_fp64(ctx, dt_seconds, &trial_stats); break;
                    case FULLMAG_FDM_INTEGRATOR_ABM3:
                        launch_abm3_step_fp64(ctx, dt_seconds, &trial_stats); break;
                    case FULLMAG_FDM_INTEGRATOR_RK4:
                        launch_rk4_step_fp64(ctx, dt_seconds, &trial_stats); break;
                    case FULLMAG_FDM_INTEGRATOR_RK23:
                        launch_rk23_step_fp64(ctx, dt_seconds, &trial_stats); break;
                    case FULLMAG_FDM_INTEGRATOR_HEUN:
                    default:
                        launch_heun_step_fp64(ctx, dt_seconds, &trial_stats); break;
                }
            } else {
                switch (ctx.integrator) {
                    case FULLMAG_FDM_INTEGRATOR_DP45:
                        launch_dp45_step_fp32(ctx, dt_seconds, &trial_stats); break;
                    case FULLMAG_FDM_INTEGRATOR_ABM3:
                        launch_abm3_step_fp32(ctx, dt_seconds, &trial_stats); break;
                    case FULLMAG_FDM_INTEGRATOR_RK4:
                        launch_rk4_step_fp32(ctx, dt_seconds, &trial_stats); break;
                    case FULLMAG_FDM_INTEGRATOR_RK23:
                        launch_rk23_step_fp32(ctx, dt_seconds, &trial_stats); break;
                    case FULLMAG_FDM_INTEGRATOR_HEUN:
                    default:
                        launch_heun_step_fp32(ctx, dt_seconds, &trial_stats); break;
                }
            }
            if (ctx.step_interrupted) return FULLMAG_FDM_ERR_INTERRUPTED;
            if (ctx.last_error == "dt_min_exhausted") {
                return FULLMAG_FDM_ERR_DT_MIN_EXHAUSTED;
            }
            if (!ctx.last_error.empty()) {
                if (ctx.last_error.rfind("mtj_barrier_breakdown_exceeded", 0) == 0) {
                    return FULLMAG_FDM_ERR_MTJ_BREAKDOWN;
                }
                if (ctx.last_error.rfind("mtj_barrier_nonmonotone_conductance", 0) == 0 ||
                    ctx.last_error.rfind("mtj_numerical_", 0) == 0) {
                    return FULLMAG_FDM_ERR_MTJ_NUMERICAL;
                }
                return FULLMAG_FDM_ERR_CUDA;
            }
            const cudaError_t error = cudaGetLastError();
            if (error != cudaSuccess) {
                set_cuda_error(ctx, "integrator_step", error);
                return FULLMAG_FDM_ERR_CUDA;
            }
            return FULLMAG_FDM_OK;
        },
        [&]() {
            return poll_interrupt(ctx)
                ? FULLMAG_FDM_ERR_INTERRUPTED : FULLMAG_FDM_OK;
        },
        [&]() {
            return context_complete_solver_receipt_attempt(
                ctx, "cudaStreamSynchronize(single-grid receipt attempt)")
                ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_CUDA;
        },
        [&]() {
            if (context_commit_gpu_transport_step(ctx)) return FULLMAG_FDM_OK;
            ctx.last_error = "failed to commit bound spin-transport step transaction";
            return FULLMAG_FDM_ERR_CUDA;
        },
        [&]() {
            context_commit_accepted_step(ctx);
            context_publish_pending_fsal(ctx);
            context_discard_pre_step_state(ctx);
        },
        [&]() {
            fullmag_fdm_publish_hot_loop_audit(ctx, &trial_stats);
            fullmag_fdm_note_operator_device_execution(
                ctx, FULLMAG_FDM_OPERATOR_LLG_INTEGRATOR);
            receipt_solver_phase.commit();
            if (fullmag_fdm_should_fill_step_stats(ctx)) {
                context_publish_endpoint_fields(
                    ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS);
                context_publish_endpoint_stats(ctx, trial_stats);
            }
            context_finish_endpoint_step_accounting(ctx);
            (void)context_publish_accepted_step_stats(
                true, trial_stats, &out_stats);
        },
        [&]() {
            return rollback_step_transaction(ctx)
                ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_CUDA;
        });
    if (status != FULLMAG_FDM_OK && injected_phase != 0 &&
        ctx.last_error.empty()) {
        ctx.last_error = "injected step transaction failure";
    }
    return status;
}

int execute_multilayer_step_transaction(
    Context &ctx,
    double dt_seconds,
    fullmag_fdm_step_stats &trial_stats,
    fullmag_fdm_step_stats &out_stats,
    ReceiptSolverPhaseGuard &receipt_solver_phase)
{
    const uint32_t injected_phase = ctx.step_transaction_test_failure_phase;
    ctx.step_transaction_test_failure_phase = 0;
    StepTransactionController transaction(
        static_cast<StepTransactionPhase>(injected_phase),
        injected_phase != 0,
        FULLMAG_FDM_ERR_CUDA);
    const int status = transaction.run(
        [&]() {
            ctx.accepted_step_pending = false;
            ctx.multilayer_pending_endpoint_field_mask = 0;
            if (!context_begin_step_transaction_attempt(ctx)) {
                return FULLMAG_FDM_ERR_INVALID;
            }
            return FULLMAG_FDM_OK;
        },
        [&]() {
            if (!context_capture_pre_step_state(ctx)) return FULLMAG_FDM_ERR_CUDA;
            ctx.trial_dt = dt_seconds;
            return FULLMAG_FDM_OK;
        },
        [&]() {
            if (ctx.elasto_ws != nullptr) {
                ctx.last_error =
                    "fdm_gpu_multilayer_elastodynamics_lane_unsupported: multilayer dynamic time-stepping with bound elastodynamics is not supported on fdm_gpu_cuda (use ProjectedGradientBb quasistatic relaxation or CPU reference)";
                return FULLMAG_FDM_ERR_UNSUPPORTED;
            }
            if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK23) {
                    launch_multilayer_rk23_step_fp64(ctx, dt_seconds, &trial_stats);
                } else if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK4) {
                    launch_multilayer_rk4_step_fp64(ctx, dt_seconds, &trial_stats);
                } else {
                    launch_multilayer_heun_step_fp64(ctx, dt_seconds, &trial_stats);
                }
            } else {
                if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK23) {
                    launch_multilayer_rk23_step_fp32(ctx, dt_seconds, &trial_stats);
                } else if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK4) {
                    launch_multilayer_rk4_step_fp32(ctx, dt_seconds, &trial_stats);
                } else {
                    launch_multilayer_heun_step_fp32(ctx, dt_seconds, &trial_stats);
                }
            }
            if (!ctx.last_error.empty()) {
                if (ctx.last_error.rfind("mtj_barrier_breakdown_exceeded", 0) == 0) {
                    return FULLMAG_FDM_ERR_MTJ_BREAKDOWN;
                }
                if (ctx.last_error.rfind("mtj_barrier_nonmonotone_conductance", 0) == 0 ||
                    ctx.last_error.rfind("mtj_numerical_", 0) == 0) {
                    return FULLMAG_FDM_ERR_MTJ_NUMERICAL;
                }
                return FULLMAG_FDM_ERR_CUDA;
            }
            const cudaError_t error = cudaGetLastError();
            if (error != cudaSuccess) {
                set_cuda_error(ctx, "multilayer_integrator_step", error);
                return FULLMAG_FDM_ERR_CUDA;
            }
            return FULLMAG_FDM_OK;
        },
        [&]() {
            return poll_interrupt(ctx)
                ? FULLMAG_FDM_ERR_INTERRUPTED : FULLMAG_FDM_OK;
        },
        [&]() {
            return context_complete_solver_receipt_attempt(
                ctx, "cudaStreamSynchronize(multilayer receipt attempt)")
                ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_CUDA;
        },
        []() { return FULLMAG_FDM_OK; },
        [&]() {
            context_commit_accepted_step(ctx);
            if (ctx.multilayer_pending_endpoint_field_mask != 0) {
                context_publish_endpoint_fields(
                    ctx, ctx.multilayer_pending_endpoint_field_mask);
                ctx.multilayer_pending_endpoint_field_mask = 0;
            }
            context_discard_pre_step_state(ctx);
        },
        [&]() {
            fullmag_fdm_publish_hot_loop_audit(ctx, &trial_stats);
            fullmag_fdm_note_operator_device_execution(
                ctx, FULLMAG_FDM_OPERATOR_LLG_INTEGRATOR);
            receipt_solver_phase.commit();
            fullmag_fdm_publish_multilayer_demag_stage_counters(ctx, &trial_stats);
            context_finish_endpoint_step_accounting(ctx);
            (void)context_publish_accepted_step_stats(
                true, trial_stats, &out_stats);
        },
        [&]() {
            ctx.multilayer_pending_endpoint_field_mask = 0;
            return rollback_step_transaction(ctx)
                ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_CUDA;
        });
    if (status != FULLMAG_FDM_OK && injected_phase != 0 &&
        ctx.last_error.empty()) {
        ctx.last_error = "injected step transaction failure";
    }
    return status;
}
#endif

#if FULLMAG_HAS_CUDA
bool refresh_multilayer_demag(Context &ctx) {
    ctx.last_error.clear();
    if (!ctx.enable_demag) {
        return true;
    }

    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        launch_multilayer_demag_field_fp64(ctx);
    } else {
        launch_multilayer_demag_field_fp32(ctx);
    }
    if (!ctx.last_error.empty()) {
        return false;
    }
    context_publish_endpoint_fields(ctx, OBSERVABLE_ENDPOINT_H_DEMAG);
    return true;
}
#endif

bool checked_product3(
    uint64_t first,
    uint64_t second,
    uint64_t third,
    uint64_t &result)
{
    if (second != 0 && first > std::numeric_limits<uint64_t>::max() / second) {
        return false;
    }
    const uint64_t first_second = first * second;
    if (third != 0 && first_second > std::numeric_limits<uint64_t>::max() / third) {
        return false;
    }
    result = first_second * third;
    return true;
}

bool checked_grid_cell_count(
    const fullmag_fdm_grid_desc &grid,
    uint64_t &cell_count)
{
    return checked_product3(grid.nx, grid.ny, grid.nz, cell_count);
}

bool checked_scaled_product3(
    uint64_t first,
    uint64_t second,
    uint64_t third,
    uint64_t scale,
    uint64_t &result)
{
    uint64_t product = 0;
    return checked_product3(first, second, third, product) &&
        fullmag_fdm_checked_transfer_bytes(product, scale, result);
}

bool validate_grid_desc(
    const fullmag_fdm_grid_desc &grid,
    const char *name,
    std::string &error,
    uint64_t *cell_count = nullptr)
{
    if (grid.nx == 0 || grid.ny == 0 || grid.nz == 0) {
        error = std::string(name) + " must have non-zero dimensions";
        return false;
    }
    if (grid.dx <= 0.0 || grid.dy <= 0.0 || grid.dz <= 0.0) {
        error = std::string(name) + " must have positive cell sizes";
        return false;
    }
    uint64_t checked_cell_count = 0;
    if (!checked_grid_cell_count(grid, checked_cell_count)) {
        error = std::string(name) + " cell count overflows uint64_t";
        return false;
    }
    if (cell_count != nullptr) {
        *cell_count = checked_cell_count;
    }
    return true;
}

bool valid_precision(fullmag_fdm_precision precision) {
    return precision == FULLMAG_FDM_PRECISION_SINGLE ||
        precision == FULLMAG_FDM_PRECISION_DOUBLE;
}

bool valid_integrator(fullmag_fdm_integrator integrator) {
    switch (integrator) {
        case FULLMAG_FDM_INTEGRATOR_HEUN:
        case FULLMAG_FDM_INTEGRATOR_DP45:
        case FULLMAG_FDM_INTEGRATOR_ABM3:
        case FULLMAG_FDM_INTEGRATOR_RK4:
        case FULLMAG_FDM_INTEGRATOR_RK23:
            return true;
        default:
            return false;
    }
}

bool valid_transfer_kind(fullmag_fdm_transfer_kind transfer_kind) {
    return transfer_kind == FULLMAG_FDM_TRANSFER_IDENTITY ||
        transfer_kind == FULLMAG_FDM_TRANSFER_PUSH_PULL ||
        transfer_kind == FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;
}

bool same_multilayer_grid(
    const fullmag_fdm_grid_desc &lhs,
    const fullmag_fdm_grid_desc &rhs)
{
    return lhs.nx == rhs.nx && lhs.ny == rhs.ny && lhs.nz == rhs.nz &&
        lhs.dx == rhs.dx && lhs.dy == rhs.dy && lhs.dz == rhs.dz;
}

bool valid_centered_aligned_transfer(const fullmag_fdm_layer_desc_v2 &layer) {
    const auto &native = layer.native_grid;
    const auto &convolution = layer.convolution_grid;
    return native.dx == convolution.dx &&
        native.dy == convolution.dy &&
        native.dz == convolution.dz &&
        native.nx <= convolution.nx &&
        native.ny <= convolution.ny &&
        native.nz <= convolution.nz &&
        ((convolution.nx - native.nx) % 2u) == 0u &&
        ((convolution.ny - native.ny) % 2u) == 0u &&
        layer.z_offset_cells == 0;
}

bool validate_multilayer_plan_v2(
    const fullmag_fdm_multilayer_plan_desc_v2 &plan,
    std::string &error)
{
    if (!valid_precision(plan.precision)) {
        error = "unknown FDM precision in v2 plan";
        return false;
    }
    if (!valid_integrator(plan.integrator)) {
        error = "unknown FDM integrator in v2 plan";
        return false;
    }
    if (plan.layer_count == 0) {
        error = "layer_count must be greater than zero";
        return false;
    }
    if (plan.layers == nullptr) {
        error = "layers pointer must be present when layer_count is non-zero";
        return false;
    }

    bool has_centered_aligned_transfer = false;
    for (uint32_t i = 0; i < plan.layer_count; ++i) {
        const fullmag_fdm_layer_desc_v2 &layer = plan.layers[i];
        uint64_t native_cell_count = 0;
        if (layer.layer_index != i) {
            error = "layer_index must match layer table order";
            return false;
        }
        if (!validate_grid_desc(
                layer.native_grid,
                "layer native_grid",
                error,
                &native_cell_count) ||
            !validate_grid_desc(layer.convolution_grid, "layer convolution_grid", error))
        {
            return false;
        }
        if (!valid_transfer_kind(layer.transfer_kind)) {
            error = "unknown layer transfer_kind in v2 plan";
            return false;
        }
        if (layer.transfer_kind == FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED &&
            !valid_centered_aligned_transfer(layer)) {
            error =
                "centered-aligned transfer requires equal cell sizes, a fitting native grid, even XY padding, and zero z offset";
            return false;
        }
        has_centered_aligned_transfer = has_centered_aligned_transfer ||
            layer.transfer_kind == FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;
        if (layer.material.saturation_magnetisation <= 0.0) {
            error = "layer material saturation_magnetisation must be positive";
            return false;
        }
        if (layer.material.exchange_stiffness < 0.0) {
            error = "layer material exchange_stiffness must be non-negative";
            return false;
        }
        if (layer.material.damping < 0.0) {
            error = "layer material damping must be non-negative";
            return false;
        }
        if (layer.material.gyromagnetic_ratio <= 0.0) {
            error = "layer material gyromagnetic_ratio must be positive";
            return false;
        }
        uint64_t expected_m_len = 0;
        if (!fullmag_fdm_checked_vector_bytes(
                native_cell_count, 1, expected_m_len)) {
            error = "layer initial_magnetization length overflows uint64_t";
            return false;
        }
        if (layer.initial_magnetization_xyz == nullptr) {
            error = "layer initial_magnetization_xyz must be present";
            return false;
        }
        if (layer.initial_magnetization_len != expected_m_len) {
            error = "layer initial_magnetization_len mismatch: expected "
                + std::to_string(expected_m_len)
                + ", got " + std::to_string(layer.initial_magnetization_len);
            return false;
        }
        if ((layer.active_mask == nullptr) != (layer.active_mask_len == 0)) {
            error = "layer active_mask and active_mask_len must be provided together";
            return false;
        }
        if (layer.active_mask != nullptr && layer.active_mask_len != native_cell_count) {
            error = "layer active_mask_len mismatch: expected "
                + std::to_string(native_cell_count)
                + ", got " + std::to_string(layer.active_mask_len);
            return false;
        }
    }

    if (has_centered_aligned_transfer) {
        const fullmag_fdm_grid_desc &common_convolution_grid =
            plan.layers[0].convolution_grid;
        for (uint32_t i = 0; i < plan.layer_count; ++i) {
            const fullmag_fdm_layer_desc_v2 &layer = plan.layers[i];
            const fullmag_fdm_grid_desc &native = layer.native_grid;
            const fullmag_fdm_grid_desc &convolution = layer.convolution_grid;
            const bool common_convolution_matches =
                same_multilayer_grid(convolution, common_convolution_grid);
            const bool native_cell_size_matches =
                native.dx == common_convolution_grid.dx &&
                native.dy == common_convolution_grid.dy &&
                native.dz == common_convolution_grid.dz;
            const bool identity_grid_matches =
                layer.transfer_kind != FULLMAG_FDM_TRANSFER_IDENTITY ||
                (native.nx == convolution.nx &&
                 native.ny == convolution.ny &&
                 native.nz == convolution.nz);
            const bool transfer_kind_matches_group =
                layer.transfer_kind == FULLMAG_FDM_TRANSFER_IDENTITY ||
                layer.transfer_kind == FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;
            if (!common_convolution_matches || !native_cell_size_matches ||
                !identity_grid_matches || !transfer_kind_matches_group) {
                error =
                    "centered-aligned transfer group requires identity or centered-aligned layers, one common convolution grid and cell size, matching native cell sizes, and identity native grids equal to that common grid";
                return false;
            }
        }
    }

    if (!plan.enable_demag && plan.kernel_count != 0) {
        error = "kernel_count must be zero when demag is disabled";
        return false;
    }

    if (plan.enable_demag) {
        if (plan.kernels == nullptr) {
            error = "kernels pointer must be present when demag is enabled";
            return false;
        }
        const uint64_t expected_kernel_count =
            static_cast<uint64_t>(plan.layer_count) * plan.layer_count;
        if (plan.kernel_count != expected_kernel_count) {
            error = "kernel_count mismatch: expected "
                + std::to_string(expected_kernel_count)
                + ", got " + std::to_string(plan.kernel_count);
            return false;
        }
        for (uint32_t i = 0; i < plan.kernel_count; ++i) {
            const fullmag_fdm_tensor_kernel_desc_v2 &kernel = plan.kernels[i];
            uint64_t expected_len = 0;
            if (kernel.dst_layer >= plan.layer_count || kernel.src_layer >= plan.layer_count) {
                error = "kernel layer index out of range";
                return false;
            }
            if (!validate_grid_desc(
                    kernel.fft_grid,
                    "kernel fft_grid",
                    error,
                    &expected_len)) {
                return false;
            }
            if (!kernel.kernel_xx || !kernel.kernel_yy || !kernel.kernel_zz ||
                !kernel.kernel_xy || !kernel.kernel_xz || !kernel.kernel_yz)
            {
                error = "kernel tensor spectra pointers must all be present";
                return false;
            }
            if (kernel.kernel_len != expected_len) {
                error = "kernel_len mismatch: expected "
                    + std::to_string(expected_len)
                    + ", got " + std::to_string(kernel.kernel_len);
                return false;
            }
        }
    }

    return true;
}

#if FULLMAG_HAS_CUDA
bool validate_rotated_dmi_multilayer_boundary_exchange_stiffness(
    Context &ctx,
    const std::vector<RotatedDmiMutationSnapshot::LayerState> &candidate_layers,
    std::string &error)
{
    if (ctx.multilayer_layers.empty() ||
        candidate_layers.size() != ctx.multilayer_layers.size()) {
        error =
            "RotatedInterfacialDmi boundary Aex validation requires a complete uploaded layer state";
        return false;
    }

    for (std::size_t layer_index = 0;
         layer_index < ctx.multilayer_layers.size();
         ++layer_index) {
        const auto &layer = ctx.multilayer_layers[layer_index];
        const auto &candidate = candidate_layers[layer_index];
        if (!candidate.has_rotated_interfacial_dmi ||
            candidate.D_rotated_interfacial == 0.0) {
            continue;
        }
        const auto &grid = layer.native_grid;
        uint64_t checked_cell_count = 0;
        if (grid.nx == 0 || grid.ny == 0 || grid.nz == 0 ||
            !checked_grid_cell_count(grid, checked_cell_count)) {
            error =
                "RotatedInterfacialDmi boundary Aex validation found an invalid layer grid";
            return false;
        }
        const uint64_t plane = static_cast<uint64_t>(grid.nx) * grid.ny;
        const uint64_t cell_count = plane * grid.nz;
        if (checked_cell_count != cell_count || layer.cell_count != cell_count ||
            cell_count > std::numeric_limits<std::size_t>::max()) {
            error =
                "RotatedInterfacialDmi boundary Aex validation found an unaddressable layer grid";
            return false;
        }

        // A finite positive layer coefficient is valid for every possible
        // boundary topology.  Avoid a device-to-host mask read in the common
        // valid case; only a non-positive/non-finite value needs topology.
        if (std::isfinite(layer.material.exchange_stiffness) &&
            layer.material.exchange_stiffness > 0.0) {
            continue;
        }
        if (!layer.has_active_mask) {
            error =
                "RotatedInterfacialDmi with open boundaries requires strictly positive finite Aex on every active boundary cell (layer "
                + std::to_string(layer.layer_index) + ")";
            return false;
        }
        if (layer.has_active_mask) {
            if (layer.active_mask == nullptr) {
                error =
                    "RotatedInterfacialDmi boundary Aex validation found a missing layer active mask";
                return false;
            }
        }
        std::vector<uint8_t> active_mask;
        try {
            active_mask.assign(static_cast<std::size_t>(cell_count), 1);
            const cudaError_t mask_status = fullmag_fdm_receipt_cuda_memcpy(
                ctx,
                active_mask.data(),
                layer.active_mask,
                static_cast<std::size_t>(cell_count) * sizeof(uint8_t),
                cudaMemcpyDeviceToHost);
            if (mask_status != cudaSuccess) {
                error =
                    "RotatedInterfacialDmi boundary Aex validation could not read a layer active mask: "
                    + std::string(cudaGetErrorString(mask_status));
                return false;
            }
        } catch (const std::exception &exception) {
            error =
                "RotatedInterfacialDmi boundary Aex validation could not stage a layer active mask: "
                + std::string(exception.what());
            return false;
        } catch (...) {
            error =
                "RotatedInterfacialDmi boundary Aex validation could not stage a layer active mask";
            return false;
        }

        const uint64_t dimensions[3] = {grid.nx, grid.ny, grid.nz};
        const uint64_t strides[3] = {1, grid.nx, plane};
        for (uint64_t z = 0; z < grid.nz; ++z) {
            for (uint64_t y = 0; y < grid.ny; ++y) {
                for (uint64_t x = 0; x < grid.nx; ++x) {
                    const uint64_t coordinates[3] = {x, y, z};
                    const uint64_t index = z * plane + y * grid.nx + x;
                    if (active_mask[index] == 0) continue;

                    bool touches_boundary = false;
                    for (int axis = 0; axis < 3; ++axis) {
                        const uint64_t coordinate = coordinates[axis];
                        const uint64_t dimension = dimensions[axis];
                        const uint64_t stride = strides[axis];
                        if (coordinate == 0 || coordinate + 1 == dimension) {
                            touches_boundary = true;
                        }
                        if (coordinate > 0 && active_mask[index - stride] == 0) {
                            touches_boundary = true;
                        }
                        if (coordinate + 1 < dimension &&
                            active_mask[index + stride] == 0) {
                            touches_boundary = true;
                        }
                    }

                    if (touches_boundary &&
                        !(std::isfinite(layer.material.exchange_stiffness) &&
                          layer.material.exchange_stiffness > 0.0)) {
                        error =
                            "RotatedInterfacialDmi with open or active-mask boundaries requires strictly positive finite Aex on every active boundary cell (layer "
                            + std::to_string(layer.layer_index) + ")";
                        return false;
                    }
                }
            }
        }
    }
    return true;
}
#endif

} // namespace

/* ── Availability ── */

int fullmag_fdm_is_available(void) {
#if FULLMAG_HAS_CUDA
    int device_count = 0;
    cudaError_t err = cudaGetDeviceCount(&device_count);
    if (err != cudaSuccess || device_count <= 0) {
        return 0;
    }
    auto selected = selected_cuda_device_from_env();
    if (selected.has_value() && *selected >= device_count) {
        return 0;
    }
    return 1;
#else
    return 0;
#endif
}

void fullmag_fdm_set_thread_cuda_device(int32_t ordinal) {
    if (ordinal < 0) {
        g_thread_cuda_device_override = std::nullopt;
    } else {
        g_thread_cuda_device_override = static_cast<int>(ordinal);
    }
}

uint64_t fullmag_fdm_capability_bits_v1(void) {
    // The single-grid CUDA integrators consume a device-resident Frozen Spins
    // mask after all physical RHS sources are assembled. Multilayer plans are
    // still rejected by the planner and do not advertise this lane.
    // Regional field drives accept HOST_MULTIPLIER terms through descriptor v3.
    uint64_t bits = FULLMAG_FDM_CAPABILITY_FROZEN_SPINS_V1 |
                    FULLMAG_FDM_CAPABILITY_HOST_MULTIPLIER_DRIVES_V1 |
                    FULLMAG_FDM_CAPABILITY_MTJ_TRANSPORT_CIRCUIT_V1;
#if FULLMAG_HAS_CUDA
    bits |= FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1 |
            FULLMAG_FDM_CAPABILITY_PIEZOELECTRIC_V1 |
            FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1 |
            FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1 |
            FULLMAG_FDM_CAPABILITY_VDW_THERMO_LLB_V1;
#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
    bits |= FULLMAG_FDM_CAPABILITY_TIER2_SPIN_TRANSPORT_V1;
#endif
#endif
    return bits;
}

/* ── Create ── */

/// Realized exchange operator carried by the v2 descriptor tail. The base
/// descriptor alone always means the uniform operator.
struct ExchangeOperatorInput {
    bool faces = false;
    const double *x_plus = nullptr;
    const double *y_plus = nullptr;
    const double *z_plus = nullptr;
    uint64_t len = 0;
    // Rotated interfacial DMI with a non-zero coefficient (the workspace
    // reservation flag alone does not mean the term couples cells).
    bool rotated_dmi_active = false;
};

static bool valid_cellwise_values(
    const double *values,
    uint64_t len,
    const uint8_t *active_mask,
    bool require_positive)
{
    for (uint64_t index = 0; index < len; ++index) {
        const double value = values[index];
        const bool active = active_mask == nullptr || active_mask[index] != 0;
        if (!std::isfinite(value) || value < 0.0 ||
            (require_positive && active && value <= 0.0)) {
            return false;
        }
    }
    return true;
}

static bool cellwise_values_equal_scalar(
    const double *values,
    uint64_t len,
    const uint8_t *active_mask,
    double scalar)
{
    for (uint64_t index = 0; index < len; ++index) {
        const bool active = active_mask == nullptr || active_mask[index] != 0;
        if (active && values[index] != scalar) {
            return false;
        }
    }
    return true;
}

static fullmag_fdm_backend *fullmag_fdm_backend_create_impl(
    const fullmag_fdm_plan_desc *plan,
    bool reserve_rotated_dmi,
    const ExchangeOperatorInput &exchange_operator,
    bool enable_async_preview_pool,
    bool static_field_probe = false,
    bool allow_zero_ms = false,
    bool has_vdw_exchange = false)
{
#if FULLMAG_HAS_CUDA
    if (!plan) return nullptr;

    auto *ctx = new (std::nothrow) Context();
    if (!ctx) return nullptr;
    ctx->enable_async_preview_pool = enable_async_preview_pool;
    ctx->static_field_probe = static_field_probe;
    if (plan->integrator == FULLMAG_FDM_INTEGRATOR_ABM3 &&
        plan->has_oersted_cylinder && plan->oersted_time_dep_kind != 0) {
        ctx->last_error = "abm3_time_dependent_source_unsupported: Oersted cylinder current must be constant";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (plan->integrator == FULLMAG_FDM_INTEGRATOR_ABM3 && plan->temperature > 0.0) {
        ctx->last_error = "abm3_thermal_unsupported: Brown noise requires a qualified fixed-step stochastic integrator";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    const bool has_frozen_spins = (plan->frozen_mask != nullptr
        || plan->frozen_mask_len != 0
        || plan->frozen_reference_xyz != nullptr
        || plan->frozen_reference_len != 0);
    if (has_frozen_spins) {
        uint64_t cell_count = 0;
        uint64_t reference_len = 0;
        if (!checked_grid_cell_count(plan->grid, cell_count) ||
            !fullmag_fdm_checked_vector_bytes(cell_count, 1, reference_len)) {
            ctx->last_error = "frozen_spins_cuda_abi_invalid: grid size overflows uint64_t";
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
        if (plan->frozen_mask == nullptr || plan->frozen_reference_xyz == nullptr
            || plan->frozen_mask_len != cell_count
            || plan->frozen_reference_len != reference_len)
        {
            ctx->last_error =
                "frozen_spins_cuda_abi_invalid: expected dense mask[cell_count] and f64 reference[3*cell_count]";
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
    }
    if (plan->precision == FULLMAG_FDM_PRECISION_SINGLE
        && plan->boundary_correction != FULLMAG_FDM_BOUNDARY_NONE)
    {
        ctx->last_error =
            "FDM FP32 sub-cell boundary correction is unavailable until field/energy parity is qualified; use double precision or boundary_correction=none";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (plan->precision != FULLMAG_FDM_PRECISION_DOUBLE &&
        (plan->ku1_field != nullptr || plan->ku2_field != nullptr))
    {
        ctx->last_error = "single_grid_spatial_anisotropy_requires_fp64_double";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (plan->boundary_correction == FULLMAG_FDM_BOUNDARY_FULL) {
        // Note 0400 (T1 consistency): the T1 stencil over-couples grid-aligned free faces
        // by 4/3 and counts the cut volume twice.
        ctx->last_error =
            "fdm_boundary_correction_t1_unqualified: T1 boundary-corrected exchange is not consistent with the planner's boundary distances (note 0400, T1 consistency); use boundary_correction=volume or none";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    // T0 is volume-weighted FFT only (note 0550). Reject stale plans
    // before device selection, memory estimation or any upload. Old empty
    // vectors may have non-null data pointers, so check the flag and sizes.
    if (plan->has_demag_boundary_corr != 0 || plan->demag_corr_target_count != 0 ||
        plan->demag_corr_stencil_size != 0) {
        ctx->last_error =
            "fdm_sparse_demag_unqualified: rebuild the plan; T0 uses only volume-weighted FFT sources";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (plan->boundary_correction == FULLMAG_FDM_BOUNDARY_VOLUME) {
        uint64_t count = 0;
        if (!checked_grid_cell_count(plan->grid, count) || count == 0 ||
            !plan->volume_fraction || plan->volume_fraction_len != count ||
            !plan->face_link_xp || !plan->face_link_xm ||
            !plan->face_link_yp || !plan->face_link_ym ||
            !plan->face_link_zp || !plan->face_link_zm) {
            ctx->last_error =
                "fdm_boundary_geometry_invalid: T0 requires one volume fraction and six face links per cell";
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
    }
    if (plan->enable_demag != 0 && plan->demag_kernel_spectrum_len == 0) {
        ctx->last_error =
            "FDM CUDA demag requires validated Newell tensor spectra; automatic native spectrum construction is unavailable";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (!select_cuda_device_if_requested(*ctx) || !apply_cuda_wait_mode_if_requested(*ctx)) {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    int device_ordinal = -1;
    if (cudaGetDevice(&device_ordinal) != cudaSuccess) {
        ctx->last_error = "failed to capture selected CUDA device for execution receipt";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    fullmag_fdm_set_device_ordinal(*ctx->execution_receipt, device_ordinal);

    // Copy grid
    ctx->nx = plan->grid.nx;
    ctx->ny = plan->grid.ny;
    ctx->nz = plan->grid.nz;
    if (!checked_grid_cell_count(plan->grid, ctx->cell_count)) {
        ctx->last_error = "grid cell count overflows uint64_t";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    ctx->dx = plan->grid.dx;
    ctx->dy = plan->grid.dy;
    ctx->dz = plan->grid.dz;

    // Copy material
    ctx->Ms    = plan->material.saturation_magnetisation;
    ctx->A     = plan->material.exchange_stiffness;
    ctx->alpha = plan->material.damping;
    ctx->gamma = plan->material.gyromagnetic_ratio;

    // Execution config
    ctx->precision  = plan->precision;
    ctx->integrator = plan->integrator;
    if (plan->stats_mode == FULLMAG_FDM_STATS_REQUESTED) {
        ctx->last_error =
            "requested stats mode requires fullmag_fdm_backend_set_stats_policy_v1";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    ctx->stats_mode = plan->stats_mode == FULLMAG_FDM_STATS_NONE
        ? FULLMAG_FDM_STATS_NONE
        : plan->stats_mode == FULLMAG_FDM_STATS_CONTROL
            ? FULLMAG_FDM_STATS_CONTROL
            : FULLMAG_FDM_STATS_FULL;
    ctx->stats_stride = plan->stats_stride == 0 ? 1 : plan->stats_stride;
    ctx->disable_precession = plan->disable_precession != 0;
    ctx->enable_exchange = plan->enable_exchange != 0;
    ctx->enable_demag = plan->enable_demag != 0;
    ctx->has_external_field = plan->has_external_field != 0;
    ctx->has_active_mask = plan->active_mask != nullptr;
    ctx->has_frozen_mask = plan->frozen_mask != nullptr;
    ctx->has_region_mask = plan->region_mask != nullptr;
    ctx->has_exchange_faces = exchange_operator.faces;
    ctx->has_demag_tensor_kernel = plan->demag_kernel_spectrum_len != 0;
    ctx->external_field[0] = plan->external_field_am[0];
    ctx->external_field[1] = plan->external_field_am[1];
    ctx->external_field[2] = plan->external_field_am[2];
    ctx->active_cell_count = ctx->cell_count;

    // Uniaxial Anisotropy
    ctx->has_uniaxial_anisotropy =
        (plan->has_uniaxial_anisotropy != 0) ||
        (plan->ku1_field != nullptr) ||
        (plan->ku2_field != nullptr);
    ctx->Ku1 = plan->uniaxial_anisotropy_constant;
    ctx->Ku2 = plan->uniaxial_anisotropy_k2;
    ctx->anisU[0] = plan->anisotropy_axis[0];
    ctx->anisU[1] = plan->anisotropy_axis[1];
    ctx->anisU[2] = plan->anisotropy_axis[2];

    // Cubic Anisotropy
    ctx->has_cubic_anisotropy = plan->has_cubic_anisotropy != 0;
    ctx->Kc1 = plan->cubic_Kc1;
    ctx->Kc2 = plan->cubic_Kc2;
    ctx->Kc3 = plan->cubic_Kc3;
    ctx->cubic_axis1[0] = plan->cubic_axis1[0];
    ctx->cubic_axis1[1] = plan->cubic_axis1[1];
    ctx->cubic_axis1[2] = plan->cubic_axis1[2];
    ctx->cubic_axis2[0] = plan->cubic_axis2[0];
    ctx->cubic_axis2[1] = plan->cubic_axis2[1];
    ctx->cubic_axis2[2] = plan->cubic_axis2[2];

    // DMI
    ctx->has_interfacial_dmi = plan->has_interfacial_dmi != 0;
    ctx->D_interfacial = plan->dmi_D_interfacial;
    ctx->has_rotated_interfacial_dmi = false;
    ctx->D_rotated_interfacial = 0.0;
    ctx->has_bulk_dmi = plan->has_bulk_dmi != 0;
    ctx->D_bulk = plan->dmi_D_bulk;

    // Magnetoelastic coupling (prescribed strain)
    ctx->has_magnetoelastic = plan->has_magnetoelastic != 0;
    ctx->mel_b1 = plan->mel_b1;
    ctx->mel_b2 = plan->mel_b2;
    for (int i = 0; i < 6; ++i) {
        ctx->mel_strain[i] = plan->mel_strain[i];
    }

    // Thermal noise
    ctx->temperature = plan->temperature;
    ctx->thermal_seed = plan->thermal_seed;
    if (ctx->temperature > 0.0 && ctx->thermal_seed == 0) {
        std::random_device entropy;
        ctx->thermal_seed =
            (static_cast<uint64_t>(entropy()) << 32) ^ static_cast<uint64_t>(entropy());
        if (ctx->thermal_seed == 0) ctx->thermal_seed = 1;
    }

    // Shared spin-torque inputs
    double px = plan->stt_p_x;
    double py = plan->stt_p_y;
    double pz = plan->stt_p_z;
    double p_sq = px*px + py*py + pz*pz;

    // Zhang-Li STT
    ctx->has_zhang_li_stt = (plan->current_density_x != 0 || plan->current_density_y != 0 || plan->current_density_z != 0)
                         && plan->stt_degree > 0
                         && !(p_sq > 0.0 && plan->stt_lambda > 0.0);
    ctx->current_density_x = plan->current_density_x;
    ctx->current_density_y = plan->current_density_y;
    ctx->current_density_z = plan->current_density_z;
    ctx->stt_degree = plan->stt_degree;
    ctx->stt_beta = plan->stt_beta;
    ctx->zhang_li_formula = plan->zhang_li_formula;
    if (ctx->has_zhang_li_stt && ctx->Ms > 0) {
        // Keep the historical v0 coefficient byte-for-byte stable.  The
        // MuMax3 realization uses the constants and 1/2 factor from
        // addzhanglitorque2.cu; its central spatial stencil is selected in
        // the CUDA RHS kernel by the same explicit formula discriminator.
        const bool mumax3 =
            ctx->zhang_li_formula == FULLMAG_FDM_ZHANG_LI_MUMAX3_CENTRAL_V1;
        double mu_B = mumax3 ? 9.2740091523e-24 : 9.274009994e-24; // J/T
        double e = mumax3 ? 1.60217646e-19 : 1.60217662e-19;       // C
        double denominator = e * ctx->Ms * (1.0 + ctx->stt_beta * ctx->stt_beta);
        if (mumax3) {
            denominator *= 2.0;
        }
        double b = (ctx->stt_degree * mu_B) / denominator;
        ctx->stt_u_pf = b;
    } else {
        ctx->stt_u_pf = 0.0;
    }

    // Slonczewski STT (CPP / SOT)
    ctx->has_slonczewski_stt = p_sq > 0.0 && plan->stt_lambda > 0.0 
                            && (plan->current_density_x != 0 || plan->current_density_y != 0 || plan->current_density_z != 0);
    ctx->stt_p_x = px;
    ctx->stt_p_y = py;
    ctx->stt_p_z = pz;
    ctx->stt_lambda = plan->stt_lambda;
    ctx->stt_epsilon_prime = plan->stt_epsilon_prime;
    ctx->slonczewski_formula = plan->slonczewski_formula;
    ctx->has_slonczewski_active_mask = plan->slonczewski_active_mask != nullptr;
    ctx->stt_stack_normal[0] = plan->stt_stack_normal[0];
    ctx->stt_stack_normal[1] = plan->stt_stack_normal[1];
    ctx->stt_stack_normal[2] = plan->stt_stack_normal[2];
    
    if (ctx->has_slonczewski_stt && ctx->Ms > 0 && ctx->dz > 0) {
        double hbar = 1.054571817e-34; // Reduced Planck constant (J s)
        double e = ctx->slonczewski_formula == FULLMAG_FDM_SLONCZEWSKI_FULLMAG_V2
            ? 1.602176634e-19
            : 1.60217662e-19;          // Elementary charge (C)
        double mu_0 = 4.0 * kFullmagPi * 1e-7; // Vacuum permeability
        double js = sqrt(ctx->current_density_x*ctx->current_density_x +
                         ctx->current_density_y*ctx->current_density_y +
                         ctx->current_density_z*ctx->current_density_z);
        // Explicit-RHS prefactor: gamma_mu0 * J_n * hbar /
        // (e * mu_0 * M_s * d) for canonical v2; the legacy branch keeps
        // the historical 1/(2e) evaluator byte-for-byte.
        // Use explicit free layer thickness if provided, otherwise cell dz
        double d_free = plan->stt_free_layer_thickness > 0.0
                      ? plan->stt_free_layer_thickness : ctx->dz;
        double current_sign = plan->stt_current_sign == 0.0 ? 1.0 : plan->stt_current_sign;
        double signed_current = current_sign * js;
        double denominator_factor = 2.0;
        if (ctx->slonczewski_formula == FULLMAG_FDM_SLONCZEWSKI_FULLMAG_V2) {
            const double normal_norm = std::sqrt(
                ctx->stt_stack_normal[0] * ctx->stt_stack_normal[0] +
                ctx->stt_stack_normal[1] * ctx->stt_stack_normal[1] +
                ctx->stt_stack_normal[2] * ctx->stt_stack_normal[2]);
            if (!std::isfinite(normal_norm) || normal_norm <= 0.0) {
                ctx->last_error = "slonczewski.fullmag.v2 requires a finite nonzero stack normal";
                return reinterpret_cast<fullmag_fdm_backend *>(ctx);
            }
            ctx->stt_stack_normal[0] /= normal_norm;
            ctx->stt_stack_normal[1] /= normal_norm;
            ctx->stt_stack_normal[2] /= normal_norm;
            signed_current =
                ctx->current_density_x * ctx->stt_stack_normal[0] +
                ctx->current_density_y * ctx->stt_stack_normal[1] +
                ctx->current_density_z * ctx->stt_stack_normal[2];
            denominator_factor = 1.0;
        }
        ctx->stt_cpp_pf = (signed_current * hbar * ctx->gamma) /
            (denominator_factor * e * mu_0 * ctx->Ms * d_free);
    } else {
        ctx->stt_cpp_pf = 0.0;
    }

    // ── Spin-Orbit Torque (SOT) ──
    ctx->has_sot       = plan->has_sot != 0;
    ctx->sot_formula   = plan->sot_formula;
    ctx->sot_je        = plan->sot_je;
    ctx->sot_xi_dl     = plan->sot_xi_dl;
    ctx->sot_xi_fl     = plan->sot_xi_fl;
    ctx->sot_sigma[0]  = plan->sot_sigma[0];
    ctx->sot_sigma[1]  = plan->sot_sigma[1];
    ctx->sot_sigma[2]  = plan->sot_sigma[2];
    ctx->sot_thickness =
        plan->sot_formula == FULLMAG_FDM_PRESCRIBED_SOT_V1
            ? plan->sot_thickness
            : (plan->sot_thickness > 0.0 ? plan->sot_thickness : 1.0e-9);
    ctx->has_sot_active_mask = plan->sot_active_mask != nullptr;

    // ── Oersted field (cylindrical conductor) ──
    ctx->has_oersted_cylinder = plan->has_oersted_cylinder != 0;
    ctx->oersted_current = plan->oersted_current;
    ctx->oersted_radius = plan->oersted_radius;
    for (int i = 0; i < 3; ++i) {
        ctx->oersted_center[i] = plan->oersted_center[i];
        ctx->oersted_axis[i] = plan->oersted_axis[i];
    }
    ctx->oersted_time_dep_kind = plan->oersted_time_dep_kind;
    ctx->oersted_time_dep_freq = plan->oersted_time_dep_freq;
    ctx->oersted_time_dep_phase = plan->oersted_time_dep_phase;
    ctx->oersted_time_dep_offset = plan->oersted_time_dep_offset;
    ctx->oersted_time_dep_t_on = plan->oersted_time_dep_t_on;
    ctx->oersted_time_dep_t_off = plan->oersted_time_dep_t_off;
    const bool has_oersted_field = plan->oersted_field_xyz != nullptr && plan->oersted_field_len != 0;
    ctx->has_oersted_field = ctx->has_oersted_cylinder || has_oersted_field;

    // Legacy v1 compatibility: embedded RK retained its historical adaptive
    // interpretation. Canonical fixed/adaptive semantics use the v2 symbol.
    ctx->adaptive_enabled =
        plan->integrator == FULLMAG_FDM_INTEGRATOR_DP45 ||
        plan->integrator == FULLMAG_FDM_INTEGRATOR_RK23;
    ctx->adaptive_tolerance_mode = FULLMAG_FDM_ADAPTIVE_MAX_ERROR;
    ctx->adaptive_atol = plan->adaptive_max_error > 0 ? plan->adaptive_max_error : 1e-5;
    ctx->adaptive_rtol = 0.0;
    ctx->adaptive_dt_min    = plan->adaptive_dt_min > 0    ? plan->adaptive_dt_min    : 1e-18;
    ctx->adaptive_dt_max    = plan->adaptive_dt_max > 0    ? plan->adaptive_dt_max    : 1e-10;
    ctx->adaptive_safety = plan->adaptive_headroom > 0  ? plan->adaptive_headroom  : 0.8;
    // Legacy v1 had no ratio clamp beyond dt_min/dt_max.
    ctx->adaptive_growth_limit = 1.0e300;
    ctx->adaptive_shrink_limit = 1.0e-300;
    ctx->adaptive_canonical_controller = false;

    // Validate
    if (ctx->cell_count == 0) {
        ctx->last_error = "grid has zero cells";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    uint64_t setup_bytes = 0;
    const uint64_t scalar_bytes =
        ctx->precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? sizeof(double) : sizeof(float);
    if (!fullmag_fdm_checked_vector_bytes(
            ctx->cell_count, scalar_bytes, setup_bytes)) {
        fullmag_fdm_invalidate_execution_receipt(*ctx->execution_receipt);
        ctx->last_error = "initial magnetization byte count overflow";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    const uint64_t expected_len = setup_bytes / scalar_bytes;
    if (plan->initial_magnetization_len != expected_len) {
        ctx->last_error = "initial_magnetization_len mismatch: expected "
            + std::to_string(expected_len)
            + ", got " + std::to_string(plan->initial_magnetization_len);
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_active_mask && plan->active_mask_len != ctx->cell_count) {
        ctx->last_error = "active_mask_len mismatch: expected "
            + std::to_string(ctx->cell_count)
            + ", got " + std::to_string(plan->active_mask_len);
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_active_mask &&
        std::none_of(
            plan->active_mask,
            plan->active_mask + plan->active_mask_len,
            [](uint8_t active) { return active != 0; })) {
        ctx->last_error = "active_mask contains no active cells";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_sot && ctx->sot_formula != FULLMAG_FDM_PRESCRIBED_SOT_LEGACY_V0 &&
        ctx->sot_formula != FULLMAG_FDM_PRESCRIBED_SOT_V1)
    {
        ctx->last_error = "unsupported prescribed SOT formula discriminator";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_sot && ctx->sot_formula == FULLMAG_FDM_PRESCRIBED_SOT_V1 &&
        (!ctx->has_sot_active_mask || plan->sot_active_mask_len != ctx->cell_count))
    {
        ctx->last_error = "prescribed SOT requires sot_active_mask_len equal to cell_count";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_slonczewski_stt &&
        ctx->slonczewski_formula != FULLMAG_FDM_SLONCZEWSKI_LEGACY_FULLMAG_V0 &&
        ctx->slonczewski_formula != FULLMAG_FDM_SLONCZEWSKI_FULLMAG_V2)
    {
        ctx->last_error = "unsupported Slonczewski formula discriminator";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_slonczewski_stt &&
        ctx->slonczewski_formula == FULLMAG_FDM_SLONCZEWSKI_FULLMAG_V2 &&
        (!ctx->has_slonczewski_active_mask ||
         plan->slonczewski_active_mask_len != ctx->cell_count))
    {
        ctx->last_error = "slonczewski.fullmag.v2 requires slonczewski_active_mask_len equal to cell_count";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if ((!ctx->has_slonczewski_stt ||
         ctx->slonczewski_formula != FULLMAG_FDM_SLONCZEWSKI_FULLMAG_V2) &&
        (ctx->has_slonczewski_active_mask || plan->slonczewski_active_mask_len != 0))
    {
        ctx->last_error = "slonczewski_active_mask requires slonczewski.fullmag.v2";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_sot && ctx->sot_formula == FULLMAG_FDM_PRESCRIBED_SOT_V1 &&
        (!std::isfinite(ctx->sot_je) || !std::isfinite(ctx->sot_xi_dl) ||
         !std::isfinite(ctx->sot_xi_fl) || !std::isfinite(ctx->sot_thickness) ||
         ctx->sot_thickness <= 0.0 || !std::isfinite(ctx->sot_sigma[0]) ||
         !std::isfinite(ctx->sot_sigma[1]) || !std::isfinite(ctx->sot_sigma[2]) ||
         (ctx->sot_sigma[0] == 0.0 && ctx->sot_sigma[1] == 0.0 &&
          ctx->sot_sigma[2] == 0.0)))
    {
        ctx->last_error = "prescribed_sot.fullmag.v1 parameters are invalid";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if ((ctx->sot_formula != FULLMAG_FDM_PRESCRIBED_SOT_V1 || !ctx->has_sot) &&
        (ctx->has_sot_active_mask || plan->sot_active_mask_len != 0))
    {
        ctx->last_error = "sot_active_mask requires prescribed_sot.fullmag.v1";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_oersted_cylinder && has_oersted_field) {
        ctx->last_error =
            "oersted configuration is ambiguous: provide either OerstedCylinder or oersted_field_xyz, not both";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    const bool has_cellwise_dmi_field =
        plan->dind_field != nullptr || plan->dbulk_field != nullptr
        || plan->dind_field_len != 0 || plan->dbulk_field_len != 0;
    if (has_cellwise_dmi_field) {
        ctx->last_error =
            "fdm_cuda_heterogeneous_material_unsupported:cellwise_dmi: cellwise DMI fields are not supported on native FDM CUDA";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    ctx->allow_zero_ms = allow_zero_ms;
    const struct {
        const char *name;
        const double *values;
        uint64_t len;
        bool require_positive;
    } cellwise_material_fields[] = {
        {"ms_field", plan->ms_field, plan->ms_field_len, !allow_zero_ms},
        {"a_field", plan->a_field, plan->a_field_len, false},
        {"alpha_field", plan->alpha_field, plan->alpha_field_len, false},
    };
    for (const auto &field : cellwise_material_fields) {
        if ((field.values == nullptr) != (field.len == 0) ||
            (field.values != nullptr && field.len != ctx->cell_count)) {
            ctx->last_error = std::string(field.name) + " must be null or provide cell_count="
                + std::to_string(ctx->cell_count) + " values, got len="
                + std::to_string(field.len);
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
        if (field.values != nullptr &&
            !valid_cellwise_values(
                field.values, field.len, plan->active_mask, field.require_positive)) {
            ctx->last_error = std::string(field.name)
                + " must be finite and >= 0"
                + (field.require_positive ? " and > 0 on active cells" : "");
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
    }
    if (exchange_operator.faces) {
        if (exchange_operator.len != ctx->cell_count ||
            !exchange_operator.x_plus || !exchange_operator.y_plus || !exchange_operator.z_plus ||
            !valid_cellwise_values(exchange_operator.x_plus, exchange_operator.len, nullptr, false) ||
            !valid_cellwise_values(exchange_operator.y_plus, exchange_operator.len, nullptr, false) ||
            !valid_cellwise_values(exchange_operator.z_plus, exchange_operator.len, nullptr, false)) {
            ctx->last_error =
                "exchange face coefficients must be three finite, non-negative arrays of cell_count values";
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
        const bool interfacial_dmi =
            (plan->has_interfacial_dmi != 0 && plan->dmi_D_interfacial != 0.0) ||
            exchange_operator.rotated_dmi_active;
        const bool bulk_dmi = plan->has_bulk_dmi != 0 && plan->dmi_D_bulk != 0.0;
        if (interfacial_dmi || bulk_dmi) {
            // Note 0104: a zero connection between two active cells is a free
            // surface for exchange, but the DMI stencils would couple across it.
            // Interfacial DMI couples only x/y neighbours; bulk DMI also z.
            const bool scanned_axes[3] = {true, true, bulk_dmi};
            const uint64_t nx = plan->grid.nx, ny = plan->grid.ny, nz = plan->grid.nz;
            const uint64_t dims[3] = {nx, ny, nz};
            const uint64_t strides[3] = {1u, nx, nx * ny};
            const int periodic[3] = {plan->periodic_x, plan->periodic_y, plan->periodic_z};
            const double *coefficients[3] = {
                exchange_operator.x_plus, exchange_operator.y_plus, exchange_operator.z_plus};
            const auto active = [&](uint64_t index) {
                return plan->active_mask == nullptr || plan->active_mask[index] != 0;
            };
            for (uint64_t index = 0; index < ctx->cell_count; ++index) {
                if (!active(index)) continue;
                const uint64_t coords[3] = {index % nx, (index / nx) % ny, index / (nx * ny)};
                for (int axis = 0; axis < 3; ++axis) {
                    if (!scanned_axes[axis]) continue;
                    uint64_t neighbor = 0;
                    if (coords[axis] + 1 < dims[axis]) {
                        neighbor = index + strides[axis];
                    } else if (periodic[axis] != 0 && dims[axis] > 1) {
                        neighbor = index - coords[axis] * strides[axis];
                    } else {
                        continue;
                    }
                    const bool paramagnetic_pair =
                        allow_zero_ms && plan->ms_field != nullptr &&
                        (plan->ms_field[index] <= 0.0 || plan->ms_field[neighbor] <= 0.0);
                    if (active(neighbor) && !paramagnetic_pair && coefficients[axis][index] == 0.0) {
                        ctx->last_error =
                            "fdm_dmi_decoupled_exchange_connection: DMI is not supported with a zero exchange connection between two active cells (note 0104)";
                        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
                    }
                }
            }
        }
    }
    if (plan->enable_exchange != 0 && !exchange_operator.faces && !has_vdw_exchange &&
        plan->a_field != nullptr &&
        !cellwise_values_equal_scalar(
            plan->a_field, plan->a_field_len, plan->active_mask,
            plan->material.exchange_stiffness)) {
        // CUDA exchange reads A only from the face tail (unless 18-neighbor vdW
        // exchange is active). A variable a_field without faces would silently
        // run with the scalar A.
        ctx->last_error =
            "a_field_requires_exchange_faces: a cellwise A that differs from the scalar "
            "exchange stiffness must be passed as FACES exchange coefficients";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    // Face coefficients only change exchange; the terms below read the scalar
    // Ms/alpha (or a local A) and are blocked for cellwise material fields.
    const bool cellwise_ms_or_alpha =
        plan->ms_field != nullptr || plan->alpha_field != nullptr;
    if (cellwise_ms_or_alpha || plan->a_field != nullptr) {
        const char *owner = nullptr;
        if (!cellwise_ms_or_alpha) {
            // Only a variable A: exchange itself is fully supported.
        } else if (plan->boundary_correction != FULLMAG_FDM_BOUNDARY_NONE &&
                   plan->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
            owner = "boundary_correction";
        } else if (ctx->has_zhang_li_stt || ctx->has_slonczewski_stt || ctx->has_sot) {
            owner = "spin_torque";
        } else if (reserve_rotated_dmi && plan->ms_field != nullptr &&
                   plan->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
            owner = "rotated_dmi_variable_ms";
        }
        if (owner == nullptr && plan->a_field != nullptr &&
            plan->precision != FULLMAG_FDM_PRECISION_DOUBLE &&
            (plan->has_interfacial_dmi != 0 || plan->has_bulk_dmi != 0 || reserve_rotated_dmi)) {
            owner = "dmi_variable_exchange";
        }
        if (owner != nullptr) {
            ctx->last_error = std::string("fdm_cuda_heterogeneous_material_unsupported:") + owner
                + ": heterogeneous Ms/A/alpha does not yet combine with this term on native FDM CUDA";
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
    }
    if (has_oersted_field && plan->oersted_field_len != ctx->cell_count * 3u) {
        ctx->last_error = "oersted_field_len mismatch: expected "
            + std::to_string(ctx->cell_count * 3u)
            + ", got " + std::to_string(plan->oersted_field_len);
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_region_mask && plan->region_mask_len != ctx->cell_count) {
        ctx->last_error = "region_mask_len mismatch: expected "
            + std::to_string(ctx->cell_count)
            + ", got " + std::to_string(plan->region_mask_len);
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (plan->exchange_lut != nullptr || plan->exchange_lut_len != 0 ||
        plan->exchange_pairs != nullptr || plan->exchange_pair_count != 0 ||
        (plan->exchange_pair_default != FULLMAG_FDM_EXCHANGE_PAIR_UNSPECIFIED &&
         plan->exchange_pair_default != FULLMAG_FDM_EXCHANGE_PAIR_HARMONIC_MEAN)) {
        ctx->last_error =
            "fdm_exchange_lut_retired: region-pair exchange tables are retired; pass per-connection face coefficients through the fullmag_fdm_plan_desc_v2 exchange-operator tail";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (plan->enable_exchange != 0 && ctx->has_region_mask && !exchange_operator.faces &&
        plan->exchange_pair_default == FULLMAG_FDM_EXCHANGE_PAIR_UNSPECIFIED) {
        // Historically UNSPECIFIED with a region mask and no LUT decoupled
        // regions (A_ij = 0). The uniform operator would re-couple them, so
        // such a descriptor must state its coupling explicitly. Without
        // exchange the mask only serves observables and stays accepted.
        ctx->last_error =
            "fdm_exchange_pair_unspecified_retired: a region mask with exchange_pair_default=UNSPECIFIED historically decoupled regions; pass HARMONIC_MEAN for the uniform operator or FACES coefficients for any other coupling";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_active_mask) {
        ctx->active_mask_host.assign(plan->active_mask, plan->active_mask + plan->active_mask_len);
        ctx->active_cell_count = 0;
        for (uint8_t value : ctx->active_mask_host) {
            if (value != 0) {
                ctx->active_cell_count++;
            }
        }
    }
    if (ctx->has_region_mask) {
        ctx->region_mask_host.assign(plan->region_mask, plan->region_mask + plan->region_mask_len);
    }
    if (ctx->has_demag_tensor_kernel) {
        if (!plan->demag_kernel_xx_spectrum || !plan->demag_kernel_yy_spectrum
            || !plan->demag_kernel_zz_spectrum || !plan->demag_kernel_xy_spectrum
            || !plan->demag_kernel_xz_spectrum || !plan->demag_kernel_yz_spectrum)
        {
            ctx->last_error = "demag kernel spectra pointers must all be present when demag_kernel_spectrum_len is set";
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
        const bool has_explicit_fft_dims =
            plan->demag_fft_nx != 0 || plan->demag_fft_ny != 0 || plan->demag_fft_nz != 0;
        if (has_explicit_fft_dims) {
            if (plan->demag_fft_nx == 0 || plan->demag_fft_ny == 0 || plan->demag_fft_nz == 0) {
                ctx->last_error = "demag FFT dimensions must either all be zero or all be non-zero";
                return reinterpret_cast<fullmag_fdm_backend *>(ctx);
            }
            uint64_t expected_spectrum_len = 0;
            if (!checked_scaled_product3(
                    plan->demag_fft_nx,
                    plan->demag_fft_ny,
                    plan->demag_fft_nz,
                    2,
                    expected_spectrum_len)) {
                ctx->last_error = "demag FFT spectrum length overflows uint64_t";
                return reinterpret_cast<fullmag_fdm_backend *>(ctx);
            }
            if (plan->demag_kernel_spectrum_len != expected_spectrum_len) {
                ctx->last_error = "demag_kernel_spectrum_len mismatch: expected "
                    + std::to_string(expected_spectrum_len)
                    + " for explicit FFT dimensions "
                    + std::to_string(plan->demag_fft_nx) + "x"
                    + std::to_string(plan->demag_fft_ny) + "x"
                    + std::to_string(plan->demag_fft_nz)
                    + ", got " + std::to_string(plan->demag_kernel_spectrum_len);
                return reinterpret_cast<fullmag_fdm_backend *>(ctx);
            }
            ctx->fft_nx = plan->demag_fft_nx;
            ctx->fft_ny = plan->demag_fft_ny;
            ctx->fft_nz = plan->demag_fft_nz;
            ctx->thin_film_2d_demag = ctx->fft_nz == 1;
            if (ctx->nz > 1 &&
                plan->periodic_x == 0 && plan->periodic_y == 0 && plan->periodic_z == 0 &&
                plan->boundary_correction == FULLMAG_FDM_BOUNDARY_NONE &&
                plan->has_demag_boundary_corr == 0 &&
                (ctx->has_active_mask || plan->ms_field != nullptr))
            {
                const uint64_t plane_cells =
                    static_cast<uint64_t>(ctx->nx) * static_cast<uint64_t>(ctx->ny);
                uint32_t z_min = ctx->nz;
                uint32_t z_max = 0;
                bool found = false;
                for (uint32_t z = 0; z < ctx->nz; ++z) {
                    const uint64_t base = static_cast<uint64_t>(z) * plane_cells;
                    bool plane_active = false;
                    for (uint64_t offset = 0; offset < plane_cells; ++offset) {
                        const uint64_t idx = base + offset;
                        if (ctx->has_active_mask && ctx->active_mask_host[idx] == 0) {
                            continue;
                        }
                        const double ms = plan->ms_field != nullptr
                            ? plan->ms_field[idx]
                            : plan->material.saturation_magnetisation;
                        if (std::isfinite(ms) && ms > 0.0) {
                            plane_active = true;
                            break;
                        }
                    }
                    if (plane_active) {
                        if (!found) z_min = z;
                        z_max = z;
                        found = true;
                    }
                }
                if (found) {
                    const uint32_t nz_span = z_max - z_min + 1u;
                    const uint32_t expected_slab_pz =
                        nz_span == 1u ? 1u : 2u * nz_span;
                    if (nz_span < ctx->nz &&
                        ctx->fft_nx == 2u * ctx->nx &&
                        ctx->fft_ny == 2u * ctx->ny &&
                        ctx->fft_nz == expected_slab_pz)
                    {
                        ctx->demag_z_slab_active = true;
                        ctx->demag_z_min = z_min;
                        ctx->demag_z_span = nz_span;
                    }
                }
            }
        } else {
            const uint64_t padded_nx = static_cast<uint64_t>(ctx->nx) * 2;
            const uint64_t padded_ny = static_cast<uint64_t>(ctx->ny) * 2;
            const uint64_t padded_nz = static_cast<uint64_t>(ctx->nz) * 2;
            uint64_t expected_spectrum_len_3d = 0;
            uint64_t expected_spectrum_len_2d = 0;
            if (!checked_scaled_product3(
                    padded_nx,
                    padded_ny,
                    padded_nz,
                    2,
                    expected_spectrum_len_3d) ||
                !checked_scaled_product3(
                    padded_nx,
                    padded_ny,
                    1,
                    2,
                    expected_spectrum_len_2d)) {
                ctx->last_error = "implicit demag FFT spectrum length overflows uint64_t";
                return reinterpret_cast<fullmag_fdm_backend *>(ctx);
            }
            if (ctx->nz == 1 && plan->demag_kernel_spectrum_len == expected_spectrum_len_2d) {
                ctx->thin_film_2d_demag = true;
            } else if (plan->demag_kernel_spectrum_len == expected_spectrum_len_3d) {
                ctx->thin_film_2d_demag = false;
            } else {
                ctx->last_error = "demag_kernel_spectrum_len mismatch: expected "
                    + std::to_string(expected_spectrum_len_3d)
                    + " (3D)"
                    + (ctx->nz == 1
                        ? " or " + std::to_string(expected_spectrum_len_2d) + " (thin-film 2D)"
                        : std::string())
                    + ", got " + std::to_string(plan->demag_kernel_spectrum_len);
                return reinterpret_cast<fullmag_fdm_backend *>(ctx);
            }
        }
    }

    if (!context_preflight_single_grid_workspace(*ctx, *plan, reserve_rotated_dmi)) {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }

    // Allocate device buffers
    if (!context_alloc_device(*ctx)) {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }

    if (ctx->has_active_mask &&
        !context_upload_active_mask(*ctx, plan->active_mask, plan->active_mask_len))
    {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_frozen_mask &&
        !context_upload_frozen_spins(
            *ctx,
            plan->frozen_mask,
            plan->frozen_mask_len,
            plan->frozen_reference_xyz,
            plan->frozen_reference_len))
    {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_sot_active_mask &&
        !context_upload_sot_active_mask(
            *ctx, plan->sot_active_mask, plan->sot_active_mask_len))
    {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_slonczewski_active_mask &&
        !context_upload_slonczewski_active_mask(
            *ctx, plan->slonczewski_active_mask, plan->slonczewski_active_mask_len))
    {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_region_mask &&
        !context_upload_region_mask(*ctx, plan->region_mask, plan->region_mask_len))
    {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (ctx->has_exchange_faces &&
        !context_upload_exchange_faces(
            *ctx,
            exchange_operator.x_plus,
            exchange_operator.y_plus,
            exchange_operator.z_plus,
            exchange_operator.len))
    {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (plan->a_field != nullptr) {
        ctx->a_field_host.assign(plan->a_field, plan->a_field + ctx->cell_count);
    }
    if ((plan->ms_field != nullptr || plan->alpha_field != nullptr) &&
        !context_upload_material_fields(
            *ctx, plan->ms_field, plan->alpha_field, ctx->cell_count))
    {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (plan->demag_kernel_spectrum_len != 0 &&
        !context_upload_demag_kernel_spectra(
            *ctx,
            plan->demag_kernel_xx_spectrum,
            plan->demag_kernel_yy_spectrum,
            plan->demag_kernel_zz_spectrum,
            plan->demag_kernel_xy_spectrum,
            plan->demag_kernel_xz_spectrum,
            plan->demag_kernel_yz_spectrum,
            plan->demag_kernel_spectrum_len))
    {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }

    // Upload boundary correction geometry data (T0/T1)
    if (plan->boundary_correction != FULLMAG_FDM_BOUNDARY_NONE
        && plan->volume_fraction != nullptr
        && plan->volume_fraction_len == ctx->cell_count)
    {
        uint8_t tier = static_cast<uint8_t>(plan->boundary_correction);
        double phi_floor = plan->boundary_phi_floor > 0.0
            ? plan->boundary_phi_floor : 0.05;
        double delta_min = plan->boundary_delta_min > 0.0
            ? plan->boundary_delta_min
            : 0.1 * std::min({ctx->dx, ctx->dy, ctx->dz});

        if (!context_upload_boundary_correction(
                *ctx, tier, phi_floor, delta_min,
                plan->volume_fraction,
                plan->face_link_xp, plan->face_link_xm,
                plan->face_link_yp, plan->face_link_ym,
                plan->face_link_zp, plan->face_link_zm,
                plan->delta_xp, plan->delta_xm,
                plan->delta_yp, plan->delta_ym,
                plan->delta_zp, plan->delta_zm,
                ctx->cell_count))
        {
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
    }

    // Periodic boundary conditions (per-axis exchange wrapping)
    ctx->periodic_x = plan->periodic_x != 0;
    ctx->periodic_y = plan->periodic_y != 0;
    ctx->periodic_z = plan->periodic_z != 0;

    if (ctx->has_uniaxial_anisotropy) {
        if (plan->ku1_field != nullptr) {
            for (uint64_t idx = 0; idx < ctx->cell_count; ++idx) {
                if (!std::isfinite(plan->ku1_field[idx])) {
                    ctx->last_error = "single_grid_ku1_field_non_finite";
                    return reinterpret_cast<fullmag_fdm_backend *>(ctx);
                }
            }
        }
        if (plan->ku2_field != nullptr) {
            for (uint64_t idx = 0; idx < ctx->cell_count; ++idx) {
                if (!std::isfinite(plan->ku2_field[idx])) {
                    ctx->last_error = "single_grid_ku2_field_non_finite";
                    return reinterpret_cast<fullmag_fdm_backend *>(ctx);
                }
            }
        }
        if (!context_upload_anisotropy_fields(*ctx, plan->ku1_field, plan->ku2_field, ctx->cell_count)) {
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
    }

    if (ctx->has_cubic_anisotropy) {
        if (!context_upload_cubic_anisotropy_fields(*ctx, plan->kc1_field, plan->kc2_field, plan->kc3_field, ctx->cell_count)) {
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
    }

    // Precompute Oersted static field for I = 1 A
    if (ctx->has_oersted_cylinder) {
        if (!context_precompute_oersted_field(*ctx)) {
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
    } else if (has_oersted_field) {
        if (!context_upload_oersted_field(*ctx, plan->oersted_field_xyz, plan->oersted_field_len)) {
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
    }

    // Upload initial magnetization
    if (!context_upload_magnetization_f64(
            *ctx, plan->initial_magnetization_xyz,
            plan->initial_magnetization_len))
    {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    // The static observation itself must launch these operators inside the
    // receipt attempt. A setup cache hit would provide no execution evidence.
    if (!static_field_probe && !context_refresh_observables(*ctx)) {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }

    // Query device info
    context_query_device_info(*ctx);
    if (ctx->has_region_mask && !ctx->region_mask_host.empty()) {
        uint32_t max_region = 0;
        for (uint32_t region_id : ctx->region_mask_host) {
            if (region_id > max_region) {
                max_region = region_id;
            }
        }
        if (max_region > 0 &&
            !context_prepare_multilayer_scalar_workspace(*ctx, max_region)) {
            return reinterpret_cast<fullmag_fdm_backend *>(ctx);
        }
    }
    context_mark_gpu_workspace_setup_complete(*ctx);
    fullmag_fdm_commit_operator_residency(*ctx);

    return reinterpret_cast<fullmag_fdm_backend *>(ctx);
#else
    (void)plan;
    (void)reserve_rotated_dmi;
    (void)enable_async_preview_pool;
    (void)static_field_probe;
    return nullptr;
#endif
}

fullmag_fdm_backend *fullmag_fdm_backend_create(
    const fullmag_fdm_plan_desc *plan)
{
    auto *handle = fullmag_fdm_backend_create_impl(plan, false, ExchangeOperatorInput{}, true);
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx && ctx->last_error.empty()) {
        // A failed identity build leaves the diagnostic on the returned handle.
        context_build_workspace_dependency_identity_v1(*ctx, *plan);
    }
#endif
    return handle;
}

static int fullmag_fdm_backend_create_time_policy_v2_checked_impl(
    const fullmag_fdm_plan_desc_v2 *plan,
    fullmag_fdm_backend **out_handle,
    bool enable_async_preview_pool,
    bool static_field_probe = false,
    const fullmag_fdm_vdw_thermo_llb_desc_v1 *vdw_ext = nullptr)
{
    if (!out_handle) return FULLMAG_FDM_ERR_INVALID;
    *out_handle = nullptr;
    if (vdw_ext != nullptr) {
        if (vdw_ext->abi_version != FULLMAG_FDM_VDW_THERMO_LLB_ABI_V1 ||
            vdw_ext->struct_size != sizeof(*vdw_ext) ||
            vdw_ext->reserved0 != 0) {
            return FULLMAG_FDM_ERR_ABI;
        }
    }
    fullmag_fdm_plan_ingestion_v2 *raw_ingestion = nullptr;
    const int abi_status =
        fullmag_fdm_plan_ingestion_v2_create_checked(plan, &raw_ingestion);
    if (abi_status != FULLMAG_FDM_OK) return abi_status;
    std::unique_ptr<fullmag_fdm_plan_ingestion_v2> ingestion(raw_ingestion);
#if FULLMAG_HAS_CUDA
    plan = &plan_ingestion_descriptor(*ingestion);
    const bool vdw_ext_has_features = vdw_ext != nullptr && (
        vdw_ext->has_exchange_stiffness_perp != 0 ||
        vdw_ext->a_perp_field != nullptr ||
        vdw_ext->has_exchange_normal != 0 ||
        vdw_ext->exchange_normal_xyz_field != nullptr ||
        vdw_ext->allow_zero_ms != 0 ||
        vdw_ext->enable_llb != 0 ||
        vdw_ext->tc_field != nullptr ||
        vdw_ext->ms_field_override != nullptr);
    if (vdw_ext_has_features && plan->base.precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    const bool ext_allow_zero_ms = vdw_ext != nullptr && vdw_ext->allow_zero_ms != 0;
    const bool ext_has_vdw_exchange = vdw_ext != nullptr && (
        vdw_ext->has_exchange_stiffness_perp != 0 ||
        vdw_ext->a_perp_field != nullptr ||
        vdw_ext->has_exchange_normal != 0 ||
        vdw_ext->exchange_normal_xyz_field != nullptr);
    if (static_field_probe && plan->base.stats_mode != FULLMAG_FDM_STATS_FULL) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    ExchangeOperatorInput exchange_operator;
    if (plan->exchange_operator_mode == FULLMAG_FDM_EXCHANGE_OPERATOR_FACES) {
        exchange_operator.faces = true;
        exchange_operator.x_plus = plan->exchange_face_x_plus;
        exchange_operator.y_plus = plan->exchange_face_y_plus;
        exchange_operator.z_plus = plan->exchange_face_z_plus;
        exchange_operator.len = plan->exchange_face_len;
    }
    exchange_operator.rotated_dmi_active =
        plan->has_rotated_interfacial_dmi != 0 && plan->dmi_D_rotated_interfacial != 0.0;
    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_impl(
        &plan->base,
        plan->has_rotated_interfacial_dmi != 0,
        exchange_operator,
        enable_async_preview_pool,
        static_field_probe,
        ext_allow_zero_ms,
        ext_has_vdw_exchange);
    if (!handle) return FULLMAG_FDM_ERR_CUDA;
    *out_handle = handle;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->last_error.empty()) return FULLMAG_FDM_OK;

    if (vdw_ext != nullptr && vdw_ext_has_features) {
        if (!context_upload_single_grid_vdw_thermo_llb_v1(*ctx, *vdw_ext)) {
            return FULLMAG_FDM_OK;
        }
        context_invalidate_observables(*ctx);
        if (!static_field_probe && !context_refresh_observables(*ctx)) {
            return FULLMAG_FDM_OK;
        }
        fullmag_fdm_commit_operator_residency(*ctx);
    }

    ctx->has_rotated_interfacial_dmi = plan->has_rotated_interfacial_dmi != 0;
    ctx->D_rotated_interfacial = plan->dmi_D_rotated_interfacial;
    if (ctx->has_rotated_interfacial_dmi) {
        if (!context_ensure_rotated_dmi_workspace(*ctx)) {
            return FULLMAG_FDM_OK;
        }
        // The legacy constructor has already populated the observable cache
        // from the base descriptor, which cannot carry rDMI. Invalidate that
        // snapshot before recomputing with the v2 extension enabled.
        context_invalidate_observables(*ctx);
        if (!static_field_probe && !context_refresh_observables(*ctx)) {
            return FULLMAG_FDM_OK;
        }
        fullmag_fdm_commit_operator_residency(*ctx);
    }
    // Hash only the final state, including the v2 material extensions.
    if (!context_build_workspace_dependency_identity_v1(*ctx, plan->base)) {
        return FULLMAG_FDM_OK;
    }

    const auto &policy = plan->time_policy;
    ctx->adaptive_enabled = !static_field_probe && policy.adaptive_enabled != 0;
    if (!ctx->adaptive_enabled) {
        ctx->fsal_valid = false;
        return FULLMAG_FDM_OK;
    }
    const bool compatible_integrator =
        plan->base.integrator == FULLMAG_FDM_INTEGRATOR_RK23 ||
        plan->base.integrator == FULLMAG_FDM_INTEGRATOR_DP45;
    const bool valid_mode =
        policy.adaptive_tolerance_mode == FULLMAG_FDM_ADAPTIVE_MAX_ERROR ||
        policy.adaptive_tolerance_mode == FULLMAG_FDM_ADAPTIVE_ADVANCED;
    const bool valid_tolerances =
        std::isfinite(policy.adaptive_atol) && policy.adaptive_atol >= 0.0 &&
        std::isfinite(policy.adaptive_rtol) && policy.adaptive_rtol >= 0.0 &&
        (policy.adaptive_atol > 0.0 || policy.adaptive_rtol > 0.0);
    const bool compatible_tolerance_mode =
        (policy.adaptive_tolerance_mode == FULLMAG_FDM_ADAPTIVE_MAX_ERROR &&
         policy.adaptive_atol > 0.0 && policy.adaptive_rtol == 0.0) ||
        (policy.adaptive_tolerance_mode == FULLMAG_FDM_ADAPTIVE_ADVANCED &&
         (policy.adaptive_atol > 0.0 || policy.adaptive_rtol > 0.0));
    const bool valid_bounds =
        std::isfinite(policy.adaptive_dt_min) && policy.adaptive_dt_min > 0.0 &&
        std::isfinite(policy.adaptive_dt_max) &&
        policy.adaptive_dt_max >= policy.adaptive_dt_min;
    const bool valid_controller =
        std::isfinite(policy.adaptive_safety) && policy.adaptive_safety > 0.0 &&
        policy.adaptive_safety <= 1.0 &&
        std::isfinite(policy.adaptive_growth_limit) && policy.adaptive_growth_limit > 1.0 &&
        std::isfinite(policy.adaptive_shrink_limit) && policy.adaptive_shrink_limit > 0.0 &&
        policy.adaptive_shrink_limit < 1.0;
    const bool valid_guards =
        (policy.has_adaptive_max_spin_rotation == 0 ||
         (policy.has_adaptive_max_spin_rotation == 1 &&
          std::isfinite(policy.adaptive_max_spin_rotation) &&
          policy.adaptive_max_spin_rotation > 0.0)) &&
        (policy.has_adaptive_norm_tolerance == 0 ||
         (policy.has_adaptive_norm_tolerance == 1 &&
          std::isfinite(policy.adaptive_norm_tolerance) &&
          policy.adaptive_norm_tolerance > 0.0));
    if (!compatible_integrator || !valid_mode || !valid_tolerances ||
        !compatible_tolerance_mode || !valid_bounds || !valid_controller ||
        !valid_guards)
    {
        ctx->last_error = "invalid complete adaptive timestep policy in fullmag_fdm_plan_desc_v2";
        return FULLMAG_FDM_OK;
    }

    ctx->adaptive_tolerance_mode = policy.adaptive_tolerance_mode;
    ctx->adaptive_atol = policy.adaptive_atol;
    ctx->adaptive_rtol = policy.adaptive_rtol;
    ctx->adaptive_dt_min = policy.adaptive_dt_min;
    ctx->adaptive_dt_max = policy.adaptive_dt_max;
    ctx->adaptive_safety = policy.adaptive_safety;
    ctx->adaptive_growth_limit = policy.adaptive_growth_limit;
    ctx->adaptive_shrink_limit = policy.adaptive_shrink_limit;
    ctx->adaptive_canonical_controller = true;
    ctx->adaptive_has_previous_error = false;
    ctx->adaptive_previous_error = 0.0;
    ctx->adaptive_rejected_attempts = 0;
    ctx->has_adaptive_max_spin_rotation = policy.has_adaptive_max_spin_rotation != 0;
    ctx->adaptive_max_spin_rotation = policy.adaptive_max_spin_rotation;
    ctx->has_adaptive_norm_tolerance = policy.has_adaptive_norm_tolerance != 0;
    ctx->adaptive_norm_tolerance = policy.adaptive_norm_tolerance;
    return FULLMAG_FDM_OK;
#else
    (void)plan;
    (void)enable_async_preview_pool;
    (void)static_field_probe;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_create_time_policy_v2_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    fullmag_fdm_backend **out_handle)
{
    return fullmag_fdm_backend_create_time_policy_v2_checked_impl(plan, out_handle, true);
}

int fullmag_fdm_backend_create_time_policy_v2_without_async_preview_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    fullmag_fdm_backend **out_handle)
{
    return fullmag_fdm_backend_create_time_policy_v2_checked_impl(plan, out_handle, false);
}

int fullmag_fdm_backend_create_v3_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    const fullmag_fdm_vdw_thermo_llb_desc_v1 *vdw_ext,
    fullmag_fdm_backend **out_handle)
{
    return fullmag_fdm_backend_create_time_policy_v2_checked_impl(
        plan, out_handle, true, false, vdw_ext);
}

int fullmag_fdm_backend_create_v3_without_async_preview_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    const fullmag_fdm_vdw_thermo_llb_desc_v1 *vdw_ext,
    fullmag_fdm_backend **out_handle)
{
    return fullmag_fdm_backend_create_time_policy_v2_checked_impl(
        plan, out_handle, false, false, vdw_ext);
}

int fullmag_fdm_backend_create_static_probe_v1_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    fullmag_fdm_backend **out_handle)
{
    return fullmag_fdm_backend_create_time_policy_v2_checked_impl(
        plan, out_handle, /*enable_async_preview_pool=*/false, /*static_field_probe=*/true);
}

fullmag_fdm_backend *fullmag_fdm_backend_create_time_policy_v2(
    const fullmag_fdm_plan_desc_v2 *plan)
{
    fullmag_fdm_backend *handle = nullptr;
    (void)fullmag_fdm_backend_create_time_policy_v2_checked(plan, &handle);
    return handle;
}

fullmag_fdm_backend *fullmag_fdm_backend_create_v2(
    const fullmag_fdm_multilayer_plan_desc_v2 *plan)
{
#if FULLMAG_HAS_CUDA
    if (!plan) return nullptr;

    auto *ctx = new (std::nothrow) Context();
    if (!ctx) return nullptr;
    if (!select_cuda_device_if_requested(*ctx) || !apply_cuda_wait_mode_if_requested(*ctx)) {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    int device_ordinal = -1;
    if (cudaGetDevice(&device_ordinal) != cudaSuccess) {
        ctx->last_error = "failed to capture selected CUDA device for execution receipt";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    fullmag_fdm_set_device_ordinal(*ctx->execution_receipt, device_ordinal);

    if (plan->kind == FULLMAG_FDM_PLAN_UNIFORM_GRID) {
        ctx->last_error =
            "v2 uniform-grid execution is not implemented; use fullmag_fdm_backend_create";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (plan->kind != FULLMAG_FDM_PLAN_MULTILAYER_CONV) {
        ctx->last_error = "unknown FDM plan kind in v2 plan";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }

    std::string validation_error;
    if (!validate_multilayer_plan_v2(*plan, validation_error)) {
        ctx->last_error = validation_error;
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }

    ctx->precision = plan->precision;
    ctx->integrator = plan->integrator;
    if (plan->stats_mode == FULLMAG_FDM_STATS_REQUESTED) {
        ctx->last_error =
            "requested stats mode is unsupported for v2 multilayer handles";
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    ctx->stats_mode = plan->stats_mode == FULLMAG_FDM_STATS_NONE
        ? FULLMAG_FDM_STATS_NONE
        : plan->stats_mode == FULLMAG_FDM_STATS_CONTROL
            ? FULLMAG_FDM_STATS_CONTROL
            : FULLMAG_FDM_STATS_FULL;
    ctx->stats_stride = plan->stats_stride == 0 ? 1 : plan->stats_stride;
    ctx->disable_precession = plan->disable_precession != 0;
    ctx->enable_exchange = plan->enable_exchange != 0;
    ctx->enable_demag = plan->enable_demag != 0;
    ctx->has_external_field = plan->has_external_field != 0;
    ctx->external_field[0] = plan->external_field_am[0];
    ctx->external_field[1] = plan->external_field_am[1];
    ctx->external_field[2] = plan->external_field_am[2];
    ctx->has_interfacial_dmi = plan->has_interfacial_dmi != 0;
    ctx->D_interfacial = plan->dmi_D_interfacial;
    ctx->has_bulk_dmi = plan->has_bulk_dmi != 0;
    ctx->D_bulk = plan->dmi_D_bulk;
    if (!context_preflight_multilayer_workspace_v2(*ctx, *plan)) {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (!context_upload_multilayer_plan_v2(*ctx, *plan)) {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (!context_create_compute_stream(*ctx)) {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (!context_prepare_multilayer_fft_workspace_v2(*ctx)) {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }
    if (!context_prepare_multilayer_scalar_workspace(
            *ctx, static_cast<uint32_t>(ctx->multilayer_layers.size()))) {
        return reinterpret_cast<fullmag_fdm_backend *>(ctx);
    }

    ctx->last_error =
        "uploaded " + std::to_string(ctx->multilayer_layers.size())
        + " layers and " + std::to_string(ctx->multilayer_kernels.size())
        + " tensor kernels; prepared all FFT workspaces; native Heun/RK4/fixed-step RK23 timestep with optional demag and layer-local exchange is available for v2 multilayer handles";
    context_mark_gpu_workspace_setup_complete(*ctx);
    fullmag_fdm_commit_operator_residency(*ctx);
    return reinterpret_cast<fullmag_fdm_backend *>(ctx);
#else
    (void)plan;
    return nullptr;
#endif
}

int fullmag_fdm_backend_set_multilayer_layer_volume_transfer_v1(
    fullmag_fdm_backend *handle,
    uint32_t layer_index,
    const uint64_t *push_offsets,
    const uint64_t *push_indices,
    const double *push_weights,
    uint64_t push_cell_count,
    uint64_t push_entry_count,
    const uint64_t *pull_offsets,
    const uint64_t *pull_indices,
    const double *pull_weights,
    uint64_t pull_cell_count,
    uint64_t pull_entry_count)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto &ctx = *reinterpret_cast<Context *>(handle);
    if (!context_set_multilayer_layer_volume_transfer_v1(
            ctx,
            layer_index,
            push_offsets,
            push_indices,
            push_weights,
            push_cell_count,
            push_entry_count,
            pull_offsets,
            pull_indices,
            pull_weights,
            pull_cell_count,
            pull_entry_count))
    {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)layer_index; (void)push_offsets; (void)push_indices; (void)push_weights;
    (void)push_cell_count; (void)push_entry_count; (void)pull_offsets; (void)pull_indices;
    (void)pull_weights; (void)pull_cell_count; (void)pull_entry_count;
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_backend_set_multilayer_xy_periodic_v1(
    fullmag_fdm_backend *handle)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto &ctx = *reinterpret_cast<Context *>(handle);
    if (!ctx.has_multilayer_plan_v2 || !ctx.gpu_workspace_setup_complete ||
        ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE || !ctx.enable_demag ||
        ctx.multilayer_layers.empty() || ctx.multilayer_kernels.empty()) {
        ctx.last_error =
            "multilayer_xy_periodic_v1_requires_prepared_fp64_v2_demag_plan";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx.multilayer_xy_periodic || ctx.gpu_workspace_step_active ||
        ctx.step_count != 0 || ctx.multilayer_bb_partials != nullptr ||
        ctx.multilayer_demag_stage_counters.refresh_count != 0) {
        ctx.last_error =
            "multilayer_xy_periodic_v1_must_be_set_once_before_first_evaluation";
        return FULLMAG_FDM_ERR_INVALID;
    }

    const auto &common = ctx.multilayer_layers.front().convolution_grid;
    for (const auto &layer : ctx.multilayer_layers) {
        const bool aligned =
            layer.transfer_kind == FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED ||
            (layer.transfer_kind == FULLMAG_FDM_TRANSFER_IDENTITY &&
             same_multilayer_grid(layer.native_grid, common));
        if (!aligned || !same_multilayer_grid(layer.convolution_grid, common)) {
            ctx.last_error =
                "multilayer_xy_periodic_v1_requires_aligned_layers_on_one_common_grid";
            return FULLMAG_FDM_ERR_INVALID;
        }
    }

    if (common.nz > std::numeric_limits<uint32_t>::max() / 2u) {
        ctx.last_error = "multilayer_xy_periodic_v1_open_z_padding_overflows";
        return FULLMAG_FDM_ERR_INVALID;
    }
    for (const auto &kernel : ctx.multilayer_kernels) {
        const bool z_valid = (common.nz == 1u)
            ? (kernel.fft_grid.nz == 1u || kernel.fft_grid.nz == 2u)
            : (kernel.fft_grid.nz >= common.nz * 2u);
        if (kernel.fft_grid.nx != common.nx ||
            kernel.fft_grid.ny != common.ny ||
            !z_valid ||
            kernel.fft_grid.dx != common.dx ||
            kernel.fft_grid.dy != common.dy ||
            kernel.fft_grid.dz != common.dz) {
            ctx.last_error =
                "multilayer_xy_periodic_v1_requires_unpadded_xy_and_doubled_z_fft";
            return FULLMAG_FDM_ERR_INVALID;
        }
    }

    // Tensor spectra and FFT workspaces are already staged. Only the local
    // stencils change, on axes whose opposite edges meet across the period.
    for (auto &layer : ctx.multilayer_layers) {
        layer.periodic_x = layer.native_grid.nx == common.nx;
        layer.periodic_y = layer.native_grid.ny == common.ny;
    }
    ctx.multilayer_xy_periodic = true;
    context_invalidate_observables(ctx);
    ctx.last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

static int set_mtj_interfaces(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_iec_desc_v1 *iecs,
    uint32_t iec_count,
    const fullmag_fdm_mtj_eb_desc_v1 *ebs,
    uint32_t eb_count,
    const fullmag_fdm_mtj_ipma_desc_v1 *ipmas,
    uint32_t ipma_count,
    const double *iec_j1_j_per_m2,
    const double *iec_j2_j_per_m2)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->has_multilayer_plan_v2 || !ctx->gpu_workspace_setup_complete) {
        ctx->last_error =
            "multilayer_mtj_v1_requires_prepared_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->has_multilayer_mtj || ctx->accepted_step_pending ||
        ctx->step_count != 0 || ctx->current_time != 0.0 ||
        ctx->multilayer_bb_partials != nullptr) {
        ctx->last_error =
            "multilayer_mtj_v1_must_be_set_once_before_first_evaluation";
        return FULLMAG_FDM_ERR_INVALID;
    }

    bool abi_error = false;
    if (!context_configure_multilayer_mtj_v1(
            *ctx, iecs, iec_count, ebs, eb_count, ipmas, ipma_count, abi_error,
            iec_j1_j_per_m2, iec_j2_j_per_m2)) {
        return abi_error ? FULLMAG_FDM_ERR_ABI : FULLMAG_FDM_ERR_INVALID;
    }
    context_invalidate_observables(*ctx);
    fullmag_fdm_commit_operator_residency(*ctx);
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)iecs;
    (void)iec_count;
    (void)ebs;
    (void)eb_count;
    (void)ipmas;
    (void)ipma_count;
    (void)iec_j1_j_per_m2;
    (void)iec_j2_j_per_m2;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_multilayer_mtj_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_iec_desc_v1 *iecs,
    uint32_t iec_count,
    const fullmag_fdm_mtj_eb_desc_v1 *ebs,
    uint32_t eb_count,
    const fullmag_fdm_mtj_ipma_desc_v1 *ipmas,
    uint32_t ipma_count)
{
    return set_mtj_interfaces(handle, iecs, iec_count, ebs, eb_count, ipmas, ipma_count,
                              nullptr, nullptr);
}

int fullmag_fdm_backend_set_multilayer_mtj_v2(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_iec_desc_v1 *iecs,
    uint32_t iec_count,
    const fullmag_fdm_mtj_eb_desc_v1 *ebs,
    uint32_t eb_count,
    const fullmag_fdm_mtj_ipma_desc_v1 *ipmas,
    uint32_t ipma_count,
    uint64_t iec_pair_count,
    const double *iec_j1_j_per_m2,
    const double *iec_j2_j_per_m2)
{
    if (!iecs || !iec_j1_j_per_m2 || !iec_j2_j_per_m2 || !iec_pair_count) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    uint64_t expected = 0;
    for (uint32_t i = 0; i < iec_count; ++i) {
        expected += iecs[i].base.pair_count;
    }
    if (expected != iec_pair_count) return FULLMAG_FDM_ERR_INVALID;
    for (uint64_t p = 0; p < expected; ++p) {
        if (!std::isfinite(iec_j1_j_per_m2[p]) || !std::isfinite(iec_j2_j_per_m2[p])) {
            return FULLMAG_FDM_ERR_INVALID;
        }
    }
    return set_mtj_interfaces(handle, iecs, iec_count, ebs, eb_count, ipmas, ipma_count,
                              iec_j1_j_per_m2, iec_j2_j_per_m2);
}

int fullmag_fdm_backend_set_multilayer_mtj_transport_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_transport_stack_desc_v1 *desc)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->has_multilayer_plan_v2 || !ctx->gpu_workspace_setup_complete) {
        ctx->last_error = "mtj_transport_v1_requires_prepared_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->step_count != 0 || ctx->current_time != 0.0) {
        ctx->last_error = "mtj_transport_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->tier2_transport != nullptr) {
        ctx->last_error = "cannot combine M1.2 mtj_transport with Tier-2 spin transport";
        return FULLMAG_FDM_ERR_INVALID;
    }
    bool abi_error = false;
    if (!context_configure_multilayer_mtj_transport_v1(*ctx, desc, abi_error)) {
        return abi_error ? FULLMAG_FDM_ERR_ABI : FULLMAG_FDM_ERR_INVALID;
    }
    fullmag_fdm_commit_operator_residency(*ctx);
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)desc;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_multilayer_tier2_transport_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_tier2_transport_desc_v1 *desc)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->has_multilayer_plan_v2 || !ctx->gpu_workspace_setup_complete) {
        ctx->last_error = "tier2_transport_v1_requires_prepared_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->step_count != 0 || ctx->current_time != 0.0) {
        ctx->last_error = "tier2_transport_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->mtj_transport != nullptr) {
        ctx->last_error = "cannot combine Tier-2 spin transport with M1.2 mtj_transport";
        return FULLMAG_FDM_ERR_INVALID;
    }
    bool abi_error = false;
    if (!context_configure_multilayer_tier2_transport_v1(*ctx, desc, abi_error)) {
        return abi_error ? FULLMAG_FDM_ERR_ABI : FULLMAG_FDM_ERR_INVALID;
    }
    fullmag_fdm_commit_operator_residency(*ctx);
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)desc;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_evaluate_multilayer_tier2_transport_v1(
    fullmag_fdm_backend *handle,
    double evaluation_time_s,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_mu_s_xyz,
    uint64_t mu_s_len,
    double *out_torque_g_xyz,
    uint64_t torque_len,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->accepted_step_pending) {
        ctx->last_error = "evaluate_multilayer_tier2_transport_v1 requires idle handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    bool abi_error = false;
    if (!context_evaluate_multilayer_tier2_transport_v1(
            *ctx, evaluation_time_s,
            out_potential_v, potential_len,
            out_mu_s_xyz, mu_s_len,
            out_torque_g_xyz, torque_len,
            out_iface_obs, iface_obs_len,
            out_telemetry, abi_error)) {
        return abi_error ? FULLMAG_FDM_ERR_ABI : FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)evaluation_time_s;
    (void)out_potential_v; (void)potential_len;
    (void)out_mu_s_xyz; (void)mu_s_len;
    (void)out_torque_g_xyz; (void)torque_len;
    (void)out_iface_obs; (void)iface_obs_len;
    (void)out_telemetry;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_multilayer_tier2_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->accepted_step_pending) {
        ctx->last_error = "get_multilayer_tier2_telemetry_v1 requires idle handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    bool abi_error = false;
    if (!context_get_multilayer_tier2_telemetry_v1(
            *ctx, out_iface_obs, iface_obs_len, out_telemetry, abi_error)) {
        return abi_error ? FULLMAG_FDM_ERR_ABI : FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)out_iface_obs; (void)iface_obs_len; (void)out_telemetry;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_multilayer_mtj_circuit_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_circuit_attach_desc_v1 *desc)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->has_multilayer_plan_v2 || !ctx->gpu_workspace_setup_complete) {
        ctx->last_error = "mtj_circuit_v1_requires_prepared_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->step_count != 0 || ctx->current_time != 0.0) {
        ctx->last_error = "mtj_circuit_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    bool abi_error = false;
    if (!context_configure_multilayer_mtj_circuit_v1(*ctx, desc, abi_error)) {
        return abi_error ? FULLMAG_FDM_ERR_ABI : FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)desc;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_reconfigure_multilayer_mtj_circuit_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_circuit_attach_desc_v1 *desc,
    const double *external_field_am_opt,
    int reset_lockin,
    int reset_reactive_state)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "reconfigure_multilayer_mtj_circuit_v1")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    bool abi_error = false;
    if (!context_reconfigure_multilayer_mtj_circuit_v1(
            *ctx, desc, external_field_am_opt,
            reset_lockin != 0, reset_reactive_state != 0, abi_error)) {
        return abi_error ? FULLMAG_FDM_ERR_ABI : FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)desc;
    (void)external_field_am_opt;
    (void)reset_lockin;
    (void)reset_reactive_state;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_multilayer_mtj_electrical_v1(
    fullmag_fdm_backend *handle,
    fullmag_mtj_circuit_stage_state_v1 *out_stage_state,
    fullmag_mtj_electrical_observables_v1 *out_observables,
    fullmag_fdm_mtj_breakdown_info_v1 *out_breakdown)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    bool abi_error = false;
    if (!context_get_multilayer_mtj_electrical_v1(
            *ctx, out_stage_state, out_observables, out_breakdown, abi_error)) {
        return abi_error ? FULLMAG_FDM_ERR_ABI : FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)out_stage_state;
    (void)out_observables;
    (void)out_breakdown;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_multilayer_mtj_circuit_state_v1(
    fullmag_fdm_backend *handle,
    const fullmag_mtj_circuit_stage_state_v1 *state)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "set_multilayer_mtj_circuit_state_v1")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    bool abi_error = false;
    if (!context_set_multilayer_mtj_circuit_state_v1(*ctx, state, abi_error)) {
        return abi_error ? FULLMAG_FDM_ERR_ABI : FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)state;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_copy_layer_h_oersted_f64(
    fullmag_fdm_backend *handle,
    uint32_t layer_index,
    double *out_xyz,
    uint64_t out_len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_xyz) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_download_layer_field_f64(
               *ctx, layer_index, FULLMAG_FDM_OBSERVABLE_H_OE, out_xyz, out_len)
        ? FULLMAG_FDM_OK
        : FULLMAG_FDM_ERR_INVALID;
#else
    (void)handle;
    (void)layer_index;
    (void)out_xyz;
    (void)out_len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_configure_mtj_observables_v1(
    fullmag_fdm_backend *handle,
    const fullmag_mtj_vortex_tracker_config_v1 *config)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    const bool single_grid_vortex_only =
        !ctx->has_multilayer_plan_v2 && config != nullptr &&
        config->enabled != 0u && config->target_layer_index == 0u && ctx->cell_count > 0u;
    if ((!ctx->has_multilayer_plan_v2 && !single_grid_vortex_only) ||
        !ctx->gpu_workspace_setup_complete) {
        ctx->last_error = "mtj_observables_v1_requires_prepared_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->step_count != 0 || ctx->current_time != 0.0) {
        ctx->last_error = "mtj_observables_v1_must_be_configured_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    bool abi_error = false;
    if (!context_configure_multilayer_mtj_observables_v1(*ctx, config, abi_error)) {
        return abi_error ? FULLMAG_FDM_ERR_ABI : FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)config;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_snapshot_mtj_observables_v1(
    fullmag_fdm_backend *handle,
    fullmag_mtj_electrical_observables_v1 *out_electrical,
    fullmag_vortex_core_state_v1 *out_vortex)
{
#if FULLMAG_HAS_CUDA
    if (!handle || (!out_electrical && !out_vortex)) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if ((!ctx->has_multilayer_plan_v2 && out_electrical != nullptr) ||
        ctx->accepted_step_pending) {
        ctx->last_error = "mtj_observables_v1_snapshot_requires_idle_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->mtj_observables == nullptr) {
        ctx->last_error = "mtj_observables_v1_not_configured";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (out_vortex != nullptr && !context_mtj_observables_vortex_enabled(*ctx)) {
        ctx->last_error = "mtj_observables_v1_vortex_tracking_not_enabled";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (out_electrical != nullptr && !context_mtj_observable_view(*ctx).valid) {
        ctx->last_error = "mtj_observables_v1_electrical_requires_configured_transport_and_circuit";
        return FULLMAG_FDM_ERR_INVALID;
    }

    ReceiptSnapshotPhaseGuard snapshot_phase(*ctx);
    if (out_vortex != nullptr) {
        if (ctx->has_multilayer_plan_v2) {
            if (!context_endpoint_fields_are_fresh(
                    *ctx, OBSERVABLE_ENDPOINT_H_DEMAG | OBSERVABLE_ENDPOINT_H_EX) &&
                !refresh_multilayer_transaction_observables(*ctx, false)) {
                return FULLMAG_FDM_ERR_CUDA;
            }
        } else {
            const uint64_t required_mask =
                OBSERVABLE_ENDPOINT_H_DEMAG |
                OBSERVABLE_ENDPOINT_H_EX |
                (ctx->has_rotated_interfacial_dmi ? OBSERVABLE_ENDPOINT_H_EFF : 0ULL);
            if (!context_endpoint_fields_are_fresh(*ctx, required_mask) &&
                !context_ensure_observable_fields(*ctx, required_mask)) {
                return FULLMAG_FDM_ERR_CUDA;
            }
        }
    }
    if (out_electrical != nullptr &&
        ctx->mtj_circuit != nullptr &&
        !context_mtj_circuit_is_initialized(*ctx)) {
        if (!launch_multilayer_mtj_stage_eval_fp64(*ctx, ctx->current_time, 0.0, 0)) {
            return FULLMAG_FDM_ERR_CUDA;
        }
    }
    if (!context_snapshot_multilayer_mtj_observables_v1(*ctx, out_electrical, out_vortex)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    snapshot_phase.commit();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)out_electrical;
    (void)out_vortex;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_rotated_interfacial_dmi_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_rotated_interfacial_dmi_desc_v1 *descriptor)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !descriptor) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (descriptor->abi_version != FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_ABI_V1 ||
        descriptor->struct_size != sizeof(*descriptor) ||
        descriptor->reserved0 != 0 ||
        (descriptor->has_rotated_interfacial_dmi != 0 &&
         descriptor->has_rotated_interfacial_dmi != 1) ||
        !std::isfinite(descriptor->dmi_D_rotated_interfacial))
    {
        ctx->last_error = "rotated_interfacial_dmi_v1_abi_mismatch";
        return FULLMAG_FDM_ERR_ABI;
    }
    if (!ctx->has_multilayer_plan_v2) {
        ctx->last_error =
            "rotated_interfacial_dmi_v1_requires_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->step_count != 0 ||
        ctx->current_time != 0.0) {
        ctx->last_error =
            "rotated_interfacial_dmi_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (descriptor->has_rotated_interfacial_dmi != 0 &&
        (ctx->has_interfacial_dmi || ctx->has_bulk_dmi))
    {
        ctx->last_error =
            "rotated_interfacial_dmi_v1_conflicts_with_conventional_dmi";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (descriptor->has_rotated_interfacial_dmi != 0 &&
        descriptor->dmi_D_rotated_interfacial != 0.0 &&
        !ctx->enable_exchange)
    {
        ctx->last_error =
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition";
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::vector<RotatedDmiMutationSnapshot::LayerState> candidate_layers;
    try {
        candidate_layers.assign(
            ctx->multilayer_layers.size(),
            RotatedDmiMutationSnapshot::LayerState{
                descriptor->has_rotated_interfacial_dmi != 0,
                descriptor->has_rotated_interfacial_dmi != 0
                    ? descriptor->dmi_D_rotated_interfacial
                    : 0.0});
    } catch (const std::exception &exception) {
        ctx->last_error = "rotated DMI candidate state allocation failed: "
            + std::string(exception.what());
        return FULLMAG_FDM_ERR_INTERNAL;
    } catch (...) {
        ctx->last_error = "rotated DMI candidate state allocation failed";
        return FULLMAG_FDM_ERR_INTERNAL;
    }
    if (descriptor->has_rotated_interfacial_dmi != 0 &&
        descriptor->dmi_D_rotated_interfacial != 0.0) {
        std::string boundary_error;
        if (!validate_rotated_dmi_multilayer_boundary_exchange_stiffness(
                *ctx, candidate_layers, boundary_error)) {
            ctx->last_error = boundary_error;
            return FULLMAG_FDM_ERR_INVALID;
        }
    }

    RotatedDmiMutationSnapshot snapshot{};
    std::string snapshot_error;
    if (!capture_rotated_dmi_mutation_snapshot(
            *ctx, snapshot, snapshot_error)) {
        ctx->last_error = snapshot_error;
        return FULLMAG_FDM_ERR_INTERNAL;
    }
    const bool inject_refresh_failure = consume_rotated_dmi_refresh_failure_injection(*ctx);
    ctx->has_rotated_interfacial_dmi =
        descriptor->has_rotated_interfacial_dmi != 0;
    ctx->D_rotated_interfacial = descriptor->dmi_D_rotated_interfacial;
    for (std::size_t index = 0; index < ctx->multilayer_layers.size(); ++index) {
        ctx->multilayer_layers[index].has_rotated_interfacial_dmi =
            candidate_layers[index].has_rotated_interfacial_dmi;
        ctx->multilayer_layers[index].D_rotated_interfacial =
            candidate_layers[index].D_rotated_interfacial;
    }
    if (ctx->has_rotated_interfacial_dmi &&
        !context_ensure_rotated_dmi_workspace(*ctx)) {
        const std::string primary_error = ctx->last_error;
        (void)rollback_rotated_dmi_mutation(*ctx, snapshot, primary_error);
        return FULLMAG_FDM_ERR_CUDA;
    }
    context_invalidate_observables(*ctx);
    bool refreshed = refresh_multilayer_transaction_observables(*ctx, true);
    if (refreshed && inject_refresh_failure) {
        ctx->last_error = "injected rotated DMI observable refresh failure";
        refreshed = false;
    }
    if (!refreshed) {
        const std::string primary_error = ctx->last_error;
        if (!rollback_rotated_dmi_mutation(*ctx, snapshot, primary_error)) {
            ctx->last_error += "; rollback observable refresh failed; cache invalidated";
        }
        return FULLMAG_FDM_ERR_CUDA;
    }
    // The setter is a pre-step configuration boundary.  Keep the receipt's
    // DMI requirement synchronized with the post-mutation Hamiltonian rather
    // than retaining a stale bit from an earlier enable operation.
    const bool dmi_required = ctx->has_interfacial_dmi ||
        ctx->has_rotated_interfacial_dmi || ctx->has_bulk_dmi;
    fullmag_fdm_set_operator_device_requirement(
        *ctx->execution_receipt, FULLMAG_FDM_OPERATOR_DMI, dmi_required);
    fullmag_fdm_commit_operator_residency(*ctx);
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)descriptor;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_rotated_interfacial_dmi_layers_desc_v1 *descriptor)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !descriptor) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (descriptor->abi_version !=
            FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_LAYERS_ABI_V1 ||
        descriptor->struct_size != sizeof(*descriptor) ||
        descriptor->reserved0 != 0 ||
        (descriptor->entry_count != 0 && descriptor->layers == nullptr)) {
        ctx->last_error = "rotated_interfacial_dmi_layers_v1_abi_mismatch";
        return FULLMAG_FDM_ERR_ABI;
    }
    if (!ctx->has_multilayer_plan_v2) {
        ctx->last_error =
            "rotated_interfacial_dmi_layers_v1_requires_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->step_count != 0 ||
        ctx->current_time != 0.0) {
        ctx->last_error =
            "rotated_interfacial_dmi_layers_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (descriptor->entry_count > ctx->multilayer_layers.size()) {
        ctx->last_error =
            "rotated_interfacial_dmi_layers_v1_entry_count_exceeds_layer_count";
        return FULLMAG_FDM_ERR_INVALID;
    }

    std::vector<RotatedDmiMutationSnapshot::LayerState> candidate_layers;
    std::vector<uint8_t> seen;
    try {
        candidate_layers.reserve(ctx->multilayer_layers.size());
        for (const auto &layer : ctx->multilayer_layers) {
            candidate_layers.push_back({
                layer.has_rotated_interfacial_dmi,
                layer.D_rotated_interfacial});
        }
        seen.assign(ctx->multilayer_layers.size(), 0);
    } catch (const std::exception &exception) {
        ctx->last_error = "rotated DMI candidate state allocation failed: "
            + std::string(exception.what());
        return FULLMAG_FDM_ERR_INTERNAL;
    } catch (...) {
        ctx->last_error = "rotated DMI candidate state allocation failed";
        return FULLMAG_FDM_ERR_INTERNAL;
    }

    for (uint32_t entry_index = 0;
         entry_index < descriptor->entry_count;
         ++entry_index) {
        const auto &entry = descriptor->layers[entry_index];
        if (entry.reserved0 != 0 ||
            (entry.has_rotated_interfacial_dmi != 0 &&
             entry.has_rotated_interfacial_dmi != 1) ||
            !std::isfinite(entry.dmi_D_rotated_interfacial) ||
            (entry.has_rotated_interfacial_dmi == 0 &&
             entry.dmi_D_rotated_interfacial != 0.0)) {
            ctx->last_error =
                "rotated_interfacial_dmi_layers_v1_entry_is_malformed";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (entry.layer_index >= ctx->multilayer_layers.size()) {
            ctx->last_error =
                "rotated_interfacial_dmi_layers_v1_unknown_layer_index";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (seen[entry.layer_index] != 0) {
            ctx->last_error =
                "rotated_interfacial_dmi_layers_v1_duplicate_layer_index";
            return FULLMAG_FDM_ERR_INVALID;
        }
        seen[entry.layer_index] = 1;
        const bool active = entry.has_rotated_interfacial_dmi != 0 &&
            entry.dmi_D_rotated_interfacial != 0.0;
        candidate_layers[entry.layer_index] = {
            active, active ? entry.dmi_D_rotated_interfacial : 0.0};
    }

    const bool candidate_has_rotated_dmi = std::any_of(
        candidate_layers.begin(), candidate_layers.end(),
        [](const auto &layer) {
            return layer.has_rotated_interfacial_dmi &&
                layer.D_rotated_interfacial != 0.0;
        });
    if (candidate_has_rotated_dmi &&
        (ctx->has_interfacial_dmi || ctx->has_bulk_dmi)) {
        ctx->last_error =
            "rotated_interfacial_dmi_layers_v1_conflicts_with_conventional_dmi";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (candidate_has_rotated_dmi && !ctx->enable_exchange) {
        ctx->last_error =
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (candidate_has_rotated_dmi) {
        std::string boundary_error;
        if (!validate_rotated_dmi_multilayer_boundary_exchange_stiffness(
                *ctx, candidate_layers, boundary_error)) {
            ctx->last_error = boundary_error;
            return FULLMAG_FDM_ERR_INVALID;
        }
    }

    RotatedDmiMutationSnapshot snapshot{};
    std::string snapshot_error;
    if (!capture_rotated_dmi_mutation_snapshot(
            *ctx, snapshot, snapshot_error)) {
        ctx->last_error = snapshot_error;
        return FULLMAG_FDM_ERR_INTERNAL;
    }
    const bool inject_refresh_failure =
        consume_rotated_dmi_refresh_failure_injection(*ctx);
    for (std::size_t index = 0; index < ctx->multilayer_layers.size(); ++index) {
        ctx->multilayer_layers[index].has_rotated_interfacial_dmi =
            candidate_layers[index].has_rotated_interfacial_dmi;
        ctx->multilayer_layers[index].D_rotated_interfacial =
            candidate_layers[index].D_rotated_interfacial;
    }
    ctx->has_rotated_interfacial_dmi = candidate_has_rotated_dmi;
    // Multi-layer kernels read the layer-local values.  Keep the legacy scalar
    // cleared so it cannot accidentally leak into an inactive layer path.
    ctx->D_rotated_interfacial = 0.0;
    // Allocate every per-layer rotated field even for an explicit all-zero
    // descriptor.  The forced refresh may also calculate conventional DMI,
    // whose kernel writes the rotated output channel alongside it.
    if (!context_ensure_rotated_dmi_workspace(*ctx)) {
        const std::string primary_error = ctx->last_error;
        (void)rollback_rotated_dmi_mutation(*ctx, snapshot, primary_error);
        return FULLMAG_FDM_ERR_CUDA;
    }

    context_invalidate_observables(*ctx);
    bool refreshed = refresh_multilayer_transaction_observables(*ctx, true);
    if (refreshed && inject_refresh_failure) {
        ctx->last_error = "injected rotated DMI observable refresh failure";
        refreshed = false;
    }
    if (!refreshed) {
        const std::string primary_error = ctx->last_error;
        if (!rollback_rotated_dmi_mutation(*ctx, snapshot, primary_error)) {
            ctx->last_error += "; rollback observable refresh failed; cache invalidated";
        }
        return FULLMAG_FDM_ERR_CUDA;
    }

    const bool dmi_required = ctx->has_interfacial_dmi ||
        ctx->has_rotated_interfacial_dmi || ctx->has_bulk_dmi;
    fullmag_fdm_set_operator_device_requirement(
        *ctx->execution_receipt, FULLMAG_FDM_OPERATOR_DMI, dmi_required);
    fullmag_fdm_commit_operator_residency(*ctx);
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)descriptor;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_spatial_material_fields_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_spatial_material_fields_desc_v1 *descriptor)
{
    if (!handle || !descriptor) return FULLMAG_FDM_ERR_INVALID;
    if (descriptor->abi_version != FULLMAG_FDM_SPATIAL_MATERIAL_FIELDS_ABI_V1 ||
        descriptor->struct_size != sizeof(*descriptor) ||
        descriptor->reserved0 != 0) {
#if FULLMAG_HAS_CUDA
        reinterpret_cast<Context *>(handle)->last_error =
            "spatial_material_fields_v1_abi_mismatch";
#endif
        return FULLMAG_FDM_ERR_ABI;
    }
    if ((descriptor->anisotropy_axis_xyz == nullptr && descriptor->anisotropy_axis_len != 0) ||
        (descriptor->anisotropy_axis_xyz != nullptr && descriptor->anisotropy_axis_len == 0)) {
#if FULLMAG_HAS_CUDA
        reinterpret_cast<Context *>(handle)->last_error =
            "spatial_material_fields_v1_axis_pointer_length_mismatch";
#endif
        return FULLMAG_FDM_ERR_INVALID;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->has_multilayer_plan_v2 || !ctx->gpu_workspace_setup_complete) {
        ctx->last_error =
            "spatial_material_fields_v1_requires_prepared_single_grid_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->gpu_workspace_step_active ||
        ctx->step_count != 0 || ctx->current_time != 0.0 ||
        ctx->gpu_workspace_observed_step_count != 0) {
        ctx->last_error =
            "spatial_material_fields_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx->last_error =
            "spatial_material_fields_v1_requires_fp64_double_precision";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (descriptor->anisotropy_axis_xyz != nullptr) {
        if (ctx->cell_count == 0 ||
            ctx->cell_count > std::numeric_limits<uint64_t>::max() / 3u ||
            descriptor->anisotropy_axis_len != ctx->cell_count * 3u) {
            ctx->last_error = "spatial_material_fields_v1_axis_length_mismatch";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (!context_upload_single_grid_anisotropy_axis_field(
                *ctx, descriptor->anisotropy_axis_xyz, ctx->cell_count)) {
            const bool cuda_fail =
                ctx->last_error.rfind("cudaMalloc", 0) == 0 ||
                ctx->last_error.rfind("cudaMemcpy", 0) == 0 ||
                ctx->last_error.rfind("fdm_gpu_workspace", 0) == 0;
            return cuda_fail ? FULLMAG_FDM_ERR_CUDA : FULLMAG_FDM_ERR_INVALID;
        }
        context_invalidate_observables(*ctx);
        if (!context_refresh_observables(*ctx)) {
            return FULLMAG_FDM_ERR_CUDA;
        }
        fullmag_fdm_commit_operator_residency(*ctx);
    }
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_multilayer_spatial_material_fields_desc_v1 *descriptor)
{
    if (!handle || !descriptor) return FULLMAG_FDM_ERR_INVALID;
    if (descriptor->abi_version !=
            FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1 ||
        descriptor->struct_size != sizeof(*descriptor) ||
        descriptor->reserved0 != 0 ||
        (descriptor->entry_count != 0 && descriptor->layers == nullptr)) {
#if FULLMAG_HAS_CUDA
        reinterpret_cast<Context *>(handle)->last_error =
            "multilayer_spatial_material_fields_v1_abi_mismatch";
#endif
        return FULLMAG_FDM_ERR_ABI;
    }
    for (uint32_t i = 0; i < descriptor->entry_count; ++i) {
        if (descriptor->layers[i].reserved0 != 0) {
#if FULLMAG_HAS_CUDA
            reinterpret_cast<Context *>(handle)->last_error =
                "multilayer_spatial_material_fields_v1_entry_reserved_nonzero";
#endif
            return FULLMAG_FDM_ERR_ABI;
        }
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->has_multilayer_plan_v2 || !ctx->gpu_workspace_setup_complete) {
        ctx->last_error =
            "multilayer_spatial_material_fields_v1_requires_prepared_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->gpu_workspace_step_active ||
        ctx->step_count != 0 || ctx->current_time != 0.0 ||
        ctx->gpu_workspace_observed_step_count != 0) {
        ctx->last_error =
            "multilayer_spatial_material_fields_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx->last_error =
            "multilayer_spatial_material_fields_v1_requires_fp64_double_precision";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (descriptor->entry_count > ctx->multilayer_layers.size()) {
        ctx->last_error =
            "multilayer_spatial_material_fields_v1_entry_count_exceeds_layer_count";
        return FULLMAG_FDM_ERR_INVALID;
    }

    std::vector<uint8_t> seen;
    try {
        seen.assign(ctx->multilayer_layers.size(), 0);
    } catch (const std::exception &ex) {
        ctx->last_error =
            std::string("multilayer_spatial_material_fields_v1 alloc failed: ") +
            ex.what();
        return FULLMAG_FDM_ERR_INTERNAL;
    } catch (...) {
        ctx->last_error = "multilayer_spatial_material_fields_v1 alloc failed";
        return FULLMAG_FDM_ERR_INTERNAL;
    }
    for (uint32_t i = 0; i < descriptor->entry_count; ++i) {
        const auto &entry = descriptor->layers[i];
        if (entry.layer_index >= ctx->multilayer_layers.size()) {
            ctx->last_error =
                "multilayer_spatial_material_fields_v1_unknown_layer_index";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (seen[entry.layer_index] != 0) {
            ctx->last_error =
                "multilayer_spatial_material_fields_v1_duplicate_layer_index";
            return FULLMAG_FDM_ERR_INVALID;
        }
        seen[entry.layer_index] = 1;
        if (entry.cell_count != ctx->multilayer_layers[entry.layer_index].cell_count) {
            ctx->last_error =
                "multilayer_spatial_material_fields_v1_cell_count_mismatch";
            return FULLMAG_FDM_ERR_INVALID;
        }
        const bool has_xp = entry.exchange_face_x_plus != nullptr;
        const bool has_yp = entry.exchange_face_y_plus != nullptr;
        const bool has_zp = entry.exchange_face_z_plus != nullptr;
        if ((has_xp || has_yp || has_zp) && !(has_xp && has_yp && has_zp)) {
            ctx->last_error =
                "multilayer_spatial_material_fields_v1_partial_exchange_face_pointers";
            return FULLMAG_FDM_ERR_INVALID;
        }
    }

    for (uint32_t i = 0; i < descriptor->entry_count; ++i) {
        const auto &entry = descriptor->layers[i];
        if (!context_upload_layer_spatial_material_fields(
                *ctx, ctx->multilayer_layers[entry.layer_index], entry)) {
            const bool cuda_fail =
                ctx->last_error.rfind("cudaMalloc", 0) == 0 ||
                ctx->last_error.rfind("cudaMemcpy", 0) == 0 ||
                ctx->last_error.rfind("fdm_gpu_workspace", 0) == 0;
            return cuda_fail ? FULLMAG_FDM_ERR_CUDA : FULLMAG_FDM_ERR_INVALID;
        }
    }

    context_invalidate_observables(*ctx);
    if (!refresh_multilayer_transaction_observables(*ctx, false)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    fullmag_fdm_commit_operator_residency(*ctx);
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_vdw_thermo_llb_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_vdw_thermo_llb_desc_v1 *descriptor)
{
    if (!handle || !descriptor) return FULLMAG_FDM_ERR_INVALID;
    if (descriptor->abi_version != FULLMAG_FDM_VDW_THERMO_LLB_ABI_V1 ||
        descriptor->struct_size != sizeof(*descriptor) ||
        descriptor->reserved0 != 0) {
#if FULLMAG_HAS_CUDA
        reinterpret_cast<Context *>(handle)->last_error =
            "vdw_thermo_llb_v1_abi_mismatch";
#endif
        return FULLMAG_FDM_ERR_ABI;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->has_multilayer_plan_v2 || !ctx->gpu_workspace_setup_complete) {
        ctx->last_error =
            "vdw_thermo_llb_v1_requires_prepared_single_grid_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->gpu_workspace_step_active ||
        ctx->step_count != 0 || ctx->current_time != 0.0 ||
        ctx->gpu_workspace_observed_step_count != 0) {
        ctx->last_error =
            "vdw_thermo_llb_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx->last_error =
            "vdw_thermo_llb_requires_fp64: vdW exchange, zero-Ms masking, and LLB require FP64 double precision";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (!context_upload_single_grid_vdw_thermo_llb_v1(*ctx, *descriptor)) {
        const bool cuda_fail =
            ctx->last_error.rfind("cudaMalloc", 0) == 0 ||
            ctx->last_error.rfind("cudaMemcpy", 0) == 0 ||
            ctx->last_error.rfind("fdm_gpu_workspace", 0) == 0;
        return cuda_fail ? FULLMAG_FDM_ERR_CUDA : FULLMAG_FDM_ERR_INVALID;
    }
    context_invalidate_observables(*ctx);
    if (!ctx->static_field_probe && !context_refresh_observables(*ctx)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    fullmag_fdm_commit_operator_residency(*ctx);
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_curvilinear_dmi_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_curvilinear_dmi_desc_v1 *descriptor)
{
    if (!handle || !descriptor) return FULLMAG_FDM_ERR_INVALID;
    if (descriptor->abi_version != FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1 ||
        descriptor->struct_size != sizeof(*descriptor) ||
        descriptor->reserved0 != 0) {
#if FULLMAG_HAS_CUDA
        reinterpret_cast<Context *>(handle)->last_error =
            "curvilinear_dmi_v1_abi_mismatch";
#endif
        return FULLMAG_FDM_ERR_ABI;
    }
    if ((descriptor->dmi_vector_xyz == nullptr && descriptor->dmi_vector_len != 0) ||
        (descriptor->dmi_vector_xyz != nullptr && descriptor->dmi_vector_len == 0)) {
#if FULLMAG_HAS_CUDA
        reinterpret_cast<Context *>(handle)->last_error =
            "curvilinear_dmi_v1_vector_pointer_length_mismatch";
#endif
        return FULLMAG_FDM_ERR_INVALID;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->has_multilayer_plan_v2 || !ctx->gpu_workspace_setup_complete) {
        ctx->last_error =
            "curvilinear_dmi_v1_requires_prepared_single_grid_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->gpu_workspace_step_active ||
        ctx->step_count != 0 || ctx->current_time != 0.0 ||
        ctx->gpu_workspace_observed_step_count != 0) {
        ctx->last_error =
            "curvilinear_dmi_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx->last_error =
            "spatial_material_requires_fp64: curvilinear_dmi_v1 requires FP64 double precision";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (descriptor->dmi_vector_xyz != nullptr) {
        if (ctx->cell_count == 0 ||
            ctx->cell_count > std::numeric_limits<uint64_t>::max() / 3u ||
            descriptor->dmi_vector_len != ctx->cell_count * 3u) {
            ctx->last_error = "curvilinear_dmi_v1_vector_length_mismatch";
            return FULLMAG_FDM_ERR_INVALID;
        }
    }
    if (!context_upload_single_grid_curvilinear_dmi(
            *ctx,
            descriptor->has_uniform_normal != 0,
            descriptor->uniform_normal_xyz,
            descriptor->dmi_vector_xyz,
            ctx->cell_count)) {
        const bool cuda_fail =
            ctx->last_error.rfind("cudaMalloc", 0) == 0 ||
            ctx->last_error.rfind("cudaMemcpy", 0) == 0 ||
            ctx->last_error.rfind("fdm_gpu_workspace", 0) == 0;
        return cuda_fail ? FULLMAG_FDM_ERR_CUDA : FULLMAG_FDM_ERR_INVALID;
    }
    context_invalidate_observables(*ctx);
    if (!context_refresh_observables(*ctx)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    fullmag_fdm_commit_operator_residency(*ctx);
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_multilayer_curvilinear_dmi_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_multilayer_curvilinear_dmi_desc_v1 *descriptor)
{
    if (!handle || !descriptor) return FULLMAG_FDM_ERR_INVALID;
    if (descriptor->abi_version != FULLMAG_FDM_MULTILAYER_CURVILINEAR_DMI_ABI_V1 ||
        descriptor->struct_size != sizeof(*descriptor) ||
        descriptor->reserved0 != 0 ||
        (descriptor->entry_count != 0 && descriptor->layers == nullptr)) {
#if FULLMAG_HAS_CUDA
        reinterpret_cast<Context *>(handle)->last_error =
            "multilayer_curvilinear_dmi_v1_abi_mismatch";
#endif
        return FULLMAG_FDM_ERR_ABI;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->has_multilayer_plan_v2 || !ctx->gpu_workspace_setup_complete) {
        ctx->last_error =
            "multilayer_curvilinear_dmi_v1_requires_prepared_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->gpu_workspace_step_active ||
        ctx->step_count != 0 || ctx->current_time != 0.0 ||
        ctx->gpu_workspace_observed_step_count != 0) {
        ctx->last_error =
            "multilayer_curvilinear_dmi_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx->last_error =
            "spatial_material_requires_fp64: multilayer_curvilinear_dmi_v1 requires FP64 double precision";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (descriptor->entry_count > ctx->multilayer_layers.size()) {
        ctx->last_error =
            "multilayer_curvilinear_dmi_v1_entry_count_exceeds_layer_count";
        return FULLMAG_FDM_ERR_INVALID;
    }

    std::vector<uint8_t> seen;
    try {
        seen.assign(ctx->multilayer_layers.size(), 0);
    } catch (const std::exception &ex) {
        ctx->last_error =
            std::string("multilayer_curvilinear_dmi_v1 alloc failed: ") + ex.what();
        return FULLMAG_FDM_ERR_INTERNAL;
    }
    for (uint32_t i = 0; i < descriptor->entry_count; ++i) {
        const auto &entry = descriptor->layers[i];
        if (entry.layer_index >= ctx->multilayer_layers.size()) {
            ctx->last_error = "multilayer_curvilinear_dmi_v1_unknown_layer_index";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (seen[entry.layer_index] != 0) {
            ctx->last_error = "multilayer_curvilinear_dmi_v1_duplicate_layer_index";
            return FULLMAG_FDM_ERR_INVALID;
        }
        seen[entry.layer_index] = 1;
        if (entry.cell_count != ctx->multilayer_layers[entry.layer_index].cell_count) {
            ctx->last_error = "multilayer_curvilinear_dmi_v1_cell_count_mismatch";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if ((entry.dmi_vector_xyz == nullptr && entry.dmi_vector_len != 0) ||
            (entry.dmi_vector_xyz != nullptr && entry.dmi_vector_len != entry.cell_count * 3u)) {
            ctx->last_error = "multilayer_curvilinear_dmi_v1_vector_length_mismatch";
            return FULLMAG_FDM_ERR_INVALID;
        }
    }

    for (uint32_t i = 0; i < descriptor->entry_count; ++i) {
        const auto &entry = descriptor->layers[i];
        if (!context_upload_layer_curvilinear_dmi(
                *ctx, ctx->multilayer_layers[entry.layer_index], entry)) {
            const bool cuda_fail =
                ctx->last_error.rfind("cudaMalloc", 0) == 0 ||
                ctx->last_error.rfind("cudaMemcpy", 0) == 0 ||
                ctx->last_error.rfind("fdm_gpu_workspace", 0) == 0;
            return cuda_fail ? FULLMAG_FDM_ERR_CUDA : FULLMAG_FDM_ERR_INVALID;
        }
    }

    context_invalidate_observables(*ctx);
    if (!refresh_multilayer_transaction_observables(*ctx, false)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    fullmag_fdm_commit_operator_residency(*ctx);
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_multilayer_thermal_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_multilayer_thermal_desc_v1 *descriptor)
{
    if (!handle || !descriptor) return FULLMAG_FDM_ERR_INVALID;
    if (descriptor->abi_version != FULLMAG_FDM_MULTILAYER_THERMAL_ABI_V1 ||
        descriptor->struct_size != sizeof(*descriptor) ||
        descriptor->flags != 0 ||
        descriptor->reserved0 != 0) {
#if FULLMAG_HAS_CUDA
        reinterpret_cast<Context *>(handle)->last_error =
            "multilayer_thermal_v1_abi_mismatch";
#endif
        return FULLMAG_FDM_ERR_ABI;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->has_multilayer_plan_v2 || !ctx->gpu_workspace_setup_complete) {
        ctx->last_error =
            "multilayer_thermal_v1_requires_prepared_multilayer_v2_handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending || ctx->gpu_workspace_step_active ||
        ctx->step_count != 0 || ctx->current_time != 0.0 ||
        ctx->gpu_workspace_observed_step_count != 0) {
        ctx->last_error =
            "multilayer_thermal_v1_must_be_set_before_first_step";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx->last_error =
            "multilayer_thermal_v1_requires_fp64_double_precision";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (!std::isfinite(descriptor->temperature) || descriptor->temperature < 0.0) {
        ctx->last_error = "multilayer_thermal_v1_invalid_temperature";
        return FULLMAG_FDM_ERR_INVALID;
    }

    uint64_t resolved_seed = descriptor->thermal_seed;
    if (descriptor->temperature > 0.0 && resolved_seed == 0) {
        std::random_device entropy;
        resolved_seed =
            (static_cast<uint64_t>(entropy()) << 32) ^ static_cast<uint64_t>(entropy());
        if (resolved_seed == 0) resolved_seed = 1;
    }
    if (!context_configure_multilayer_thermal(*ctx, descriptor->temperature, resolved_seed)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    fullmag_fdm_commit_operator_residency(*ctx);
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

/* ── Step ── */

int fullmag_fdm_backend_set_stats_policy_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_stats_policy_v1 *policy)
{
#if FULLMAG_HAS_CUDA
    if (handle == nullptr || policy == nullptr) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (policy->abi_version != FULLMAG_FDM_STATS_POLICY_ABI_V1 ||
        policy->struct_size != sizeof(fullmag_fdm_stats_policy_v1))
    {
        ctx->last_error = "stats_policy_v1_abi_mismatch";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->static_field_probe && policy->mode != FULLMAG_FDM_STATS_FULL) {
        ctx->last_error = "static field probes require full statistics";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending) {
        ctx->last_error = "stats_policy_change_during_step_transaction";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (reject_step_transaction_mutation(*ctx, "stats_policy_change")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if ((policy->quantity_mask & ~FULLMAG_FDM_STATS_QUANTITY_ALL) != 0) {
        ctx->last_error = "stats_policy_v1_unknown_quantity_mask";
        return FULLMAG_FDM_ERR_INVALID;
    }

    uint64_t resolved_mask = 0;
    switch (policy->mode) {
    case FULLMAG_FDM_STATS_FULL:
        if (policy->quantity_mask != 0 &&
            policy->quantity_mask != FULLMAG_FDM_STATS_QUANTITY_ALL)
        {
            ctx->last_error = "stats_policy_v1_full_requires_all_quantities";
            return FULLMAG_FDM_ERR_INVALID;
        }
        resolved_mask = FULLMAG_FDM_STATS_QUANTITY_ALL;
        break;
    case FULLMAG_FDM_STATS_NONE:
        if (policy->quantity_mask != 0) {
            ctx->last_error = "stats_policy_v1_none_requires_empty_mask";
            return FULLMAG_FDM_ERR_INVALID;
        }
        break;
    case FULLMAG_FDM_STATS_CONTROL:
        if (policy->quantity_mask != 0 &&
            policy->quantity_mask != FULLMAG_FDM_STATS_QUANTITY_CONTROL)
        {
            ctx->last_error = "stats_policy_v1_control_requires_control_mask";
            return FULLMAG_FDM_ERR_INVALID;
        }
        resolved_mask = FULLMAG_FDM_STATS_QUANTITY_CONTROL;
        break;
    case FULLMAG_FDM_STATS_REQUESTED:
        if (ctx->has_multilayer_plan_v2) {
            ctx->last_error = "stats_policy_v1_requested_multilayer_unsupported";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (policy->quantity_mask == 0) {
            ctx->last_error = "stats_policy_v1_requested_requires_nonempty_mask";
            return FULLMAG_FDM_ERR_INVALID;
        }
        resolved_mask = policy->quantity_mask;
        break;
    default:
        ctx->last_error = "stats_policy_v1_unknown_mode";
        return FULLMAG_FDM_ERR_INVALID;
    }

    ctx->stats_mode = policy->mode;
    ctx->stats_stride = policy->stride == 0 ? 1 : policy->stride;
    ctx->stats_quantity_mask = resolved_mask;
    fullmag_fdm_set_operator_device_requirement(
        *ctx->execution_receipt,
        FULLMAG_FDM_OPERATOR_REDUCTION,
        ctx->adaptive_enabled ||
            ctx->stats_mode == FULLMAG_FDM_STATS_FULL ||
            ctx->stats_mode == FULLMAG_FDM_STATS_CONTROL);
    ctx->endpoint_field_cache.stats_valid = false;
    ctx->endpoint_field_cache.stats_quantity_mask = 0;
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)policy;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

#if FULLMAG_HAS_CUDA
static bool valid_prescribed_rk45_endpoint(
    const Context &ctx, double proposal, double target)
{
    const double remaining = target - ctx.current_time;
    if (ctx.has_multilayer_plan_v2 || !ctx.adaptive_enabled ||
        ctx.integrator != FULLMAG_FDM_INTEGRATOR_DP45 ||
        ctx.elasto_ws != nullptr || ctx.gpu_transport_rhs.active ||
        !std::isfinite(proposal) || !std::isfinite(target) ||
        !(proposal >= ctx.adaptive_dt_min && proposal <= ctx.adaptive_dt_max) ||
        !(remaining > 0.0 && remaining < ctx.adaptive_dt_min) ||
        (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE &&
         (remaining < std::numeric_limits<float>::min() ||
          remaining > std::numeric_limits<float>::max()))) {
        return false;
    }
    const auto crosses = [](const std::vector<double> &edges, double start, double end) {
        const auto next = std::upper_bound(edges.begin(), edges.end(), start);
        return next != edges.end() && *next < end;
    };
    return !crosses(ctx.regional_pulse_edges_s, ctx.current_time, target) &&
           next_local_current_event(ctx, ctx.current_time) >= target;
}
#endif

// The cursor after the accepted step must remain representable as well as
// the interval used by the noise generator. Check before starting a transaction.
static bool thermal_interval_steps_available(Context &ctx, uint64_t count)
{
    if (ctx.temperature <= 0.0) return true;
    const uint64_t available = UINT64_MAX - ctx.thermal_interval_offset;
    if (ctx.accepted_step_index > available ||
        count > available - ctx.accepted_step_index) {
        ctx.last_error = "thermal_interval_exhausted";
        return false;
    }
    return true;
}

static int step_single_impl(
    fullmag_fdm_backend *handle,
    double dt_seconds,
    fullmag_fdm_step_stats *out_stats,
    const double *stage_end)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_stats) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->static_field_probe) {
        ctx->last_error = "static field probes cannot advance time";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (stage_end) {
        if (!valid_prescribed_rk45_endpoint(*ctx, dt_seconds, *stage_end)) {
            ctx->last_error = "invalid_prescribed_rk45_stage_end";
            return FULLMAG_FDM_ERR_INVALID;
        }
        dt_seconds = *stage_end - ctx->current_time;
    }
    if (dt_seconds <= 0.0) {
        ctx->last_error = "FDM step requires dt_seconds > 0";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!thermal_interval_steps_available(*ctx, 1)) return FULLMAG_FDM_ERR_INVALID;
    GpuWorkspaceStepAccountingGuard workspace_step_accounting(*ctx);
    fullmag_fdm_step_stats trial_stats{};
    // A rejected or failed attempt is retryable. Its diagnostic remains
    // observable until the next explicit public step begins, but must not
    // poison that next transaction.
    ctx->last_error.clear();
    ctx->step_interrupted = false;
    ctx->adaptive_rejected_attempts = 0;
    ctx->adaptive_attempt_trace_count = 0;
    fullmag_fdm_reset_hot_loop_audit(*ctx);
    context_begin_endpoint_step_accounting(*ctx);
    ReceiptSolverPhaseGuard receipt_solver_phase(*ctx);
    if (ctx->has_multilayer_plan_v2) {
        if (ctx->multilayer_xy_periodic) {
            ctx->last_error = "periodic XY multilayer execution requires PG-BB";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (ctx->gpu_transport_rhs.active) {
            ctx->last_error =
                "spin transport is unsupported for v2 multilayer handles";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (ctx->integrator != FULLMAG_FDM_INTEGRATOR_HEUN &&
            ctx->integrator != FULLMAG_FDM_INTEGRATOR_RK4 &&
            ctx->integrator != FULLMAG_FDM_INTEGRATOR_RK23)
        {
            ctx->last_error =
                "native v2 multilayer timestep currently supports only Heun, RK4, and fixed-step RK23 integrators";
            return FULLMAG_FDM_ERR_INVALID;
        }

        return execute_multilayer_step_transaction(
            *ctx, dt_seconds, trial_stats, *out_stats, receipt_solver_phase);
    }

    struct ScopedEndpoint {
        Context &ctx;
        ~ScopedEndpoint() { ctx.single_rk45_stage_end_s = 0.0; }
    } endpoint{*ctx};
    ctx->single_rk45_stage_end_s = stage_end ? *stage_end : 0.0;
    return execute_single_grid_step_transaction(
        *ctx, dt_seconds, trial_stats, *out_stats, receipt_solver_phase);
#else
    (void)handle; (void)dt_seconds; (void)out_stats; (void)stage_end;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_step(
    fullmag_fdm_backend    *handle,
    double                  dt_seconds,
    fullmag_fdm_step_stats *out_stats)
{
    return step_single_impl(handle, dt_seconds, out_stats, nullptr);
}

int fullmag_fdm_backend_step_rk45_single_stage_end_v1(
    fullmag_fdm_backend *handle,
    double proposed_dt_seconds,
    double stage_end_time_seconds,
    fullmag_fdm_step_stats *out_stats)
{
    return step_single_impl(
        handle, proposed_dt_seconds, out_stats, &stage_end_time_seconds);
}

static int step_adaptive_batch_impl(
    fullmag_fdm_backend *handle,
    double initial_dt_seconds,
    double target_time_seconds,
    uint32_t max_steps,
    fullmag_fdm_adaptive_batch_step_v1 *out_steps,
    uint32_t capacity,
    uint32_t *out_count,
    bool bounded_rk45_endpoint);

int fullmag_fdm_backend_step_adaptive_batch_v1(
    fullmag_fdm_backend *handle,
    double initial_dt_seconds,
    double target_time_seconds,
    uint32_t max_steps,
    fullmag_fdm_adaptive_batch_step_v1 *out_steps,
    uint32_t capacity,
    uint32_t *out_count)
{
    return step_adaptive_batch_impl(
        handle, initial_dt_seconds, target_time_seconds, max_steps, out_steps,
        capacity, out_count, false);
}

int fullmag_fdm_backend_step_rk45_stage_end_v1(
    fullmag_fdm_backend *handle,
    double proposed_dt_seconds,
    double stage_end_time_seconds,
    fullmag_fdm_adaptive_batch_step_v1 *out_step)
{
    uint32_t count = 0;
    return step_adaptive_batch_impl(
        handle, proposed_dt_seconds, stage_end_time_seconds, 1, out_step,
        1, &count, true);
}

static int step_adaptive_batch_impl(
    fullmag_fdm_backend *handle,
    double initial_dt_seconds,
    double target_time_seconds,
    uint32_t max_steps,
    fullmag_fdm_adaptive_batch_step_v1 *out_steps,
    uint32_t capacity,
    uint32_t *out_count,
    bool bounded_rk45_endpoint)
{
#if FULLMAG_HAS_CUDA
    if (out_count != nullptr) *out_count = 0;
    if (handle == nullptr || out_steps == nullptr || out_count == nullptr ||
        !std::isfinite(initial_dt_seconds) || initial_dt_seconds <= 0.0 ||
        !std::isfinite(target_time_seconds) || max_steps == 0 ||
        max_steps > FULLMAG_FDM_ADAPTIVE_BATCH_STEP_CAPACITY_V1 ||
        capacity < max_steps) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    auto *ctx = reinterpret_cast<Context *>(handle);
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->static_field_probe || ctx->has_multilayer_plan_v2 || !ctx->adaptive_enabled ||
        ctx->stats_mode == FULLMAG_FDM_STATS_FULL ||
        (ctx->integrator != FULLMAG_FDM_INTEGRATOR_RK23 &&
         ctx->integrator != FULLMAG_FDM_INTEGRATOR_DP45) ||
        !(target_time_seconds > ctx->current_time)) {
        ctx->last_error =
            "adaptive_batch_v1_requires_nonfull_stats_single_grid_rk23_or_rk45";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (bounded_rk45_endpoint) {
        const double remaining = target_time_seconds - ctx->current_time;
        if (max_steps != 1 ||
            !valid_prescribed_rk45_endpoint(*ctx, initial_dt_seconds, target_time_seconds)) {
            ctx->last_error = "invalid_prescribed_rk45_stage_end";
            return FULLMAG_FDM_ERR_INVALID;
        }
        // Only the attempted interval is shortened. The controller and
        // cached graph retain their original proposal bounds.
        initial_dt_seconds = remaining;
    }
    if (!thermal_interval_steps_available(*ctx, max_steps)) return FULLMAG_FDM_ERR_INVALID;
    if (!context_adaptive_step_graph_configuration_supported(*ctx)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (poll_interrupt(*ctx)) return FULLMAG_FDM_ERR_INTERRUPTED;

    GpuWorkspaceStepAccountingGuard workspace_step_accounting(*ctx);
    ctx->last_error.clear();
    context_record_adaptive_execution_counter(
        *ctx, ctx->adaptive_public_batch_call_count);
    ctx->step_interrupted = false;
    ctx->adaptive_rejected_attempts = 0;
    ctx->adaptive_attempt_trace_count = 0;
    ctx->accepted_step_pending = false;
    ctx->fsal_pending = false;
    ctx->step_fsal_reused = false;
    fullmag_fdm_reset_hot_loop_audit(*ctx);
    ReceiptSolverPhaseGuard receipt_solver_phase(*ctx);
    if (!context_begin_step_transaction_attempt(*ctx)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!context_capture_pre_step_state(*ctx)) {
        (void)rollback_step_transaction(*ctx);
        return FULLMAG_FDM_ERR_CUDA;
    }

    std::array<AdaptiveDeviceControl,
               FULLMAG_FDM_ADAPTIVE_BATCH_STEP_CAPACITY_V1> accepted{};
    uint32_t accepted_count = 0;
    bool launched = false;
    if (ctx->precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        launched = ctx->integrator == FULLMAG_FDM_INTEGRATOR_RK23
            ? launch_rk23_adaptive_batch_fp64(
                  *ctx, initial_dt_seconds, target_time_seconds, max_steps,
                  accepted.data(), static_cast<uint32_t>(accepted.size()),
                  accepted_count)
            : launch_dp45_adaptive_batch_fp64(
                  *ctx, initial_dt_seconds, target_time_seconds, max_steps,
                  accepted.data(), static_cast<uint32_t>(accepted.size()),
                  accepted_count, bounded_rk45_endpoint);
    } else {
        launched = ctx->integrator == FULLMAG_FDM_INTEGRATOR_RK23
            ? launch_rk23_adaptive_batch_fp32(
                  *ctx, initial_dt_seconds, target_time_seconds, max_steps,
                  accepted.data(), static_cast<uint32_t>(accepted.size()),
                  accepted_count)
            : launch_dp45_adaptive_batch_fp32(
                  *ctx, initial_dt_seconds, target_time_seconds, max_steps,
                  accepted.data(), static_cast<uint32_t>(accepted.size()),
                  accepted_count, bounded_rk45_endpoint);
    }
    if (!launched || accepted_count == 0 || !ctx->last_error.empty()) {
        const bool dt_min_exhausted = ctx->last_error == "dt_min_exhausted";
        const bool restored = rollback_step_transaction(*ctx);
        if (bounded_rk45_endpoint) {
            // The graph returned the failed control and wrote trace[0] before
            // rollback. Preserve that diagnostic, never a prior attempt.
            const auto &failed = accepted[0];
            if (failed.bounded_rk45_endpoint == 1 &&
                failed.decision == ADAPTIVE_DEVICE_DECISION_FAILED &&
                failed.attempt_index == 0 && failed.dt_attempt == initial_dt_seconds) {
                ctx->adaptive_attempt_trace_count = 1;
            }
            if (!restored) {
                ctx->last_error = "prescribed_rk45_stage_end_rollback_failed";
                return FULLMAG_FDM_ERR_CUDA;
            }
        }
        return dt_min_exhausted
            ? FULLMAG_FDM_ERR_DT_MIN_EXHAUSTED : FULLMAG_FDM_ERR_CUDA;
    }
    if (poll_interrupt(*ctx)) {
        (void)rollback_step_transaction(*ctx);
        return FULLMAG_FDM_ERR_INTERRUPTED;
    }

    if (bounded_rk45_endpoint &&
        (accepted_count != 1 || accepted[0].bounded_rk45_endpoint != 1 ||
         accepted[0].dt_attempt != initial_dt_seconds || accepted[0].attempt_index != 0 ||
         !(accepted[0].dt_candidate >= ctx->adaptive_dt_min &&
           accepted[0].dt_candidate <= ctx->adaptive_dt_max))) {
        ctx->last_error = "invalid_prescribed_rk45_stage_end_result";
        (void)rollback_step_transaction(*ctx);
        return FULLMAG_FDM_ERR_CUDA;
    }
    std::array<fullmag_fdm_adaptive_batch_step_v1,
               FULLMAG_FDM_ADAPTIVE_BATCH_STEP_CAPACITY_V1> published{};
    for (uint32_t index = 0; index < accepted_count; ++index) {
        const auto &control = accepted[index];
        context_record_adaptive_numerics_terminal(
            *ctx,
            control,
            ctx->integrator == FULLMAG_FDM_INTEGRATOR_DP45 ? 4 : 2,
            bounded_rk45_endpoint);
        if (index + 1 == accepted_count) {
            context_stage_fsal_accepted_step(*ctx, control.dt_attempt);
        } else {
            context_stage_accepted_step(*ctx, control.dt_attempt);
        }
        context_commit_accepted_step(*ctx);
        if (bounded_rk45_endpoint) ctx->current_time = target_time_seconds;
        auto &record = published[index];
        record.abi_version = FULLMAG_FDM_ADAPTIVE_BATCH_STEP_ABI_V1;
        record.struct_size = sizeof(record);
        record.decision = FULLMAG_FDM_ADAPTIVE_ATTEMPT_ACCEPTED;
        record.reason = static_cast<fullmag_fdm_adaptive_attempt_reason_v1>(
            control.reason);
        record.step = ctx->step_count;
        record.time_seconds = ctx->current_time;
        record.dt_seconds = control.dt_attempt;
        record.suggested_next_dt_seconds = control.dt_candidate;
        record.normalized_error = control.error;
        record.rejected_attempts = control.next_rejected_attempts;
    }
    context_publish_pending_fsal(*ctx);
    context_discard_pre_step_state(*ctx);
    context_invalidate_observables(*ctx);
    fullmag_fdm_step_stats audit_stats{};
    fullmag_fdm_publish_hot_loop_audit(*ctx, &audit_stats);
    fullmag_fdm_note_operator_device_execution(
        *ctx, FULLMAG_FDM_OPERATOR_LLG_INTEGRATOR);
    receipt_solver_phase.commit();
    std::memcpy(
        out_steps,
        published.data(),
        accepted_count * sizeof(fullmag_fdm_adaptive_batch_step_v1));
    *out_count = accepted_count;
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)bounded_rk45_endpoint;
    (void)initial_dt_seconds;
    (void)target_time_seconds;
    (void)max_steps;
    (void)out_steps;
    (void)capacity;
    if (out_count != nullptr) *out_count = 0;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_context_bind_gpu_transport_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_gpu_transport_llg_binding_v1 *binding)
{
#if FULLMAG_HAS_CUDA
    if (handle == nullptr || binding == nullptr) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_static_probe_mutation(*ctx, "bind GPU spin transport")) return FULLMAG_FDM_ERR_INVALID;
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->has_multilayer_plan_v2) {
        ctx->last_error =
            "spin transport is unsupported for v2 multilayer handles";
        return FULLMAG_FDM_ERR_INVALID;
    }
    // The transport torque term uses the scalar alpha (and Ms). The create-time
    // gate cannot see a binding attached later, so reject it here as well.
    if (ctx->ms_field != nullptr || ctx->alpha_field != nullptr) {
        ctx->last_error =
            "fdm_cuda_heterogeneous_material_unsupported:gpu_transport: heterogeneous "
            "Ms/alpha does not yet combine with GPU transport torque on native FDM CUDA";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!context_bind_gpu_transport_rhs(*ctx, *binding)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    context_note_transport_revision_change(*ctx);
    fullmag_fdm_commit_operator_residency(*ctx);
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)binding;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

extern "C" int fullmag_fdm_test_force_gpu_transport_adaptive_retry(
    fullmag_fdm_backend *handle)
{
    if (handle == nullptr) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->gpu_transport_rhs.active || !ctx->adaptive_enabled)
        return FULLMAG_FDM_ERR_INVALID;
    ctx->gpu_transport_test_force_adaptive_retry = true;
    return FULLMAG_FDM_OK;
}

extern "C" int fullmag_fdm_test_inject_rotated_dmi_refresh_failure_once(
    fullmag_fdm_backend *handle)
{
#if FULLMAG_HAS_CUDA
    if (handle == nullptr) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->has_multilayer_plan_v2) return FULLMAG_FDM_ERR_INVALID;
    ctx->step_transaction_test_failure_phase =
        ROTATED_DMI_REFRESH_FAILURE_TEST_INJECTION;
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

extern "C" int fullmag_fdm_test_inject_step_transaction_failure_once(
    fullmag_fdm_backend *handle,
    uint32_t phase)
{
#if FULLMAG_HAS_CUDA
    if (handle == nullptr ||
        phase < static_cast<uint32_t>(StepTransactionPhase::Integrator) ||
        phase > static_cast<uint32_t>(StepTransactionPhase::TransportCommit)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    auto *ctx = reinterpret_cast<Context *>(handle);
    ctx->step_transaction_test_failure_phase = phase;
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)phase;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_context_unbind_gpu_transport_v1(fullmag_fdm_backend *handle) {
#if FULLMAG_HAS_CUDA
    if (handle == nullptr) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (!ctx->gpu_transport_rhs.active) return FULLMAG_FDM_ERR_INVALID;
    const bool telemetry_imported = context_unbind_gpu_transport_rhs(*ctx);
    if (ctx->gpu_transport_rhs.active) return FULLMAG_FDM_ERR_INVALID;
    context_note_transport_revision_change(*ctx);
    fullmag_fdm_commit_operator_residency(*ctx);
    return telemetry_imported ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_INVALID;
#else
    (void)handle;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_interrupt_poll(
    fullmag_fdm_backend *handle,
    fullmag_fdm_interrupt_poll_fn poll_fn,
    void *user_data)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    ctx->interrupt_poll = poll_fn;
    ctx->interrupt_poll_user_data = user_data;
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)poll_fn; (void)user_data;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

/* ── Copy field ── */

int fullmag_fdm_backend_copy_field_f64(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    double                *out_xyz,
    uint64_t               out_len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_xyz) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);

    if (out_len != ctx->cell_count * 3) {
        ctx->last_error = "out_len mismatch";
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (!context_download_field_f64(*ctx, observable, out_xyz, out_len)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)observable; (void)out_xyz; (void)out_len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_copy_field_f32(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    float                 *out_xyz,
    uint64_t               out_len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_xyz) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);

    if (out_len != ctx->cell_count * 3) {
        ctx->last_error = "out_len mismatch";
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (!context_download_field_f32(*ctx, observable, out_xyz, out_len)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)observable; (void)out_xyz; (void)out_len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_copy_scalar_field_f64(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    double                *out_values,
    uint64_t               out_len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_values) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (out_len != ctx->cell_count) {
        ctx->last_error = "scalar_out_len_mismatch";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!context_download_scalar_f64(*ctx, observable, out_values, out_len)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)observable; (void)out_values; (void)out_len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_copy_scalar_field_f32(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    float                 *out_values,
    uint64_t               out_len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_values) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (out_len != ctx->cell_count) {
        ctx->last_error = "scalar_out_len_mismatch";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!context_download_scalar_f32(*ctx, observable, out_values, out_len)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)observable; (void)out_values; (void)out_len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_copy_layer_field_f64(
    fullmag_fdm_backend   *handle,
    uint32_t               layer_index,
    fullmag_fdm_observable observable,
    double                *out_xyz,
    uint64_t               out_len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_xyz) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);

    if (!context_download_layer_field_f64(*ctx, layer_index, observable, out_xyz, out_len)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)layer_index; (void)observable; (void)out_xyz; (void)out_len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_copy_layer_field_f32(
    fullmag_fdm_backend   *handle,
    uint32_t               layer_index,
    fullmag_fdm_observable observable,
    float                 *out_xyz,
    uint64_t               out_len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_xyz) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);

    if (!context_download_layer_field_f32(*ctx, layer_index, observable, out_xyz, out_len)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)layer_index; (void)observable; (void)out_xyz; (void)out_len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_copy_field_preview_f64(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    uint32_t               preview_nx,
    uint32_t               preview_ny,
    uint32_t               preview_nz,
    uint32_t               z_origin,
    uint32_t               z_stride,
    double                *out_xyz,
    uint64_t               out_len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_xyz || preview_nx == 0 || preview_ny == 0 || preview_nz == 0
        || z_stride == 0)
    {
        return FULLMAG_FDM_ERR_INVALID;
    }
    auto *ctx = reinterpret_cast<Context *>(handle);

    uint64_t expected_len =
        static_cast<uint64_t>(preview_nx) * preview_ny * preview_nz * 3;
    if (out_len != expected_len) {
        ctx->last_error = "preview out_len mismatch";
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (!context_download_field_preview_f64(
            *ctx,
            observable,
            preview_nx,
            preview_ny,
            preview_nz,
            z_origin,
            z_stride,
            out_xyz,
            out_len))
    {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)observable;
    (void)preview_nx;
    (void)preview_ny;
    (void)preview_nz;
    (void)z_origin;
    (void)z_stride;
    (void)out_xyz;
    (void)out_len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_copy_field_preview_f32(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    uint32_t               preview_nx,
    uint32_t               preview_ny,
    uint32_t               preview_nz,
    uint32_t               z_origin,
    uint32_t               z_stride,
    float                 *out_xyz,
    uint64_t               out_len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_xyz || preview_nx == 0 || preview_ny == 0 || preview_nz == 0
        || z_stride == 0)
    {
        return FULLMAG_FDM_ERR_INVALID;
    }
    auto *ctx = reinterpret_cast<Context *>(handle);

    uint64_t expected_len =
        static_cast<uint64_t>(preview_nx) * preview_ny * preview_nz * 3;
    if (out_len != expected_len) {
        ctx->last_error = "preview out_len mismatch";
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (!context_download_field_preview_f32(
            *ctx,
            observable,
            preview_nx,
            preview_ny,
            preview_nz,
            z_origin,
            z_stride,
            out_xyz,
            out_len))
    {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)observable;
    (void)preview_nx;
    (void)preview_ny;
    (void)preview_nz;
    (void)z_origin;
    (void)z_stride;
    (void)out_xyz;
    (void)out_len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

fullmag_fdm_field_snapshot *fullmag_fdm_backend_begin_field_snapshot(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return nullptr;
    auto *ctx = reinterpret_cast<Context *>(handle);
    auto *snapshot = context_begin_async_field_snapshot(*ctx, observable);
    return reinterpret_cast<fullmag_fdm_field_snapshot *>(snapshot);
#else
    (void)handle;
    (void)observable;
    return nullptr;
#endif
}

fullmag_fdm_preview_snapshot *fullmag_fdm_backend_begin_preview_snapshot(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    uint32_t               preview_nx,
    uint32_t               preview_ny,
    uint32_t               preview_nz,
    uint32_t               z_origin,
    uint32_t               z_stride)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return nullptr;
    auto *ctx = reinterpret_cast<Context *>(handle);
    auto *snapshot = context_begin_async_preview_snapshot(
            *ctx,
            observable,
            preview_nx,
            preview_ny,
            preview_nz,
            z_origin,
            z_stride);
    return reinterpret_cast<fullmag_fdm_preview_snapshot *>(snapshot);
#else
    (void)handle;
    (void)observable;
    (void)preview_nx;
    (void)preview_ny;
    (void)preview_nz;
    (void)z_origin;
    (void)z_stride;
    return nullptr;
#endif
}

int fullmag_fdm_field_snapshot_wait(
    fullmag_fdm_field_snapshot *snapshot,
    const void               **out_data,
    uint64_t                  *out_len_bytes,
    fullmag_fdm_snapshot_desc *out_desc)
{
#if FULLMAG_HAS_CUDA
    if (!snapshot || !out_data || !out_len_bytes || !out_desc) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::string error;
    const void *data = nullptr;
    uint64_t len_bytes = 0;
    fullmag_fdm_snapshot_desc desc{};
    if (!context_wait_async_field_snapshot(
            *reinterpret_cast<AsyncFieldSnapshot *>(snapshot),
            &data,
            len_bytes,
            desc,
            error))
    {
        return FULLMAG_FDM_ERR_CUDA;
    }
    *out_data = data;
    *out_len_bytes = len_bytes;
    *out_desc = desc;
    return FULLMAG_FDM_OK;
#else
    (void)snapshot;
    (void)out_data;
    (void)out_len_bytes;
    (void)out_desc;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_preview_snapshot_wait(
    fullmag_fdm_preview_snapshot *snapshot,
    const void                 **out_data,
    uint64_t                    *out_len_bytes,
    fullmag_fdm_snapshot_desc   *out_desc)
{
#if FULLMAG_HAS_CUDA
    if (!snapshot || !out_data || !out_len_bytes || !out_desc) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::string error;
    const void *data = nullptr;
    uint64_t len_bytes = 0;
    fullmag_fdm_snapshot_desc desc{};
    if (!context_wait_async_preview_snapshot(
            *reinterpret_cast<AsyncPreviewSnapshot *>(snapshot),
            &data,
            len_bytes,
            desc,
            error))
    {
        return FULLMAG_FDM_ERR_CUDA;
    }
    *out_data = data;
    *out_len_bytes = len_bytes;
    *out_desc = desc;
    return FULLMAG_FDM_OK;
#else
    (void)snapshot;
    (void)out_data;
    (void)out_len_bytes;
    (void)out_desc;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

void fullmag_fdm_field_snapshot_destroy(
    fullmag_fdm_field_snapshot *snapshot)
{
#if FULLMAG_HAS_CUDA
    context_destroy_async_field_snapshot(
        reinterpret_cast<AsyncFieldSnapshot *>(snapshot));
#else
    (void)snapshot;
#endif
}

void fullmag_fdm_preview_snapshot_destroy(
    fullmag_fdm_preview_snapshot *snapshot)
{
#if FULLMAG_HAS_CUDA
    context_destroy_async_preview_snapshot(
        reinterpret_cast<AsyncPreviewSnapshot *>(snapshot));
#else
    (void)snapshot;
#endif
}

int fullmag_fdm_backend_upload_magnetization_f64(
    fullmag_fdm_backend   *handle,
    const double          *m_xyz,
    uint64_t               len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !m_xyz) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_static_probe_mutation(*ctx, "replace magnetization")) return FULLMAG_FDM_ERR_INVALID;
    if (reject_step_transaction_mutation(*ctx, "magnetization_upload")) {
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (len != ctx->cell_count * 3) {
        ctx->last_error = "magnetization length mismatch";
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (!context_upload_magnetization_f64(*ctx, m_xyz, len)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)m_xyz; (void)len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_upload_magnetization_f32(
    fullmag_fdm_backend   *handle,
    const float           *m_xyz,
    uint64_t               len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !m_xyz) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_static_probe_mutation(*ctx, "replace magnetization")) return FULLMAG_FDM_ERR_INVALID;
    if (reject_step_transaction_mutation(*ctx, "magnetization_upload")) {
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (len != ctx->cell_count * 3) {
        ctx->last_error = "magnetization length mismatch";
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (!context_upload_magnetization_f32(*ctx, m_xyz, len)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)m_xyz; (void)len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_query_size_v1(
    fullmag_fdm_backend *handle,
    uint64_t *out_required_bytes)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_required_bytes) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_llg_checkpoint_query_size_v1(*ctx, *out_required_bytes);
#else
    (void)handle; (void)out_required_bytes;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_export_v1(
    fullmag_fdm_backend *handle,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v1 *out_info)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !destination || !out_info) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_llg_checkpoint_export_v1(
        *ctx, destination, exact_capacity, *out_info);
#else
    (void)handle; (void)destination; (void)exact_capacity; (void)out_info;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_import_v1(
    fullmag_fdm_backend *handle,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v1 *expected_info)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !source || !expected_info) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_step_transaction_mutation(*ctx, "checkpoint_import")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return context_llg_checkpoint_import_v1(
        *ctx, source, exact_bytes, *expected_info);
#else
    (void)handle; (void)source; (void)exact_bytes; (void)expected_info;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_upload_layer_magnetization_f64(
    fullmag_fdm_backend   *handle,
    uint32_t               layer_index,
    const double          *m_xyz,
    uint64_t               len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !m_xyz) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_step_transaction_mutation(*ctx, "layer_magnetization_upload")) {
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (!context_upload_layer_magnetization_f64(*ctx, layer_index, m_xyz, len)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)layer_index; (void)m_xyz; (void)len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_upload_layer_magnetization_f32(
    fullmag_fdm_backend   *handle,
    uint32_t               layer_index,
    const float           *m_xyz,
    uint64_t               len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !m_xyz) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_step_transaction_mutation(*ctx, "layer_magnetization_upload")) {
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (!context_upload_layer_magnetization_f32(*ctx, layer_index, m_xyz, len)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)layer_index; (void)m_xyz; (void)len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_multilayer_bb(
    fullmag_fdm_backend *handle, uint32_t op, double lambda,
    double *layer_scalars, uint64_t scalar_count)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto &ctx = *reinterpret_cast<Context *>(handle);
    if (!ctx.has_multilayer_plan_v2 || ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE || op > 3) {
        ctx.last_error = "resident multilayer BB requires a staged FP64 plan and valid operation";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (context_tier2_has_torque(ctx)) {
        ctx.last_error = "mtj_relaxation_nonconservative_stt_forbidden";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (op == 0 && !refresh_multilayer_transaction_observables(ctx, true))
        return FULLMAG_FDM_ERR_CUDA;
    return context_multilayer_bb(ctx, op, lambda, layer_scalars, scalar_count)
        ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_CUDA;
#else
    (void)handle; (void)op; (void)lambda; (void)layer_scalars; (void)scalar_count;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_single_layer_bb_v1(
    fullmag_fdm_backend *handle, uint32_t op, double lambda,
    double *out_scalars, uint64_t scalar_count)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto &ctx = *reinterpret_cast<Context *>(handle);
    if (ctx.static_field_probe || ctx.has_multilayer_plan_v2 ||
        op > FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_UPDATE) {
        ctx.last_error =
            "resident single-layer BB requires a single-grid context and valid operation";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx.boundary_tier >= 2 && ctx.delta_xp != nullptr) {
        ctx.last_error =
            "resident single-layer BB does not support T1 delta boundary exchange";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const bool first_evaluate =
        op == FULLMAG_FDM_SINGLE_LAYER_BB_OP_EVALUATE && !ctx.single_layer_bb_history_valid;
    const bool first_capture =
        op == FULLMAG_FDM_SINGLE_LAYER_BB_OP_CAPTURE && !ctx.single_layer_bb_history_valid;
    fullmag_fdm_reset_hot_loop_audit(ctx);
    ReceiptSolverPhaseGuard receipt_solver_phase(ctx);
    if (first_evaluate) {
        // Backend creation pre-populates endpoint_field_cache before any solver
        // receipt attempt. If a resident PG-BB stage starts at exact equilibrium
        // (zero line-search trials), force the initial evaluation to launch and
        // prove any required device field operators that have not yet executed
        // under a receipt guard; reused hysteresis stages already proved them
        // during their initial stats snapshot and skip invalidation.
        bool unproven_field_operators = false;
        {
            std::lock_guard<std::mutex> lock(ctx.execution_receipt->accounting_mutex);
            const uint64_t unproven =
                ctx.execution_receipt->required_operator_mask &
                ~ctx.execution_receipt->executed_device_operator_mask &
                ~(FULLMAG_FDM_OPERATOR_LLG_INTEGRATOR | FULLMAG_FDM_OPERATOR_REDUCTION);
            unproven_field_operators = (unproven != 0);
        }
        if (unproven_field_operators) {
            context_invalidate_observables(ctx);
        }
    }
    if (!context_single_layer_bb(ctx, op, lambda, out_scalars, scalar_count)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    if (first_capture) {
        if (!context_complete_solver_receipt_attempt(
                ctx, "cudaStreamSynchronize(single-layer BB initial capture)")) {
            return FULLMAG_FDM_ERR_CUDA;
        }
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_LLG_INTEGRATOR);
    } else if (
        op == FULLMAG_FDM_SINGLE_LAYER_BB_OP_TRIAL ||
        op == FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_TRIAL) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_LLG_INTEGRATOR);
    }
    receipt_solver_phase.commit();
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)op; (void)lambda; (void)out_scalars; (void)scalar_count;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_refresh_multilayer_demag(
    fullmag_fdm_backend *handle)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);

    if (!ctx->has_multilayer_plan_v2) {
        ctx->last_error =
            "explicit multilayer demag refresh requires a staged v2 multilayer plan";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!refresh_multilayer_demag(*ctx)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

static int snapshot_multilayer_scalars(
    fullmag_fdm_backend *handle,
    fullmag_fdm_multilayer_layer_scalars_v1 *out_layers,
    uint32_t layer_count,
    double *out_e_mel)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_layers || layer_count == 0) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_step_transaction_mutation(*ctx, "multilayer_snapshot_scalars")) {
        return FULLMAG_FDM_ERR_INVALID;
    }

    ReceiptSnapshotPhaseGuard snapshot_guard(*ctx);
    if (ctx->has_multilayer_plan_v2) {
        if (layer_count != ctx->multilayer_layers.size()) {
            ctx->last_error = "multilayer scalar snapshot layer_count mismatch";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (!refresh_multilayer_transaction_observables(*ctx, false, true)) {
            if (ctx->last_error.rfind("mtj_barrier_breakdown_exceeded", 0) == 0) {
                return FULLMAG_FDM_ERR_MTJ_BREAKDOWN;
            }
            if (ctx->last_error.rfind("mtj_numerical_", 0) == 0) {
                return FULLMAG_FDM_ERR_MTJ_NUMERICAL;
            }
            return FULLMAG_FDM_ERR_CUDA;
        }
    } else {
        if (!ctx->has_region_mask || ctx->region_mask == nullptr) {
            ctx->last_error =
                "multilayer scalar snapshot on single-grid handles requires a region mask";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (ctx->regional_field_drive_count != 0 || ctx->has_magnetoelastic) {
            ctx->last_error =
                "multilayer scalar snapshot on single-grid handles does not support regional field drives or magnetoelastic coupling";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (!context_ensure_observable_fields(
                *ctx, OBSERVABLE_ENDPOINT_CORE_FIELDS | OBSERVABLE_ENDPOINT_H_ANI)) {
            return FULLMAG_FDM_ERR_CUDA;
        }
        if (ctx->has_rotated_interfacial_dmi) {
            const bool rot_ok = ctx->precision == FULLMAG_FDM_PRECISION_DOUBLE
                ? launch_rotated_interfacial_dmi_field_fp64(*ctx)
                : launch_rotated_interfacial_dmi_field_fp32(*ctx);
            if (!rot_ok) {
                return FULLMAG_FDM_ERR_CUDA;
            }
        }
    }

    if (!context_snapshot_multilayer_scalars_v1(*ctx, out_layers, layer_count, out_e_mel)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    snapshot_guard.commit();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)out_layers;
    (void)out_e_mel;
    (void)layer_count;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_multilayer_snapshot_scalars_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_multilayer_layer_scalars_v1 *out_layers,
    uint32_t layer_count)
{
    return snapshot_multilayer_scalars(handle, out_layers, layer_count, nullptr);
}

int fullmag_fdm_multilayer_snapshot_scalars_v2(
    fullmag_fdm_backend *handle,
    fullmag_fdm_multilayer_layer_scalars_v1 *out_layers,
    uint32_t layer_count, double *out_e_mel)
{
    if (!out_e_mel) return FULLMAG_FDM_ERR_INVALID;
    return snapshot_multilayer_scalars(handle, out_layers, layer_count, out_e_mel);
}

int fullmag_fdm_backend_refresh_observables(
    fullmag_fdm_backend *handle)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);

    if (!context_refresh_observables(*ctx)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_refresh_demag_observable(
    fullmag_fdm_backend *handle)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);

    if (!context_refresh_demag_observable(*ctx)) {
        return FULLMAG_FDM_ERR_CUDA;
    }

    return FULLMAG_FDM_OK;
#else
    (void)handle;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_snapshot_stats(
    fullmag_fdm_backend *handle,
    fullmag_fdm_step_stats *out_stats)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_stats) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    ++ctx->endpoint_field_cache.stats_snapshot_request_count;

    if (ctx->has_multilayer_plan_v2) {
        std::memset(out_stats, 0, sizeof(*out_stats));
        out_stats->step = ctx->step_count;
        out_stats->time_seconds = ctx->current_time;
        out_stats->dt_seconds = ctx->current_dt;
        fullmag_fdm_publish_hot_loop_audit(*ctx, out_stats);
        fullmag_fdm_publish_multilayer_demag_stage_counters(*ctx, out_stats);
        return FULLMAG_FDM_OK;
    }

    ReceiptSnapshotPhaseGuard receipt_snapshot_phase(*ctx);
    if (ctx->static_field_probe) {
        if (ctx->step_count != 0 || ctx->current_time != 0.0 || ctx->accepted_step_pending) {
            ctx->last_error = "static field probe requires the initial state";
            return FULLMAG_FDM_ERR_INVALID;
        }
        // A prior read or an aborted observation may have left cached fields.
        // Only launches in this completed attempt prove the requested operators.
        context_invalidate_observables(*ctx);
    }
    if (!context_fill_current_stats(*ctx, out_stats)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    if (ctx->static_field_probe &&
        (!ctx->last_error.empty() ||
         !context_complete_solver_receipt_attempt(*ctx, "static field probe"))) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    receipt_snapshot_phase.commit();

    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)out_stats;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_average_magnetization_f64(
    fullmag_fdm_backend *handle,
    double               out_avg_m[3])
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_avg_m) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->has_multilayer_plan_v2) {
        ctx->last_error = "average_magnetization_f64 is single-grid only";
        return FULLMAG_FDM_ERR_INVALID;
    }
    ReceiptSnapshotPhaseGuard receipt_snapshot_phase(*ctx);
    const bool ok = ctx->precision == FULLMAG_FDM_PRECISION_DOUBLE
        ? reduce_average_m_fp64(*ctx, out_avg_m)
        : reduce_average_m_fp32(*ctx, out_avg_m);
    if (!ok) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    receipt_snapshot_phase.commit();
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)out_avg_m;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

/* ── Device info ── */

int fullmag_fdm_backend_get_device_info(
    fullmag_fdm_backend     *handle,
    fullmag_fdm_device_info *out_info)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_info) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);

    if (!ctx->device_info_valid) {
        if (!context_query_device_info(*ctx)) {
            return FULLMAG_FDM_ERR_CUDA;
        }
    }

    *out_info = ctx->device_info_cache;
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)out_info;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_query_size_v2(
    fullmag_fdm_backend *handle,
    uint64_t *out_required_bytes)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_required_bytes) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_llg_checkpoint_query_size_v2(*ctx, *out_required_bytes);
#else
    (void)handle; (void)out_required_bytes;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_export_v2(
    fullmag_fdm_backend *handle,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v2 *out_info)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !destination || !out_info) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_llg_checkpoint_export_v2(
        *ctx, destination, exact_capacity, *out_info);
#else
    (void)handle; (void)destination; (void)exact_capacity; (void)out_info;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_import_v2(
    fullmag_fdm_backend *handle,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v2 *expected_info)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !source || !expected_info) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_step_transaction_mutation(*ctx, "checkpoint_import")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return context_llg_checkpoint_import_v2(
        *ctx, source, exact_bytes, *expected_info);
#else
    (void)handle; (void)source; (void)exact_bytes; (void)expected_info;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_checkpoint_execution_identity_v3(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_checkpoint_execution_identity_v3 *identity)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !identity) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_step_transaction_mutation(*ctx, "checkpoint_execution_identity_change")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return context_set_checkpoint_execution_identity_v3(*ctx, *identity)
        ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_ABI;
#else
    (void)handle; (void)identity;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_workspace_dependency_identity_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_workspace_dependency_identity_v1 *out_identity)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_identity) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (out_identity->abi_version !=
            FULLMAG_FDM_WORKSPACE_DEPENDENCY_IDENTITY_ABI_V1 ||
        out_identity->struct_size != sizeof(*out_identity) ||
        !ctx->workspace_dependency_identity_v1_valid) {
        ctx->last_error = "workspace dependency identity v1 is unavailable or ABI-incompatible";
        return FULLMAG_FDM_ERR_ABI;
    }
    *out_identity = ctx->workspace_dependency_identity_v1;
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)out_identity;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_query_size_v3(
    fullmag_fdm_backend *handle,
    uint64_t *out_required_bytes)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_required_bytes) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_llg_checkpoint_query_size_v3(*ctx, *out_required_bytes);
#else
    (void)handle; (void)out_required_bytes;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_export_v3(
    fullmag_fdm_backend *handle,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v3 *out_info)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !destination || !out_info) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_llg_checkpoint_export_v3(
        *ctx, destination, exact_capacity, *out_info);
#else
    (void)handle; (void)destination; (void)exact_capacity; (void)out_info;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_import_v3(
    fullmag_fdm_backend *handle,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v3 *expected_info)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !source || !expected_info) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_step_transaction_mutation(*ctx, "checkpoint_import")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return context_llg_checkpoint_import_v3(
        *ctx, source, exact_bytes, *expected_info);
#else
    (void)handle; (void)source; (void)exact_bytes; (void)expected_info;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_query_size_v4(
    fullmag_fdm_backend *handle,
    uint64_t *out_required_bytes)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_required_bytes) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_llg_checkpoint_query_size_v4(*ctx, *out_required_bytes);
#else
    (void)handle; (void)out_required_bytes;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_export_v4(
    fullmag_fdm_backend *handle,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v4 *out_info)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !destination || !out_info) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_llg_checkpoint_export_v4(
        *ctx, destination, exact_capacity, *out_info);
#else
    (void)handle; (void)destination; (void)exact_capacity; (void)out_info;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_llg_checkpoint_import_v4(
    fullmag_fdm_backend *handle,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v4 *expected_info)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !source || !expected_info) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_static_probe_mutation(*ctx, "restore an LLG checkpoint")) return FULLMAG_FDM_ERR_INVALID;
    if (reject_step_transaction_mutation(*ctx, "checkpoint_import")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return context_llg_checkpoint_import_v4(
        *ctx, source, exact_bytes, *expected_info);
#else
    (void)handle; (void)source; (void)exact_bytes; (void)expected_info;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_fsal_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_fsal_telemetry_v1 *out_telemetry)
{
    if (handle == nullptr || out_telemetry == nullptr) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context*>(handle);
    return context_get_fsal_telemetry_v1(*ctx, out_telemetry)
        ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_ABI;
}

int fullmag_fdm_backend_copy_adaptive_attempts_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_adaptive_attempt_v1 *out_attempts,
    uint32_t capacity,
    uint32_t *out_count)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_count) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    const uint32_t count = ctx->adaptive_attempt_trace_count;
    if (out_attempts == nullptr && capacity == 0) {
        *out_count = count;
        return FULLMAG_FDM_OK;
    }
    if (capacity < count || (count != 0 && out_attempts == nullptr)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (count != 0) {
        const cudaError_t err = fullmag_fdm_receipt_cuda_memcpy(
            *ctx,
            out_attempts,
            ctx->adaptive_attempt_trace_device,
            static_cast<size_t>(count) * sizeof(*out_attempts),
            cudaMemcpyDeviceToHost);
        if (err != cudaSuccess) {
            set_cuda_error(*ctx, "cudaMemcpy(adaptive_attempt_trace)", err);
            return FULLMAG_FDM_ERR_CUDA;
        }
    }
    *out_count = count;
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)out_attempts;
    (void)capacity;
    (void)out_count;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_fsal_telemetry_v2(
    fullmag_fdm_backend *handle,
    fullmag_fdm_fsal_telemetry_v2 *out_telemetry)
{
    if (handle == nullptr || out_telemetry == nullptr) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_get_fsal_telemetry_v2(*ctx, out_telemetry)
        ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_ABI;
}

int fullmag_fdm_backend_get_step_transaction_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_step_transaction_telemetry_v1 *out_telemetry)
{
    if (!handle || !out_telemetry) return FULLMAG_FDM_ERR_INVALID;
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_get_step_transaction_telemetry_v1(*ctx, out_telemetry)
        ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_ABI;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_endpoint_cache_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_endpoint_cache_telemetry_v1 *out_telemetry)
{
    if (!handle || !out_telemetry) return FULLMAG_FDM_ERR_INVALID;
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_get_endpoint_cache_telemetry_v1(*ctx, out_telemetry)
        ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_ABI;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_adaptive_execution_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_adaptive_execution_telemetry_v1 *out_telemetry)
{
    if (!handle || !out_telemetry) return FULLMAG_FDM_ERR_INVALID;
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_get_adaptive_execution_telemetry_v1(*ctx, out_telemetry)
        ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_ABI;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_precision_policy_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_precision_policy_telemetry_v1 *out_telemetry)
{
    if (!handle || !out_telemetry) return FULLMAG_FDM_ERR_INVALID;
#if FULLMAG_HAS_CUDA
    const auto *ctx = reinterpret_cast<const Context *>(handle);
    return context_get_precision_policy_telemetry_v1(*ctx, out_telemetry)
        ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_ABI;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_local_pipeline_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_local_pipeline_telemetry_v1 *out_telemetry)
{
    if (!handle || !out_telemetry) return FULLMAG_FDM_ERR_INVALID;
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    return context_get_local_pipeline_telemetry_v1(*ctx, out_telemetry)
        ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_ABI;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_gpu_workspace_telemetry_v1 *out_telemetry)
{
    if (!handle || !out_telemetry) return FULLMAG_FDM_ERR_INVALID;
#if FULLMAG_HAS_CUDA
    const auto *ctx = reinterpret_cast<const Context *>(handle);
    return context_get_gpu_workspace_telemetry_v1(*ctx, out_telemetry)
        ? FULLMAG_FDM_OK : FULLMAG_FDM_ERR_ABI;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_adaptive_numerics_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_adaptive_numerics_telemetry_v1 *out_telemetry)
{
    if (!handle || !out_telemetry) return FULLMAG_FDM_ERR_INVALID;
#if FULLMAG_HAS_CUDA
    if (out_telemetry->abi_version !=
            FULLMAG_FDM_ADAPTIVE_NUMERICS_TELEMETRY_ABI_V1 ||
        out_telemetry->struct_size != sizeof(*out_telemetry)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    const auto *ctx = reinterpret_cast<const Context *>(handle);
    fullmag_fdm_adaptive_numerics_telemetry_v1 result{};
    result.abi_version = FULLMAG_FDM_ADAPTIVE_NUMERICS_TELEMETRY_ABI_V1;
    result.struct_size = sizeof(result);
    result.embedded_error_semantics =
        FULLMAG_FDM_EMBEDDED_ERROR_PRE_PROJECTION_DIFFERENCE;
    result.norm_defect_semantics =
        FULLMAG_FDM_NORM_DEFECT_PRE_PROJECTION_ABS_UNIT;
    result.spin_rotation_semantics =
        FULLMAG_FDM_SPIN_ROTATION_ATTEMPT_GEODESIC_RADIANS;
    result.accounting_valid =
        ctx->adaptive_numerics_accounting_valid ? 1U : 0U;
    result.terminal_observation_count =
        ctx->adaptive_numerics_terminal_observation_count;
    result.decision_comparison_count =
        ctx->adaptive_numerics_decision_comparison_count;
    result.decision_divergence_count =
        ctx->adaptive_numerics_decision_divergence_count;
    result.last_terminal_normalized_error =
        ctx->adaptive_numerics_last_terminal_error;
    result.last_terminal_max_norm_defect =
        ctx->adaptive_numerics_last_terminal_norm_defect;
    result.last_terminal_max_spin_rotation_radians =
        ctx->adaptive_numerics_last_terminal_spin_rotation;
    result.max_attempt_normalized_error =
        ctx->adaptive_numerics_max_attempt_error;
    result.max_attempt_norm_defect =
        ctx->adaptive_numerics_max_attempt_norm_defect;
    result.max_attempt_spin_rotation_radians =
        ctx->adaptive_numerics_max_attempt_spin_rotation;
    *out_telemetry = result;
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_execution_receipt_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_execution_receipt_v1 *out_receipt)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_receipt) return FULLMAG_FDM_ERR_INVALID;
    if (!fullmag_fdm_execution_receipt_request_valid(*out_receipt)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    auto *ctx = reinterpret_cast<Context *>(handle);
    const auto receipt = fullmag_fdm_make_execution_receipt(*ctx);
    *out_receipt = receipt;
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)out_receipt;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_execution_receipt_v2(
    fullmag_fdm_backend *handle,
    fullmag_fdm_execution_receipt_v2 *out_receipt)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_receipt) return FULLMAG_FDM_ERR_INVALID;
    if (!fullmag_fdm_execution_receipt_request_valid(*out_receipt)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    auto *ctx = reinterpret_cast<Context *>(handle);
    const auto receipt = fullmag_fdm_make_execution_receipt_v2(*ctx);
    *out_receipt = receipt;
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)out_receipt;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_get_cuda_wait_mode_provenance_v1(
    fullmag_fdm_backend *handle,
    fullmag_cuda_wait_mode_provenance_v1 *out_provenance)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !out_provenance) return FULLMAG_FDM_ERR_INVALID;
    if (out_provenance->abi_version != FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1
        || out_provenance->struct_size != sizeof(fullmag_cuda_wait_mode_provenance_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->cuda_wait_mode_provenance_valid) return FULLMAG_FDM_ERR_CUDA;
    *out_provenance = ctx->cuda_wait_mode_provenance;
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)out_provenance;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

extern "C" int fullmag_fdm_test_record_residency_violation_v1(
    fullmag_fdm_backend *handle,
    uint32_t violation_kind,
    uint64_t bytes)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    switch (violation_kind) {
        case 1:
            if (bytes == 0) return FULLMAG_FDM_ERR_INVALID;
            fullmag_fdm_record_hot_loop_full_vector_h2d(*ctx, bytes);
            return FULLMAG_FDM_OK;
        case 2:
            if (bytes == 0) return FULLMAG_FDM_ERR_INVALID;
            fullmag_fdm_record_hot_loop_full_vector_d2h(*ctx, bytes);
            return FULLMAG_FDM_OK;
        case 3:
            if (bytes != 0) return FULLMAG_FDM_ERR_INVALID;
            fullmag_fdm_record_hot_loop_host_compute(*ctx);
            return FULLMAG_FDM_OK;
        default:
            return FULLMAG_FDM_ERR_INVALID;
    }
#else
    (void)handle;
    (void)violation_kind;
    (void)bytes;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_static_external_field_f64(
    fullmag_fdm_backend *handle,
    const double *field_xyz,
    uint64_t field_len)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !field_xyz) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_step_transaction_mutation(*ctx, "static_external_field_change")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const bool extends_setup_workspace =
        ctx->h_oe_static.x == nullptr && ctx->h_oe_static.y == nullptr &&
        ctx->h_oe_static.z == nullptr;
    const uint64_t allocation_count_before =
        ctx->gpu_workspace_total_device_allocation_count;
    const uint64_t allocation_bytes_before =
        ctx->gpu_workspace_total_device_allocation_bytes;
    if (!context_mark_static_external_field_profile(*ctx, field_xyz, field_len)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (extends_setup_workspace && ctx->gpu_workspace_setup_complete) {
        uint64_t expected_bytes = 0;
        const uint64_t scalar_bytes =
            ctx->precision == FULLMAG_FDM_PRECISION_DOUBLE
                ? sizeof(double) : sizeof(float);
        const bool baseline_was_current =
            allocation_count_before ==
                ctx->gpu_workspace_setup_device_allocation_count &&
            allocation_bytes_before ==
                ctx->gpu_workspace_setup_device_allocation_bytes;
        const bool expected_extension =
            ctx->gpu_workspace_total_device_allocation_count -
                    allocation_count_before ==
                3 &&
            fullmag_fdm_checked_vector_bytes(
                ctx->cell_count, scalar_bytes, expected_bytes) &&
            ctx->gpu_workspace_total_device_allocation_bytes -
                    allocation_bytes_before ==
                expected_bytes;
        if (!baseline_was_current || !expected_extension ||
            ctx->gpu_workspace_observed_step_count != 0) {
            ctx->gpu_workspace_accounting_valid = false;
            ctx->last_error =
                "static external field profile workspace extension violated setup accounting";
            return FULLMAG_FDM_ERR_INVALID;
        }
        ctx->gpu_workspace_setup_device_allocation_count =
            ctx->gpu_workspace_total_device_allocation_count;
        ctx->gpu_workspace_setup_device_allocation_bytes =
            ctx->gpu_workspace_total_device_allocation_bytes;
    }
    context_note_field_source_revision_change(*ctx);
    fullmag_fdm_commit_operator_residency(*ctx);
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)field_xyz;
    (void)field_len;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_reconfigure_hysteresis_stage_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_hysteresis_stage_config_v1 *config)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !config) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->static_field_probe) {
        ctx->last_error = "static field probes cannot enter a hysteresis stage";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (config->abi_version != FULLMAG_FDM_HYSTERESIS_STAGE_CONFIG_V1_ABI_VERSION ||
        config->struct_size != sizeof(fullmag_fdm_hysteresis_stage_config_v1)) {
        ctx->last_error = "hysteresis_stage_config_v1_abi_mismatch";
        return FULLMAG_FDM_ERR_ABI;
    }
    if (config->reserved0 != 0 ||
        (config->has_external_field != 0 && config->has_external_field != 1) ||
        (config->disable_precession != 0 && config->disable_precession != 1) ||
        (config->has_time_policy != 0 && config->has_time_policy != 1)) {
        ctx->last_error = "invalid hysteresis stage reconfigure flags";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->has_multilayer_plan_v2) {
        if (ctx->mtj_circuit != nullptr) {
            ctx->last_error =
                "hysteresis stage reconfigure is unsupported while an MTJ circuit is attached";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (config->has_time_policy != 0 && config->time_policy.adaptive_enabled != 0) {
            ctx->last_error =
                "hysteresis stage reconfigure rejects adaptive timestepping on multilayer v2 handles";
            return FULLMAG_FDM_ERR_INVALID;
        }
    }
    if (ctx->gpu_transport_rhs.active) {
        ctx->last_error =
            "hysteresis stage reconfigure is unsupported while GPU transport is bound";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "hysteresis_stage_reconfigure")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (config->has_external_field != 0) {
        for (int i = 0; i < 3; ++i) {
            if (!std::isfinite(config->external_field_am[i])) {
                ctx->last_error =
                    "hysteresis stage reconfigure requires finite external_field_am";
                return FULLMAG_FDM_ERR_INVALID;
            }
        }
    }
    if (!std::isfinite(config->dt_seconds) || config->dt_seconds < 0.0) {
        ctx->last_error =
            "hysteresis stage reconfigure requires finite non-negative dt_seconds";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (config->has_time_policy != 0) {
        const auto &policy = config->time_policy;
        if (policy.adaptive_enabled != 0) {
            const bool compatible_integrator =
                ctx->integrator == FULLMAG_FDM_INTEGRATOR_RK23 ||
                ctx->integrator == FULLMAG_FDM_INTEGRATOR_DP45;
            const bool valid_mode =
                policy.adaptive_tolerance_mode == FULLMAG_FDM_ADAPTIVE_MAX_ERROR ||
                policy.adaptive_tolerance_mode == FULLMAG_FDM_ADAPTIVE_ADVANCED;
            const bool valid_tolerances =
                std::isfinite(policy.adaptive_atol) && policy.adaptive_atol >= 0.0 &&
                std::isfinite(policy.adaptive_rtol) && policy.adaptive_rtol >= 0.0 &&
                (policy.adaptive_atol > 0.0 || policy.adaptive_rtol > 0.0);
            const bool compatible_tolerance_mode =
                (policy.adaptive_tolerance_mode == FULLMAG_FDM_ADAPTIVE_MAX_ERROR &&
                 policy.adaptive_atol > 0.0 && policy.adaptive_rtol == 0.0) ||
                (policy.adaptive_tolerance_mode == FULLMAG_FDM_ADAPTIVE_ADVANCED &&
                 (policy.adaptive_atol > 0.0 || policy.adaptive_rtol > 0.0));
            const bool valid_bounds =
                std::isfinite(policy.adaptive_dt_min) && policy.adaptive_dt_min > 0.0 &&
                std::isfinite(policy.adaptive_dt_max) &&
                policy.adaptive_dt_max >= policy.adaptive_dt_min;
            const bool valid_controller =
                std::isfinite(policy.adaptive_safety) && policy.adaptive_safety > 0.0 &&
                policy.adaptive_safety <= 1.0 &&
                std::isfinite(policy.adaptive_growth_limit) &&
                policy.adaptive_growth_limit > 1.0 &&
                std::isfinite(policy.adaptive_shrink_limit) &&
                policy.adaptive_shrink_limit > 0.0 &&
                policy.adaptive_shrink_limit < 1.0;
            const bool valid_guards =
                (policy.has_adaptive_max_spin_rotation == 0 ||
                 (policy.has_adaptive_max_spin_rotation == 1 &&
                  std::isfinite(policy.adaptive_max_spin_rotation) &&
                  policy.adaptive_max_spin_rotation > 0.0)) &&
                (policy.has_adaptive_norm_tolerance == 0 ||
                 (policy.has_adaptive_norm_tolerance == 1 &&
                  std::isfinite(policy.adaptive_norm_tolerance) &&
                  policy.adaptive_norm_tolerance > 0.0));
            if (!compatible_integrator || !valid_mode || !valid_tolerances ||
                !compatible_tolerance_mode || !valid_bounds || !valid_controller ||
                !valid_guards) {
                ctx->last_error =
                    "invalid complete adaptive timestep policy in hysteresis stage reconfigure";
                return FULLMAG_FDM_ERR_INVALID;
            }
        }
    }

    ctx->has_external_field = config->has_external_field != 0;
    for (int i = 0; i < 3; ++i) {
        ctx->external_field[i] =
            ctx->has_external_field ? config->external_field_am[i] : 0.0;
    }
    ctx->disable_precession = config->disable_precession != 0;
    if (config->dt_seconds > 0.0) {
        ctx->current_dt = config->dt_seconds;
    }
    if (config->has_time_policy != 0) {
        const auto &policy = config->time_policy;
        ctx->adaptive_enabled = policy.adaptive_enabled != 0;
        if (ctx->adaptive_enabled) {
            ctx->adaptive_tolerance_mode = policy.adaptive_tolerance_mode;
            ctx->adaptive_atol = policy.adaptive_atol;
            ctx->adaptive_rtol = policy.adaptive_rtol;
            ctx->adaptive_dt_min = policy.adaptive_dt_min;
            ctx->adaptive_dt_max = policy.adaptive_dt_max;
            ctx->adaptive_safety = policy.adaptive_safety;
            ctx->adaptive_growth_limit = policy.adaptive_growth_limit;
            ctx->adaptive_shrink_limit = policy.adaptive_shrink_limit;
            ctx->adaptive_canonical_controller = true;
            ctx->has_adaptive_max_spin_rotation =
                policy.has_adaptive_max_spin_rotation != 0;
            ctx->adaptive_max_spin_rotation = policy.adaptive_max_spin_rotation;
            ctx->has_adaptive_norm_tolerance =
                policy.has_adaptive_norm_tolerance != 0;
            ctx->adaptive_norm_tolerance = policy.adaptive_norm_tolerance;
        } else {
            ctx->adaptive_canonical_controller = false;
            ctx->has_adaptive_max_spin_rotation = false;
            ctx->adaptive_max_spin_rotation = 0.0;
            ctx->has_adaptive_norm_tolerance = false;
            ctx->adaptive_norm_tolerance = 0.0;
        }
    }

    ctx->step_count = 0;
    ctx->current_time = 0.0;
    ctx->accepted_step_index = 0;
    ctx->accepted_step_pending = false;
    ctx->pending_step_count = 0;
    ctx->mechanical_grid = {};
    ctx->pending_time = 0.0;
    ctx->pending_dt = 0.0;
    ctx->step_interrupted = false;
    ctx->adaptive_rejected_attempts = 0;
    ctx->adaptive_attempt_trace_count = 0;

    context_reset_integrator_history(*ctx);
    context_note_field_source_revision_change(*ctx);
    context_invalidate_observables(*ctx);
    fullmag_fdm_reset_hot_loop_audit(*ctx);

    {
        auto &state = *ctx->execution_receipt;
        std::lock_guard<std::mutex> lock(state.accounting_mutex);
        const uint64_t required = fullmag_fdm_required_operator_mask(*ctx);
        state.required_operator_mask = required;
        state.device_operator_mask = required;
        state.host_operator_mask = 0;
        state.executed_device_operator_mask = 0;
        state.executed_host_operator_mask = 0;
        state.pending_device_operator_mask = 0;
        state.reduction_location = FULLMAG_FDM_LOCATION_DEVICE;
        state.fallback_count = 0;
        state.hot_loop_full_vector_h2d_count = 0;
        state.hot_loop_full_vector_h2d_bytes = 0;
        state.hot_loop_full_vector_d2h_count = 0;
        state.hot_loop_full_vector_d2h_bytes = 0;
        state.hot_loop_host_compute_count = 0;
        state.hot_loop_host_sync_count = 0;
        state.hot_loop_control_scalar_d2h_bytes = 0;
        state.hot_loop_control_scalar_host_sync_count = 0;
        state.observation_full_vector_h2d_count = 0;
        state.observation_full_vector_h2d_bytes = 0;
        state.observation_full_vector_d2h_count = 0;
        state.observation_full_vector_d2h_bytes = 0;
    }

    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)config;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_uniform_damping_v1(
    fullmag_fdm_backend *handle,
    double alpha)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->static_field_probe) {
        ctx->last_error = "static field probes cannot update uniform damping";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!std::isfinite(alpha) || alpha <= 0.0) {
        ctx->last_error = "uniform damping alpha must be finite and positive";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->gpu_transport_rhs.active) {
        ctx->last_error =
            "uniform damping update is unsupported while GPU transport is bound";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "set_uniform_damping")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->has_multilayer_plan_v2) {
        if (ctx->mtj_circuit != nullptr) {
            ctx->last_error =
                "uniform damping update is unsupported while an MTJ circuit is attached";
            return FULLMAG_FDM_ERR_INVALID;
        }
        for (const auto &layer : ctx->multilayer_layers) {
            if (layer.alpha_field != nullptr) {
                ctx->last_error =
                    "uniform damping update is unsupported when a multilayer layer owns alpha_field";
                return FULLMAG_FDM_ERR_INVALID;
            }
        }
        bool changed = false;
        for (auto &layer : ctx->multilayer_layers) {
            if (layer.material.damping != alpha) {
                layer.material.damping = alpha;
                changed = true;
            }
        }
        if (changed) {
            context_reset_integrator_history(*ctx);
            context_invalidate_observables(*ctx);
        }
        ctx->last_error.clear();
        return FULLMAG_FDM_OK;
    }
    if (ctx->alpha_field != nullptr) {
        ctx->last_error =
            "uniform damping update is unsupported when single-grid alpha_field is present";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->alpha != alpha) {
        ctx->alpha = alpha;
        context_reset_integrator_history(*ctx);
        context_invalidate_observables(*ctx);
    }
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)alpha;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_multilayer_layer_damping_v1(
    fullmag_fdm_backend *handle,
    const double *alphas,
    uint32_t layer_count)
{
#if FULLMAG_HAS_CUDA
    if (!handle || !alphas) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!ctx->has_multilayer_plan_v2) {
        ctx->last_error =
            "multilayer layer damping update requires a multilayer v2 handle";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->mtj_circuit != nullptr) {
        ctx->last_error =
            "multilayer layer damping update is unsupported while an MTJ circuit is attached";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (layer_count != static_cast<uint32_t>(ctx->multilayer_layers.size())) {
        ctx->last_error = "multilayer layer damping count mismatch";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->gpu_transport_rhs.active) {
        ctx->last_error =
            "multilayer layer damping update is unsupported while GPU transport is bound";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "set_multilayer_layer_damping")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    for (uint32_t i = 0; i < layer_count; ++i) {
        if (!std::isfinite(alphas[i]) || alphas[i] <= 0.0) {
            ctx->last_error =
                "multilayer layer damping alphas must be finite and positive";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (ctx->multilayer_layers[i].alpha_field != nullptr) {
            ctx->last_error =
                "multilayer layer damping update is unsupported when layer owns alpha_field";
            return FULLMAG_FDM_ERR_INVALID;
        }
    }
    bool changed = false;
    for (uint32_t i = 0; i < layer_count; ++i) {
        if (ctx->multilayer_layers[i].material.damping != alphas[i]) {
            ctx->multilayer_layers[i].material.damping = alphas[i];
            changed = true;
        }
    }
    if (changed) {
        context_reset_integrator_history(*ctx);
        context_invalidate_observables(*ctx);
    }
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)alphas;
    (void)layer_count;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_supervisor_alloc_ring_v1(
    fullmag_fdm_backend *handle,
    uint32_t slot_count)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->static_field_probe) {
        ctx->last_error = "static field probes cannot allocate supervisor ring slots";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (slot_count > FULLMAG_FDM_SUPERVISOR_MAX_RING_SLOTS) {
        ctx->last_error = "supervisor_alloc_ring_v1 slot_count exceeds maximum";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "supervisor_alloc_ring")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (slot_count == 0u) {
        ctx->last_error.clear();
        return FULLMAG_FDM_OK;
    }
    const bool has_empty_domain = ctx->has_multilayer_plan_v2
        ? ctx->multilayer_layers.empty()
        : (ctx->cell_count == 0u);
    if (has_empty_domain) {
        ctx->last_error = "supervisor_alloc_ring_v1 requires a non-empty grid or multilayer stack";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!context_supervisor_alloc_ring(*ctx, slot_count)) {
        return (ctx->gpu_workspace_step_active || ctx->gpu_workspace_observed_step_count != 0)
            ? FULLMAG_FDM_ERR_INVALID
            : FULLMAG_FDM_ERR_CUDA;
    }
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)slot_count;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_supervisor_save_slot_v1(
    fullmag_fdm_backend *handle,
    uint32_t slot)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->static_field_probe) {
        ctx->last_error = "static field probes cannot save supervisor ring slots";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "supervisor_save_slot")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (slot >= ctx->supervisor_ring_slot_count) {
        ctx->last_error = "supervisor_save_slot_v1 slot out of bounds";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!context_supervisor_save_slot(*ctx, slot)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)slot;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_supervisor_restore_slot_v1(
    fullmag_fdm_backend *handle,
    uint32_t slot)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->static_field_probe) {
        ctx->last_error = "static field probes cannot restore supervisor ring slots";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "supervisor_restore_slot")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (slot >= ctx->supervisor_ring_slot_count) {
        ctx->last_error = "supervisor_restore_slot_v1 slot out of bounds";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!context_supervisor_restore_slot(*ctx, slot)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)slot;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_supervisor_perturb_v1(
    fullmag_fdm_backend *handle,
    double angle_rad,
    uint32_t mode_flags,
    uint64_t seed)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->static_field_probe) {
        ctx->last_error = "static field probes cannot perturb magnetization";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!std::isfinite(angle_rad) || angle_rad < 0.0) {
        ctx->last_error = "supervisor_perturb_v1 requires finite non-negative angle_rad";
        return FULLMAG_FDM_ERR_INVALID;
    }
    constexpr uint32_t kAllowedFlags =
        FULLMAG_FDM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE |
        FULLMAG_FDM_SUPERVISOR_PERTURB_LOW_K_PERIODIC;
    if ((mode_flags & ~kAllowedFlags) != 0u) {
        ctx->last_error = "supervisor_perturb_v1 received unknown mode_flags bits";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "supervisor_perturb")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (angle_rad == 0.0 || mode_flags == 0u) {
        ctx->last_error.clear();
        return FULLMAG_FDM_OK;
    }
    if (!launch_supervisor_perturb(*ctx, angle_rad, mode_flags, seed)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)angle_rad;
    (void)mode_flags;
    (void)seed;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_supervisor_prepare_thermal_v1(
    fullmag_fdm_backend *handle)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->static_field_probe) {
        ctx->last_error = "static field probes cannot prepare supervisor thermal buffers";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->has_llb) {
        ctx->last_error = "supervisor_prepare_thermal_v1 is unsupported when LLB is active";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (ctx->has_multilayer_plan_v2 &&
        ctx->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx->last_error =
            "supervisor_prepare_thermal_v1 multilayer thermal requires FP64 double precision";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "supervisor_prepare_thermal")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!context_supervisor_prepare_thermal(*ctx)) {
        return (ctx->gpu_workspace_step_active || ctx->gpu_workspace_observed_step_count != 0)
            ? FULLMAG_FDM_ERR_INVALID
            : FULLMAG_FDM_ERR_CUDA;
    }
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_thermal_interval_offset_v1(
    fullmag_fdm_backend *handle, uint64_t interval_offset)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->step_count != 0u || ctx->accepted_step_index != 0u || ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "set_thermal_interval_offset")) {
        ctx->last_error = "thermal interval offset must be bound before stepping";
        return FULLMAG_FDM_ERR_INVALID;
    }
    ctx->thermal_interval_offset = interval_offset;
    ctx->thermal_noise_cache_valid = false;
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)interval_offset;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_thermal_v1(
    fullmag_fdm_backend *handle,
    double temperature_k,
    uint64_t thermal_seed)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->static_field_probe) {
        ctx->last_error = "static field probes cannot update thermal bath";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->integrator == FULLMAG_FDM_INTEGRATOR_ABM3 && temperature_k > 0.0) {
        ctx->last_error = "abm3_thermal_unsupported: Brown noise requires a qualified fixed-step stochastic integrator";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (ctx->has_llb) {
        ctx->last_error = "set_thermal_v1 is unsupported when LLB is active";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (!std::isfinite(temperature_k) || temperature_k < 0.0) {
        ctx->last_error = "set_thermal_v1 requires finite non-negative temperature_k";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->gpu_transport_rhs.active) {
        ctx->last_error =
            "set_thermal_v1 is unsupported while GPU transport is bound";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "set_thermal")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (temperature_k == 0.0) {
        ctx->temperature = 0.0;
        ctx->thermal_sigma = 0.0;
        ctx->thermal_seed = 0;
        ctx->thermal_noise_cache_valid = false;
        context_reset_integrator_history(*ctx);
        context_note_field_source_revision_change(*ctx);
        context_invalidate_observables(*ctx);
        fullmag_fdm_commit_operator_residency(*ctx);
        ctx->last_error.clear();
        return FULLMAG_FDM_OK;
    }

    if (ctx->has_multilayer_plan_v2) {
        if (ctx->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
            ctx->last_error =
                "set_thermal_v1 multilayer thermal requires FP64 double precision";
            return FULLMAG_FDM_ERR_UNSUPPORTED;
        }
        if (ctx->multilayer_layers.empty()) {
            ctx->last_error = "set_thermal_v1 requires uploaded multilayer layers";
            return FULLMAG_FDM_ERR_INVALID;
        }
        for (const DeviceMultilayerLayer &layer : ctx->multilayer_layers) {
            if (layer.thermal_noise.x == nullptr ||
                layer.thermal_noise.y == nullptr ||
                layer.thermal_noise.z == nullptr) {
                ctx->last_error =
                    "set_thermal_v1 requires pre-allocated multilayer thermal_noise (call supervisor_prepare_thermal_v1 at setup)";
                return FULLMAG_FDM_ERR_INVALID;
            }
        }
    } else {
        if (ctx->thermal_noise.x == nullptr ||
            ctx->thermal_noise.y == nullptr ||
            ctx->thermal_noise.z == nullptr) {
            ctx->last_error =
                "set_thermal_v1 requires pre-allocated thermal_noise (call supervisor_prepare_thermal_v1 at setup)";
            return FULLMAG_FDM_ERR_INVALID;
        }
    }

    uint64_t resolved_seed = thermal_seed;
    if (resolved_seed == 0) {
        std::random_device entropy;
        resolved_seed =
            (static_cast<uint64_t>(entropy()) << 32) ^ static_cast<uint64_t>(entropy());
        if (resolved_seed == 0) resolved_seed = 1;
    }
    ctx->temperature = temperature_k;
    ctx->thermal_seed = resolved_seed;
    ctx->thermal_noise_cache_valid = false;
    context_reset_integrator_history(*ctx);
    context_note_field_source_revision_change(*ctx);
    context_invalidate_observables(*ctx);
    fullmag_fdm_commit_operator_residency(*ctx);
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)temperature_k;
    (void)thermal_seed;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_integrator_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_integrator integrator)
{
#if FULLMAG_HAS_CUDA
    if (!handle) return FULLMAG_FDM_ERR_INVALID;
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->static_field_probe) {
        ctx->last_error = "static field probes cannot switch integrator";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const GpuStepTransportAccess step_access(*ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->gpu_transport_rhs.active) {
        ctx->last_error =
            "set_integrator_v1 is unsupported while GPU transport is bound";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->accepted_step_pending ||
        reject_step_transaction_mutation(*ctx, "set_integrator")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->distributed_fft_2d && integrator != FULLMAG_FDM_INTEGRATOR_HEUN) {
        ctx->last_error = "distributed demag FFT requires fixed-step Heun";
        return FULLMAG_FDM_ERR_INVALID;
    }

    if (integrator == FULLMAG_FDM_INTEGRATOR_ABM3 &&
        ((ctx->has_oersted_cylinder && ctx->oersted_time_dep_kind != 0) ||
         ctx->regional_field_drive_count != 0 ||
         !ctx->slonczewski_time_program.empty() || ctx->temperature > 0.0)) {
        ctx->last_error = "abm3_time_dependent_source_unsupported";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }

    if (ctx->has_multilayer_plan_v2) {
        if (integrator != FULLMAG_FDM_INTEGRATOR_HEUN &&
            integrator != FULLMAG_FDM_INTEGRATOR_RK4 &&
            integrator != FULLMAG_FDM_INTEGRATOR_RK23) {
            ctx->last_error =
                "set_integrator_v1 multilayer only supports Heun, RK4, and RK23";
            return FULLMAG_FDM_ERR_INVALID;
        }
    } else {
        auto has_field = [](const DeviceVectorField &f) {
            return f.x != nullptr && f.y != nullptr && f.z != nullptr;
        };
        bool buffers_ready = false;
        switch (integrator) {
            case FULLMAG_FDM_INTEGRATOR_HEUN:
                buffers_ready = has_field(ctx->k1) && has_field(ctx->tmp) && has_field(ctx->work);
                break;
            case FULLMAG_FDM_INTEGRATOR_RK23:
                buffers_ready = has_field(ctx->k1) && has_field(ctx->k2) && has_field(ctx->k3) &&
                    has_field(ctx->k_fsal) && has_field(ctx->gpu_transport_pre_step_abm_f_n);
                break;
            case FULLMAG_FDM_INTEGRATOR_RK4:
                buffers_ready = has_field(ctx->k1) && has_field(ctx->k2) &&
                    has_field(ctx->k3) && has_field(ctx->k4);
                break;
            case FULLMAG_FDM_INTEGRATOR_DP45:
                buffers_ready = has_field(ctx->k1) && has_field(ctx->k2) &&
                    has_field(ctx->k3) && has_field(ctx->k4) && has_field(ctx->k5) &&
                    has_field(ctx->k6) && has_field(ctx->k_fsal) &&
                    has_field(ctx->gpu_transport_pre_step_abm_f_n);
                break;
            case FULLMAG_FDM_INTEGRATOR_ABM3:
                buffers_ready = has_field(ctx->abm_f_n) && has_field(ctx->abm_f_n1) &&
                    has_field(ctx->abm_f_n2) &&
                    has_field(ctx->gpu_transport_pre_step_abm_f_n) &&
                    has_field(ctx->gpu_transport_pre_step_abm_f_n1) &&
                    has_field(ctx->gpu_transport_pre_step_abm_f_n2);
                break;
            default:
                ctx->last_error = "set_integrator_v1 received unknown integrator";
                return FULLMAG_FDM_ERR_INVALID;
        }
        if (!buffers_ready) {
            ctx->last_error =
                "set_integrator_v1 target integrator stage buffers were not pre-allocated at setup";
            return FULLMAG_FDM_ERR_INVALID;
        }
    }

    const bool target_supports_adaptive =
        integrator == FULLMAG_FDM_INTEGRATOR_RK23 ||
        integrator == FULLMAG_FDM_INTEGRATOR_DP45;
    if (!target_supports_adaptive) {
        if (!ctx->supervisor_has_saved_adaptive_enabled) {
            ctx->supervisor_saved_adaptive_enabled = ctx->adaptive_enabled;
            ctx->supervisor_has_saved_adaptive_enabled = true;
        }
        ctx->adaptive_enabled = false;
    } else if (ctx->supervisor_has_saved_adaptive_enabled) {
        ctx->adaptive_enabled = ctx->supervisor_saved_adaptive_enabled;
        ctx->supervisor_has_saved_adaptive_enabled = false;
    }
    if (ctx->integrator != integrator) {
        ctx->integrator = integrator;
        context_reset_integrator_history(*ctx);
        context_note_field_source_revision_change(*ctx);
        context_invalidate_observables(*ctx);
    }
    ctx->last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)integrator;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

template <typename Descriptor>
static int set_regional_field_drives_impl(
    fullmag_fdm_backend *handle,
    const Descriptor *drives,
    uint32_t drive_count)
{
#if FULLMAG_HAS_CUDA
    if (!handle || (drive_count != 0 && !drives)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_step_transaction_mutation(*ctx, "regional_field_drive_change")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ctx->integrator == FULLMAG_FDM_INTEGRATOR_ABM3 && drive_count != 0) {
        ctx->last_error = "abm3_regional_field_drive_unsupported";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const uint64_t allocation_count_before =
        ctx->gpu_workspace_total_device_allocation_count;
    const uint64_t allocation_bytes_before =
        ctx->gpu_workspace_total_device_allocation_bytes;
    if (!context_upload_regional_field_drives(*ctx, drives, drive_count)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (drive_count != 0 && ctx->gpu_workspace_setup_complete) {
        const uint64_t scalar_bytes =
            ctx->precision == FULLMAG_FDM_PRECISION_DOUBLE
                ? sizeof(double) : sizeof(float);
        uint64_t basis_bytes = 0;
        uint64_t params_bytes = 0;
        uint64_t points_bytes = 0;
        const bool basis_count_valid =
            ctx->cell_count == 0 ||
            ctx->regional_field_drive_count <=
                std::numeric_limits<uint64_t>::max() / ctx->cell_count;
        const uint64_t basis_count = basis_count_valid
            ? ctx->regional_field_drive_count * ctx->cell_count : 0;
        const auto checked_bytes = [](uint64_t count, uint64_t element_bytes,
                                      uint64_t &out_bytes) {
            if (element_bytes != 0 &&
                count > std::numeric_limits<uint64_t>::max() / element_bytes) {
                return false;
            }
            out_bytes = count * element_bytes;
            return true;
        };
        const bool expected_sizes =
            basis_count_valid && checked_bytes(
                basis_count,
                scalar_bytes,
                basis_bytes) &&
            checked_bytes(
                ctx->regional_field_drive_count,
                sizeof(RegionalFieldDriveParams),
                params_bytes) &&
            ctx->regional_field_drive_point_count <=
                std::numeric_limits<uint64_t>::max() / 2u &&
            checked_bytes(
                ctx->regional_field_drive_point_count * 2u,
                sizeof(double),
                points_bytes);
        uint64_t expected_bytes = 0;
        const bool expected_total = expected_sizes &&
            basis_bytes <= std::numeric_limits<uint64_t>::max() / 3u &&
            (expected_bytes = basis_bytes * 3u,
             params_bytes <= std::numeric_limits<uint64_t>::max() - expected_bytes) &&
            ((expected_bytes += params_bytes),
             points_bytes <= std::numeric_limits<uint64_t>::max() - expected_bytes) &&
            ((expected_bytes += points_bytes), true);
        const uint64_t allocation_count_delta =
            ctx->gpu_workspace_total_device_allocation_count >= allocation_count_before
                ? ctx->gpu_workspace_total_device_allocation_count - allocation_count_before
                : std::numeric_limits<uint64_t>::max();
        const uint64_t allocation_bytes_delta =
            ctx->gpu_workspace_total_device_allocation_bytes >= allocation_bytes_before
                ? ctx->gpu_workspace_total_device_allocation_bytes - allocation_bytes_before
                : std::numeric_limits<uint64_t>::max();
        const uint64_t expected_allocation_count =
            4u + (ctx->regional_field_drive_point_count != 0 ? 1u : 0u);
        const bool baseline_was_current =
            allocation_count_before ==
                ctx->gpu_workspace_setup_device_allocation_count &&
            allocation_bytes_before ==
                ctx->gpu_workspace_setup_device_allocation_bytes;
        if (!baseline_was_current || !expected_total ||
            allocation_count_delta != expected_allocation_count ||
            allocation_bytes_delta != expected_bytes ||
            ctx->gpu_workspace_observed_step_count != 0) {
            ctx->gpu_workspace_accounting_valid = false;
            ctx->last_error =
                "regional field drive workspace extension violated setup accounting";
            return FULLMAG_FDM_ERR_INVALID;
        }
        ctx->gpu_workspace_setup_device_allocation_count =
            ctx->gpu_workspace_total_device_allocation_count;
        ctx->gpu_workspace_setup_device_allocation_bytes =
            ctx->gpu_workspace_total_device_allocation_bytes;
    }
    context_note_field_source_revision_change(*ctx);
    fullmag_fdm_commit_operator_residency(*ctx);
    return FULLMAG_FDM_OK;
#else
    (void)handle;
    (void)drives;
    (void)drive_count;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

int fullmag_fdm_backend_set_regional_field_drives_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_regional_field_drive_desc_v1 *drives,
    uint32_t drive_count)
{
    return set_regional_field_drives_impl(handle, drives, drive_count);
}

int fullmag_fdm_backend_set_regional_field_drives_v2(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_regional_field_drive_desc_v2 *drives,
    uint32_t drive_count)
{
    return set_regional_field_drives_impl(handle, drives, drive_count);
}

int fullmag_fdm_backend_set_regional_field_drives_v3(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_regional_field_drive_desc_v3 *drives,
    uint32_t drive_count)
{
    return set_regional_field_drives_impl(handle, drives, drive_count);
}

double fullmag_fdm_time_expression_eval_v1(const double *code, uint64_t len, double t_s) {
    return fullmag_time_expression_eval(code, len, t_s);
}

int fullmag_fdm_backend_set_slonczewski_time_expression_v1(
    fullmag_fdm_backend *handle, const double *program, uint64_t program_words,
    double stage_origin_s, const double *events_s, uint64_t event_count)
{
#if FULLMAG_HAS_CUDA
    if (handle == nullptr) return FULLMAG_FDM_ERR_INVALID;
    auto &ctx = *reinterpret_cast<Context *>(handle);
    const GpuStepTransportAccess step_access(ctx);
    if (!step_access.acquired()) return FULLMAG_FDM_ERR_INVALID;
    if (reject_step_transaction_mutation(ctx, "slonczewski_time_expression_change")) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const bool supported_integrator =
        ctx.integrator == FULLMAG_FDM_INTEGRATOR_HEUN ||
        ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK4 ||
        ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK23 ||
        ctx.integrator == FULLMAG_FDM_INTEGRATOR_DP45;
    if (ctx.has_multilayer_plan_v2 ||
        ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE ||
        !supported_integrator) {
        ctx.last_error =
            "slonczewski_time_expression_unsupported: requires single-grid FP64 (Heun, RK4, RK23, or DP45)";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!ctx.has_slonczewski_stt || ctx.current_time != 0.0 ||
        !std::isfinite(stage_origin_s) || stage_origin_s < 0.0 ||
        fullmag_time_expression_reads_t(program, program_words) < 0 ||
        (event_count > 0 && events_s == nullptr)) {
        ctx.last_error = "invalid Slonczewski time expression binding";
        return FULLMAG_FDM_ERR_INVALID;
    }
    for (uint64_t index = 0; index < event_count; ++index) {
        if (!std::isfinite(events_s[index]) || events_s[index] < 0.0 ||
            (index > 0 && events_s[index] <= events_s[index - 1])) {
            ctx.last_error = "invalid Slonczewski time expression event schedule";
            return FULLMAG_FDM_ERR_INVALID;
        }
    }
    ctx.slonczewski_time_origin_s = stage_origin_s;
    ctx.slonczewski_time_program.assign(program, program + program_words);
    ctx.slonczewski_time_events_s.clear();
    if (event_count > 0) {
        ctx.slonczewski_time_events_s.assign(events_s, events_s + event_count);
    }
    context_note_field_source_revision_change(ctx);
    context_invalidate_observables(ctx);
    ctx.last_error.clear();
    return FULLMAG_FDM_OK;
#else
    (void)handle; (void)program; (void)program_words;
    (void)stage_origin_s; (void)events_s; (void)event_count;
    return FULLMAG_FDM_ERR_CUDA;
#endif
}

/* ── Error ── */

const char *fullmag_fdm_backend_last_error(fullmag_fdm_backend *handle) {
    if (!handle) {
        return g_thread_last_create_error.empty()
            ? "null handle"
            : g_thread_last_create_error.c_str();
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    return ctx->last_error.empty() ? nullptr : ctx->last_error.c_str();
#else
    return "CUDA backend not compiled";
#endif
}

/* ── Destroy ── */

void fullmag_fdm_backend_destroy(fullmag_fdm_backend *handle) {
    if (!handle) return;
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (ctx->gpu_transport_rhs.active) {
        (void)context_unbind_gpu_transport_rhs(*ctx);
        // Import failure can be reported after an authenticated detach. Keep
        // the Context alive only while transport still owns its buffers.
        if (ctx->gpu_transport_rhs.active) return;
    }
    context_free_device(*ctx);
    delete ctx;
#endif
}

/* ── Append-only FDM Elastodynamics, Floquet 1D & CPU HPC ABI v1 ── */

namespace {

int validate_elastodynamics_desc_v1(
    const fullmag_fdm_elastodynamics_desc_v1 *desc)
{
    if (desc == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (desc->abi_version != FULLMAG_FDM_ELASTODYNAMICS_ABI_V1 ||
        desc->struct_size != sizeof(fullmag_fdm_elastodynamics_desc_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    if ((desc->material_count > 0 && desc->materials == nullptr) ||
        (desc->cell_count > 0 &&
         (desc->domain_mask == nullptr || desc->material_id == nullptr)) ||
        (desc->boundary_condition_count > 0 &&
         desc->boundary_conditions == nullptr) ||
        (desc->acoustic_drive_count > 0 &&
         desc->acoustic_drives == nullptr)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int validate_mech_checkpoint_v1(
    const fullmag_fdm_mech_checkpoint_v1 *ckpt)
{
    if (ckpt == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ckpt->abi_version != FULLMAG_FDM_ELASTODYNAMICS_ABI_V1 ||
        ckpt->struct_size != sizeof(fullmag_fdm_mech_checkpoint_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    if ((ckpt->pitched_element_count > 0 &&
         (ckpt->u_xyz_host == nullptr || ckpt->v_xyz_host == nullptr)) ||
        (ckpt->pml_psi_bytes > 0 && ckpt->pml_psi_host == nullptr)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int validate_v21_physics_desc_v1(
    const fullmag_fdm_elastodynamics_v21_physics_desc_v1 *desc)
{
    if (desc == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (desc->abi_version != FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1 ||
        desc->struct_size != sizeof(fullmag_fdm_elastodynamics_v21_physics_desc_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    if (desc->use_mixed_up_incompressible > 1u) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    for (uint32_t i = 0; i < desc->material_count; ++i) {
        const bool barnett = desc->mat_include_barnett_gyromagnetic != nullptr &&
                             desc->mat_include_barnett_gyromagnetic[i] != 0u;
        const bool shape = desc->mat_include_shape_rotation != nullptr &&
                           desc->mat_include_shape_rotation[i] != 0u;
        if (shape && desc->mat_shape_normal_xyz != nullptr) {
            const double nx = desc->mat_shape_normal_xyz[3u * i + 0u];
            const double ny = desc->mat_shape_normal_xyz[3u * i + 1u];
            const double nz = desc->mat_shape_normal_xyz[3u * i + 2u];
            const double n2 = nx * nx + ny * ny + nz * nz;
            if (!std::isfinite(nx) || !std::isfinite(ny) || !std::isfinite(nz) ||
                !std::isfinite(n2) || n2 <= 1.0e-24) {
                return FULLMAG_FDM_ERR_INVALID;
            }
        }
        if (desc->mat_gamma0_m_a_s != nullptr) {
            const double g0 = desc->mat_gamma0_m_a_s[i];
            if (!std::isfinite(g0) || g0 < 0.0 || (barnett && g0 <= 0.0)) {
                return FULLMAG_FDM_ERR_INVALID;
            }
        }
        if (desc->mat_alpha_llg != nullptr) {
            const double a = desc->mat_alpha_llg[i];
            if (!std::isfinite(a) || a < 0.0) {
                return FULLMAG_FDM_ERR_INVALID;
            }
        }
    }
    return FULLMAG_FDM_OK;
}

int validate_spectral_v21_desc_v1(
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21)
{
    if (v21 == nullptr) {
        return FULLMAG_FDM_OK;
    }
    if (v21->abi_version != FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1 ||
        v21->struct_size != sizeof(fullmag_fdm_spectral_v21_physics_desc_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    if (v21->entry_count > 0u && v21->include_shape_rotation != nullptr &&
        v21->shape_normal_xyz != nullptr) {
        for (uint32_t i = 0; i < v21->entry_count; ++i) {
            if (v21->include_shape_rotation[i] == 0u) {
                continue;
            }
            const double nx = v21->shape_normal_xyz[3u * i + 0u];
            const double ny = v21->shape_normal_xyz[3u * i + 1u];
            const double nz = v21->shape_normal_xyz[3u * i + 2u];
            const double n2 = nx * nx + ny * ny + nz * nz;
            if (!std::isfinite(nx) || !std::isfinite(ny) || !std::isfinite(nz) ||
                !std::isfinite(n2) || n2 <= 1.0e-24) {
                return FULLMAG_FDM_ERR_INVALID;
            }
        }
    }
    return FULLMAG_FDM_OK;
}

} // namespace

static bool native_stochastic_stress_required(const fullmag_fdm_elastodynamics_desc_v1 &desc,
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext) {
    const double temperature = ext && ext->temperature_k > 0 ? ext->temperature_k : desc.thermal_temperature_k;
    if (!(temperature > 0) || desc.mode == FULLMAG_FDM_MECH_MODE_PRESCRIBED ||
        desc.mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC || !desc.materials) return false;
    const uint16_t *ids = ext ? ext->material_id_u16 : nullptr;
    if (!ids && !desc.material_id) return false;
    std::vector<uint8_t> stress_bath(desc.material_count, 0);
    bool any = false;
    for (uint32_t j=0; j<desc.material_count; ++j) {
        const bool bath = ext && ext->mat_thermal_bath ? ext->mat_thermal_bath[j] != 0 :
            ((ext && ext->thermal_bath) || desc.thermal_temperature_k > 0);
        if (!bath) continue;
        bool viscous = ext && ext->mat_beta_k && ext->mat_beta_k[j] > 0;
        for (const double value : desc.materials[j].eta_voigt_upper_pas) viscous |= (value != 0.0);
        stress_bath[j] = viscous;
        any |= viscous;
    }
    if (!any) return false;
    for (uint64_t c=0; c<desc.cell_count; ++c) {
        const uint32_t id=ids ? ids[c] : desc.material_id[c];
        if (id && id<=desc.material_count && stress_bath[id-1]) return true;
    }
    return false;
}

static bool valid_magnetic_quadrature(
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext, uint64_t cells)
{
    const auto *q = fullmag::fdm::mel::magnetic_extension(ext);
    if (!q) return true;
    if (!q->cell_offsets || (q->sample_count && !q->samples) || q->sample_count > UINT32_MAX ||
        q->cell_offsets[0] != 0 || q->cell_offsets[cells] != q->sample_count) return false;
    for (uint64_t c = 0; c < cells; ++c)
        if (q->cell_offsets[c] > q->cell_offsets[c+1]) return false;
    for (uint64_t k = 0; k < q->sample_count; ++k) {
        const auto &s = q->samples[k];
        if (!std::isfinite(s.ms) || s.ms < 0 || !std::isfinite(s.cell_weight) ||
            s.cell_weight <= 0 || !std::isfinite(s.ku1) || !std::isfinite(s.kc1)) return false;
        for (int j = 0; j < 3; ++j)
            if (!std::isfinite(s.u_axis[j]) || !std::isfinite(s.c1[j]) ||
                !std::isfinite(s.c2[j]) || !std::isfinite(s.c3[j])) return false;
    }
    return true;
}

int fullmag_fdm_context_set_prescribed_mel_v2(fullmag_fdm_backend *handle,
    uint32_t layer, const double *coefficients, uint64_t count)
{
    if (!handle || !coefficients) return FULLMAG_FDM_ERR_INVALID;
#if FULLMAG_HAS_CUDA
    auto &ctx = *reinterpret_cast<Context *>(handle);
    if (reject_static_probe_mutation(ctx, "set prescribed magnetoelastic deformation")) return FULLMAG_FDM_ERR_INVALID;
    if (!context_upload_prescribed_mel(ctx, layer, coefficients, count)) {
        ctx.last_error = "invalid fixed-deformation coefficient field or CUDA upload failure";
        return FULLMAG_FDM_ERR_INVALID;
    }
    note_mechanical_field_change(ctx);
    return FULLMAG_FDM_OK;
#else
    (void)layer; (void)count;
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_context_bind_elastodynamics_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_elastodynamics_desc_v1 *desc)
{
    return fullmag_fdm_context_bind_elastodynamics_ext_v1(handle, desc, nullptr);
}

int fullmag_fdm_context_bind_elastodynamics_ext_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_elastodynamics_desc_v1 *desc,
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext)
{
    if (handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int desc_status = validate_elastodynamics_desc_v1(desc);
    if (desc_status != FULLMAG_FDM_OK) {
#if FULLMAG_HAS_CUDA
        auto *ctx = reinterpret_cast<Context *>(handle);
        ctx->last_error = desc_status == FULLMAG_FDM_ERR_ABI
            ? "fullmag_fdm_context_bind_elastodynamics_v1 ABI version/size mismatch"
            : "fullmag_fdm_context_bind_elastodynamics_v1 invalid descriptor";
#endif
        return desc_status;
    }
    if (ext != nullptr) {
        if (!valid_magnetic_quadrature(ext, desc->cell_count)) return FULLMAG_FDM_ERR_INVALID;
        if (ext->abi_version != FULLMAG_FDM_ELASTODYNAMICS_ABI_V1 ||
            (ext->struct_size != sizeof(fullmag_fdm_elastodynamics_ext_desc_v1) &&
             ext->struct_size != sizeof(fullmag_fdm_elastodynamics_magnetic_ext_v2))) {
#if FULLMAG_HAS_CUDA
            auto *ctx = reinterpret_cast<Context *>(handle);
            ctx->last_error = "fullmag_fdm_context_bind_elastodynamics_ext_v1 ABI version/size mismatch";
#endif
            return FULLMAG_FDM_ERR_ABI;
        }
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_static_probe_mutation(*ctx, "bind elastodynamics")) return FULLMAG_FDM_ERR_INVALID;
    if (native_stochastic_stress_required(*desc, ext)) {
        ctx->last_error = "fdm_native_kelvin_voigt_thermal_noise_unsupported: native FDM lacks stochastic material stress";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (desc->layout == FULLMAG_FDM_MECH_LAYOUT_LEBEDEV_4GRID) {
        ctx->last_error =
            "fdm_gpu_lebedev4_unsupported: Lebedev4Grid mechanical layout is not supported on fdm_gpu_cuda";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (!ctx->has_multilayer_plan_v2 &&
        (ctx->integrator == FULLMAG_FDM_INTEGRATOR_ABM3 ||
         (ctx->integrator == FULLMAG_FDM_INTEGRATOR_RK4 &&
          ctx->precision == FULLMAG_FDM_PRECISION_SINGLE))) {
        ctx->last_error =
            "fdm_gpu_integrator_elastodynamics_unsupported: bound elastodynamics is not supported for ABM3 or RK4+SINGLE on fdm_gpu_cuda";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (ctx->has_multilayer_plan_v2 &&
        (ctx->precision == FULLMAG_FDM_PRECISION_SINGLE ||
         desc->mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC)) {
        ctx->last_error =
            "fdm_gpu_multilayer_elastodynamics_lane_unsupported: multilayer GPU elastodynamics supports FP64 quasistatic relaxation only";
        return FULLMAG_FDM_ERR_UNSUPPORTED;
    }
    if (!elastodynamics::elasto_bind_workspace_ext_c(*ctx, *desc, ext)) {
        if (ctx->last_error.empty()) {
            ctx->last_error = "fullmag_fdm_context_bind_elastodynamics_v1 workspace setup failed";
        }
        if (ctx->last_error.find("unsupported") != std::string::npos) {
            return FULLMAG_FDM_ERR_UNSUPPORTED;
        }
        return FULLMAG_FDM_ERR_CUDA;
    }
    note_mechanical_field_change(*ctx);
    return FULLMAG_FDM_OK;
#else
    (void)ext;
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_context_set_elastodynamics_v21_physics_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_elastodynamics_v21_physics_desc_v1 *desc)
{
    if (handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int status = validate_v21_physics_desc_v1(desc);
    if (status != FULLMAG_FDM_OK) {
#if FULLMAG_HAS_CUDA
        auto *ctx = reinterpret_cast<Context *>(handle);
        ctx->last_error = status == FULLMAG_FDM_ERR_ABI
            ? "fullmag_fdm_context_set_elastodynamics_v21_physics_v1 ABI version/size mismatch"
            : "fullmag_fdm_context_set_elastodynamics_v21_physics_v1 invalid v2.1 physics descriptor";
#endif
        return status;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!elastodynamics::elasto_set_v21_physics_c(*ctx, *desc)) {
        if (ctx->last_error.empty()) {
            ctx->last_error = "fullmag_fdm_context_set_elastodynamics_v21_physics_v1 failed";
        }
        if (ctx->last_error.find("unsupported") != std::string::npos) {
            return FULLMAG_FDM_ERR_UNSUPPORTED;
        }
        return FULLMAG_FDM_ERR_CUDA;
    }
    note_mechanical_field_change(*ctx);
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_get_mech_checkpoint_v1(
    const fullmag_fdm_backend *handle,
    fullmag_fdm_mech_checkpoint_v1 *out_ckpt)
{
    if (handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int ckpt_status = validate_mech_checkpoint_v1(out_ckpt);
    if (ckpt_status != FULLMAG_FDM_OK) {
        return ckpt_status;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = const_cast<Context *>(reinterpret_cast<const Context *>(handle));
    return elastodynamics::elasto_get_mech_checkpoint_v1_struct(*ctx, out_ckpt);
#else
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_set_mech_checkpoint_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mech_checkpoint_v1 *ckpt)
{
    if (handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int ckpt_status = validate_mech_checkpoint_v1(ckpt);
    if (ckpt_status != FULLMAG_FDM_OK) {
#if FULLMAG_HAS_CUDA
        auto *ctx = reinterpret_cast<Context *>(handle);
        ctx->last_error = ckpt_status == FULLMAG_FDM_ERR_ABI
            ? "fullmag_fdm_set_mech_checkpoint_v1 ABI version/size mismatch"
            : "fullmag_fdm_set_mech_checkpoint_v1 invalid checkpoint descriptor";
#endif
        return ckpt_status;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_static_probe_mutation(*ctx, "restore a mechanical checkpoint")) return FULLMAG_FDM_ERR_INVALID;
    const int status = elastodynamics::elasto_set_mech_checkpoint_v1_struct(*ctx, ckpt);
    if (status == FULLMAG_FDM_OK) {
        note_mechanical_field_change(*ctx);
    }
    return status;
#else
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_backend_last_quasistatic_load_potential_v1(
    const fullmag_fdm_backend *handle,
    double *out_load_potential_j)
{
    if (!handle || !out_load_potential_j) return FULLMAG_FDM_ERR_INVALID;
#if FULLMAG_HAS_CUDA
    const auto *ctx = reinterpret_cast<const Context *>(handle);
    double value = 0.0;
    if (!elastodynamics::elasto_last_load_potential(*ctx, value) || !std::isfinite(value)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    *out_load_potential_j = value;
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_backend_get_mech_scalars_v1(
    const fullmag_fdm_backend *handle,
    double *out_e_el,
    double *out_e_kin_el,
    double *out_e_mel,
    double *out_residual_norm,
    double *out_max_disp_m,
    double *out_max_strain)
{
    if (handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = const_cast<Context *>(reinterpret_cast<const Context *>(handle));
    double e_el = 0.0, e_kin = 0.0, e_mel = 0.0, res = 0.0, max_u = 0.0, max_e = 0.0;
    const bool success = ctx->prescribed_mel_scratch && !ctx->elasto_ws
        ? context_prescribed_mel_observables(*ctx, 0, nullptr, 0, e_mel)
        : elastodynamics::elasto_get_scalars(*ctx, e_el, e_kin, e_mel, res, max_u, max_e);
    if (!success) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    if (out_e_el) *out_e_el = e_el;
    if (out_e_kin_el) *out_e_kin_el = e_kin;
    if (out_e_mel) *out_e_mel = e_mel;
    if (out_residual_norm) *out_residual_norm = res;
    if (out_max_disp_m) *out_max_disp_m = max_u;
    if (out_max_strain) *out_max_strain = max_e;
    return FULLMAG_FDM_OK;
#else
    (void)out_e_el; (void)out_e_kin_el; (void)out_e_mel;
    (void)out_residual_norm; (void)out_max_disp_m; (void)out_max_strain;
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_backend_copy_mech_field_f64_v1(
    const fullmag_fdm_backend *handle,
    uint32_t field_id,
    double *out_host,
    uint64_t out_len)
{
    if (handle == nullptr || out_host == nullptr || out_len == 0u) {
        return FULLMAG_FDM_ERR_INVALID;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = const_cast<Context *>(reinterpret_cast<const Context *>(handle));
    double ignored = 0.0;
    const bool success = ctx->prescribed_mel_scratch && !ctx->elasto_ws
        ? context_prescribed_mel_observables(*ctx, field_id, out_host, out_len, ignored)
        : elastodynamics::elasto_reconstruct_and_copy_field_f64(*ctx, field_id, out_host, out_len);
    if (!success) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    return FULLMAG_FDM_OK;
#else
    (void)field_id;
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_backend_solve_mech_quasistatic_v1(
    fullmag_fdm_backend *handle,
    double time_s)
{
    if (handle == nullptr || !std::isfinite(time_s)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_static_probe_mutation(*ctx, "solve mechanical equilibrium")) return FULLMAG_FDM_ERR_INVALID;
    note_mechanical_field_change(*ctx);
    // The guard adds the counters for this attempt to the run totals on exit.
    fullmag_fdm_reset_hot_loop_audit(*ctx);
    ReceiptSolverPhaseGuard receipt_solver_phase(*ctx);
    if (ctx->has_multilayer_plan_v2) {
        if (!context_begin_compute_stream_work(*ctx, "fullmag_fdm_backend_solve_mech_quasistatic_v1")) {
            return FULLMAG_FDM_ERR_CUDA;
        }
        const bool ok = elastodynamics::elasto_solve_quasistatic(
            *ctx, time_s, true, context_compute_stream(*ctx));
        if (!context_end_compute_stream_work(*ctx, "fullmag_fdm_backend_solve_mech_quasistatic_v1") || !ok) {
            return FULLMAG_FDM_ERR_CUDA;
        }
        if (cudaStreamSynchronize(context_compute_stream(*ctx)) != cudaSuccess) {
            return FULLMAG_FDM_ERR_CUDA;
        }
        receipt_solver_phase.commit();
        return FULLMAG_FDM_OK;
    }
    if (!elastodynamics::elasto_solve_quasistatic(*ctx, time_s, false, nullptr)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    if (cudaStreamSynchronize(nullptr) != cudaSuccess) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    receipt_solver_phase.commit();
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_context_create_elastic_only_v1(
    uint32_t precision,
    fullmag_fdm_backend **out_handle)
{
    g_thread_last_create_error.clear();
    if (out_handle == nullptr) {
        g_thread_last_create_error = "out_handle must not be null";
        return FULLMAG_FDM_ERR_INVALID;
    }
    *out_handle = nullptr;
    if (precision != FULLMAG_FDM_PRECISION_SINGLE &&
        precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        g_thread_last_create_error = "invalid FDM precision";
        return FULLMAG_FDM_ERR_INVALID;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = new (std::nothrow) Context();
    if (!ctx) {
        g_thread_last_create_error = "failed to allocate FDM CUDA context";
        return FULLMAG_FDM_ERR_CUDA;
    }
    if (!select_cuda_device_if_requested(*ctx) || !apply_cuda_wait_mode_if_requested(*ctx)) {
        g_thread_last_create_error = ctx->last_error.empty()
            ? "failed to select CUDA device or apply wait mode"
            : ctx->last_error;
        delete ctx;
        return FULLMAG_FDM_ERR_CUDA;
    }
    int device_ordinal = -1;
    cudaError_t dev_err = cudaGetDevice(&device_ordinal);
    if (dev_err != cudaSuccess) {
        set_cuda_error(*ctx, "cudaGetDevice", dev_err);
        g_thread_last_create_error = ctx->last_error;
        delete ctx;
        return FULLMAG_FDM_ERR_CUDA;
    }
    fullmag_fdm_set_device_ordinal(*ctx->execution_receipt, device_ordinal);
    ctx->precision = static_cast<fullmag_fdm_precision>(precision);
    ctx->integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    ctx->stats_mode = FULLMAG_FDM_STATS_NONE;
    ctx->nx = 0;
    ctx->ny = 0;
    ctx->nz = 0;
    ctx->cell_count = 0;
    ctx->has_multilayer_plan_v2 = false;
    ctx->enable_exchange = false;
    ctx->enable_demag = false;
    ctx->has_external_field = false;
    ctx->current_time = 0.0;
    *out_handle = reinterpret_cast<fullmag_fdm_backend *>(ctx);
    return FULLMAG_FDM_OK;
#else
    g_thread_last_create_error = "CUDA backend not compiled";
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_backend_step_mech_only_v1(
    fullmag_fdm_backend *handle,
    double start_time_s,
    double dt_s)
{
    if (handle == nullptr || !std::isfinite(start_time_s) || !std::isfinite(dt_s) || dt_s <= 0.0) {
        return FULLMAG_FDM_ERR_INVALID;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (reject_static_probe_mutation(*ctx, "advance mechanical time")) return FULLMAG_FDM_ERR_INVALID;
    if (ctx->elasto_ws == nullptr) {
        ctx->last_error = "fullmag_fdm_backend_step_mech_only_v1 requires bound elastodynamics workspace";
        return FULLMAG_FDM_ERR_INVALID;
    }
    note_mechanical_field_change(*ctx);
    // The guard adds the counters for this attempt to the run totals on exit.
    fullmag_fdm_reset_hot_loop_audit(*ctx);
    ReceiptSolverPhaseGuard receipt_solver_phase(*ctx);
    if (!elastodynamics::elasto_advance_stage_subcycled(*ctx, start_time_s, dt_s, nullptr, nullptr, nullptr)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    ctx->current_time = start_time_s + dt_s;
    if (!elastodynamics::elasto_compute_h_mel_and_energies(*ctx, ctx->current_time, false, nullptr)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    if (cudaStreamSynchronize(nullptr) != cudaSuccess) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    receipt_solver_phase.commit();
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_gpu_mechanics_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_cap)
{
    if (case_name == nullptr || out_json == nullptr || out_cap == 0u) {
        return FULLMAG_FDM_ERR_INVALID;
    }
#if FULLMAG_HAS_CUDA
    std::string json_str;
    std::string err_str;
    if (!elastodynamics::elasto_run_gpu_mechanics_probe(case_name, json_str, err_str)) {
        const size_t n = std::min<size_t>(err_str.size(), static_cast<size_t>(out_cap - 1u));
        std::memcpy(out_json, err_str.data(), n);
        out_json[n] = '\0';
        return FULLMAG_FDM_ERR_CUDA;
    }
    if (json_str.size() + 1u > out_cap) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::memcpy(out_json, json_str.data(), json_str.size() + 1u);
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_solve_floquet_1d_v1(
    const fullmag_fdm_floquet_1d_desc_v1 *desc,
    fullmag_fdm_floquet_1d_result_v1 *out)
{
    if (desc == nullptr || out == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (desc->abi_version != FULLMAG_FDM_ELASTODYNAMICS_ABI_V1 ||
        desc->struct_size != sizeof(fullmag_fdm_floquet_1d_desc_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    const int desc_status = validate_elastodynamics_desc_v1(desc->elastodynamics);
    if (desc_status != FULLMAG_FDM_OK) {
        return desc_status;
    }
    if ((desc->nz_mag > 0 && desc->m0_layers_xyz == nullptr) ||
        (desc->nz_mech > 0 && desc->u0_layers_xyz == nullptr) ||
        (desc->k_point_count > 0 && desc->k_xy_rad_per_m == nullptr)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (out->out_omega_re_rad_s == nullptr ||
        out->out_omega_im_rad_s == nullptr ||
        out->out_hybridization_chi_ph == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_ERR_UNSUPPORTED;
}

struct fullmag_fdm_cpu_hpc_backend {
    fullmag::fdm::cpu::CpuHpcWorkspace ws;
};

int fullmag_fdm_cpu_hpc_backend_create_ext_v1(
    const fullmag_fdm_elastodynamics_desc_v1 *desc,
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext,
    fullmag_fdm_cpu_hpc_backend **out_handle)
{
    if (out_handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    *out_handle = nullptr;
    const int desc_status = validate_elastodynamics_desc_v1(desc);
    if (desc_status != FULLMAG_FDM_OK) {
        return desc_status;
    }
    if (ext != nullptr) {
        if (!valid_magnetic_quadrature(ext, desc->cell_count)) return FULLMAG_FDM_ERR_INVALID;
        if (ext->abi_version != FULLMAG_FDM_ELASTODYNAMICS_ABI_V1 ||
            (ext->struct_size != sizeof(fullmag_fdm_elastodynamics_ext_desc_v1) &&
             ext->struct_size != sizeof(fullmag_fdm_elastodynamics_magnetic_ext_v2))) {
            return FULLMAG_FDM_ERR_ABI;
        }
    }
    if (native_stochastic_stress_required(*desc, ext)) return FULLMAG_FDM_ERR_UNSUPPORTED;
    std::unique_ptr<fullmag_fdm_cpu_hpc_backend> h(new (std::nothrow) fullmag_fdm_cpu_hpc_backend());
    if (!h) {
        return FULLMAG_FDM_ERR_INTERNAL;
    }
    std::string err;
    if (!fullmag::fdm::cpu::cpu_hpc_workspace_init(h->ws, *desc, ext, err)) {
        if (err.find("unsupported") != std::string::npos) {
            return FULLMAG_FDM_ERR_UNSUPPORTED;
        }
        return FULLMAG_FDM_ERR_INVALID;
    }
    *out_handle = h.release();
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_backend_create_v1(
    const fullmag_fdm_elastodynamics_desc_v1 *desc,
    fullmag_fdm_cpu_hpc_backend **out_handle)
{
    return fullmag_fdm_cpu_hpc_backend_create_ext_v1(desc, nullptr, out_handle);
}

int fullmag_fdm_cpu_hpc_solve_quasistatic_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_soa,
    double *out_u_soa,
    double *out_rel_residual)
{
    if (handle == nullptr || m_soa == nullptr ||
        out_u_soa == nullptr || out_rel_residual == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    auto &ws = handle->ws;
    const uint64_t nc = ws.n_cells;
    if (ws.magnetic_sample_count != nc) return FULLMAG_FDM_ERR_INVALID;
    if (!ws.magnetic_offsets.empty())
        for (uint64_t c = 0; c < nc; ++c)
            if (ws.magnetic_offsets[c] != c) return FULLMAG_FDM_ERR_INVALID;
    ws.m_mech_work.resize(3u * nc);
    for (uint64_t c = 0; c < nc; ++c) {
        ws.m_mech_work[3u * c + 0u] = m_soa[0u * nc + c];
        ws.m_mech_work[3u * c + 1u] = m_soa[1u * nc + c];
        ws.m_mech_work[3u * c + 2u] = m_soa[2u * nc + c];
    }
    double rel_res = 0.0;
    std::string err;
    if (!ws.mkl_solver || !ws.mkl_solver->solve_elastic(ws, ws.m_mech_work.data(), 0.0, rel_res, err)) {
        ws.last_error = err;
        return FULLMAG_FDM_ERR_INVALID;
    }
    auto &u_aos = ws.c_api_u_aos;
    if (u_aos.size() != 3u * nc) u_aos.resize(3u * nc, 0.0);
    if (!fullmag::fdm::cpu::cpu_hpc_reconstruct_and_copy_field_f64(
            ws, FULLMAG_FDM_MECH_FIELD_U, u_aos.data(), u_aos.size())) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    for (uint64_t c = 0; c < nc; ++c) {
        out_u_soa[0u * nc + c] = u_aos[3u * c + 0u];
        out_u_soa[1u * nc + c] = u_aos[3u * c + 1u];
        out_u_soa[2u * nc + c] = u_aos[3u * c + 2u];
    }
    *out_rel_residual = rel_res;
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_step_elastodynamics_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_start_soa,
    const double *dm_dt_soa,
    double t0_s,
    double dt_stage_s,
    double *out_h_mel_soa,
    double *out_eta_u)
{
    if (handle == nullptr || m_start_soa == nullptr || dm_dt_soa == nullptr ||
        out_h_mel_soa == nullptr || out_eta_u == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!std::isfinite(t0_s) || !std::isfinite(dt_stage_s) || dt_stage_s <= 0.0) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    auto &ws = handle->ws;
    const uint64_t nc = ws.n_cells;
    if (ws.magnetic_sample_count != nc) return FULLMAG_FDM_ERR_INVALID;
    if (!ws.magnetic_offsets.empty())
        for (uint64_t c = 0; c < nc; ++c)
            if (ws.magnetic_offsets[c] != c) return FULLMAG_FDM_ERR_INVALID;
    auto &m0 = ws.c_api_m0;
    auto &m1 = ws.c_api_m1;
    auto &h_dm0 = ws.c_api_h_dm0;
    auto &h_dm1 = ws.c_api_h_dm1;
    if (m0.size() != 3u * nc) m0.resize(3u * nc, 0.0);
    if (m1.size() != 3u * nc) m1.resize(3u * nc, 0.0);
    if (h_dm0.size() != 3u * nc) h_dm0.resize(3u * nc, 0.0);
    if (h_dm1.size() != 3u * nc) h_dm1.resize(3u * nc, 0.0);
    for (uint64_t c = 0; c < nc; ++c) {
        const double mx = m_start_soa[0u * nc + c];
        const double my = m_start_soa[1u * nc + c];
        const double mz = m_start_soa[2u * nc + c];
        const double hdx = dt_stage_s * dm_dt_soa[0u * nc + c];
        const double hdy = dt_stage_s * dm_dt_soa[1u * nc + c];
        const double hdz = dt_stage_s * dm_dt_soa[2u * nc + c];
        m0[3u * c + 0u] = mx;
        m0[3u * c + 1u] = my;
        m0[3u * c + 2u] = mz;
        h_dm0[3u * c + 0u] = hdx;
        h_dm0[3u * c + 1u] = hdy;
        h_dm0[3u * c + 2u] = hdz;
        double nx_ = mx + hdx;
        double ny_ = my + hdy;
        double nz_ = mz + hdz;
        const double nrm = std::sqrt(nx_ * nx_ + ny_ * ny_ + nz_ * nz_);
        if (nrm > 1.0e-30) { nx_ /= nrm; ny_ /= nrm; nz_ /= nrm; }
        m1[3u * c + 0u] = nx_;
        m1[3u * c + 1u] = ny_;
        m1[3u * c + 2u] = nz_;
        const double dot1 = hdx * nx_ + hdy * ny_ + hdz * nz_;
        h_dm1[3u * c + 0u] = hdx - dot1 * nx_;
        h_dm1[3u * c + 1u] = hdy - dot1 * ny_;
        h_dm1[3u * c + 2u] = hdz - dot1 * nz_;
    }

    /* Save pre-step snapshot -> run frozen-m0 predictor -> run Hermite corrector to measure true eta_u! */
    fullmag::fdm::cpu::cpu_hpc_snapshot_save(ws, ws.snapshot_slot);
    ws.has_snapshot = true;
    if (!fullmag::fdm::cpu::cpu_hpc_advance_stage_subcycled(ws, t0_s, dt_stage_s, m0.data(), m0.data())) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    double eta_u = 0.0;
    if (!fullmag::fdm::cpu::cpu_hpc_advance_hermite_corrector(
            ws, t0_s, dt_stage_s, m0.data(), h_dm0.data(), m1.data(), h_dm1.data(),
            ws.adaptive_u_atol_m, ws.adaptive_u_rtol, eta_u)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (!fullmag::fdm::cpu::cpu_hpc_eval_h_mel_and_energies(ws, m1.data(), t0_s + dt_stage_s, out_h_mel_soa, true)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    *out_eta_u = eta_u;
    return FULLMAG_FDM_OK;
}

void fullmag_fdm_cpu_hpc_backend_destroy_v1(
    fullmag_fdm_cpu_hpc_backend *handle)
{
    delete handle;
}

int fullmag_fdm_cpu_hpc_solve_quasistatic_at_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_mech_aos,
    double time_s,
    double *out_rel_residual)
{
    return fullmag_fdm_cpu_hpc_solve_quasistatic_at_v2(
        handle, m_mech_aos, time_s, out_rel_residual, nullptr);
}

int fullmag_fdm_cpu_hpc_solve_quasistatic_at_v2(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_mech_aos,
    double time_s,
    double *out_rel_residual,
    const char **out_error)
{
    if (out_error != nullptr) *out_error = nullptr;
    if (handle == nullptr || m_mech_aos == nullptr || !std::isfinite(time_s)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    handle->ws.last_error.clear();
    double rel_res = 0.0;
    std::string err;
    if (!handle->ws.mkl_solver ||
        !handle->ws.mkl_solver->solve_elastic(handle->ws, m_mech_aos, time_s, rel_res, err)) {
        handle->ws.last_error = handle->ws.mkl_solver ? err : "MKL PARDISO solver is unavailable";
        if (out_error != nullptr && !handle->ws.last_error.empty()) {
            *out_error = handle->ws.last_error.c_str();
        }
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (out_rel_residual != nullptr) *out_rel_residual = rel_res;
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_advance_stage_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    double t_start_s,
    double dt_stage_s,
    const double *m_start_aos,
    const double *m_end_aos)
{
    if (handle == nullptr || m_start_aos == nullptr || m_end_aos == nullptr ||
        !std::isfinite(t_start_s) || !std::isfinite(dt_stage_s)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return fullmag::fdm::cpu::cpu_hpc_advance_stage_subcycled(
               handle->ws, t_start_s, dt_stage_s, m_start_aos, m_end_aos)
               ? FULLMAG_FDM_OK
               : FULLMAG_FDM_ERR_INVALID;
}

int fullmag_fdm_cpu_hpc_advance_hermite_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    double t_start_s,
    double h_step_s,
    const double *m0_aos,
    const double *h_dm0_aos,
    const double *m1_aos,
    const double *h_dm1_aos,
    double atol_u,
    double rtol_u,
    double *out_eta_u)
{
    if (handle == nullptr || m0_aos == nullptr || h_dm0_aos == nullptr ||
        m1_aos == nullptr || h_dm1_aos == nullptr || out_eta_u == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return fullmag::fdm::cpu::cpu_hpc_advance_hermite_corrector(
               handle->ws, t_start_s, h_step_s, m0_aos, h_dm0_aos, m1_aos, h_dm1_aos,
               atol_u, rtol_u, *out_eta_u)
               ? FULLMAG_FDM_OK
               : FULLMAG_FDM_ERR_INVALID;
}

int fullmag_fdm_cpu_hpc_advance_hermite_stages_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    double t_start_s,
    double h_step_s,
    const double *stage_nodes,
    uint32_t stage_node_count,
    const double *m0_aos,
    const double *h_dm0_aos,
    const double *m1_aos,
    const double *h_dm1_aos,
    double atol_u,
    double rtol_u,
    double *out_eta_u)
{
    if (handle == nullptr || stage_nodes == nullptr || stage_node_count < 2u ||
        m0_aos == nullptr || h_dm0_aos == nullptr ||
        m1_aos == nullptr || h_dm1_aos == nullptr || out_eta_u == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return fullmag::fdm::cpu::cpu_hpc_advance_hermite_corrector_on_stages(
               handle->ws, t_start_s, h_step_s, stage_nodes, stage_node_count,
               m0_aos, h_dm0_aos, m1_aos, h_dm1_aos, atol_u, rtol_u, *out_eta_u)
               ? FULLMAG_FDM_OK
               : FULLMAG_FDM_ERR_INVALID;
}

int fullmag_fdm_cpu_hpc_eval_h_mel_and_energies_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_mech_aos,
    double time_s,
    double *out_h_mel_aos,
    double *out_e_el,
    double *out_e_kin_el,
    double *out_e_mel,
    double *out_residual_norm,
    double *out_max_disp_m,
    double *out_max_strain)
{
    if (handle == nullptr || m_mech_aos == nullptr || !std::isfinite(time_s)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    auto &ws = handle->ws;
    if (!fullmag::fdm::cpu::cpu_hpc_eval_h_mel_and_energies(ws, m_mech_aos, time_s, nullptr, true)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (out_h_mel_aos != nullptr) {
        std::memcpy(out_h_mel_aos, ws.cell_h_mel_mech.data(),
                    ws.cell_h_mel_mech.size() * sizeof(double));
    }
    if (out_e_el != nullptr) *out_e_el = ws.last_e_el;
    if (out_e_kin_el != nullptr) *out_e_kin_el = ws.last_e_kin_el;
    if (out_e_mel != nullptr) *out_e_mel = ws.last_e_mel;
    if (out_residual_norm != nullptr) *out_residual_norm = ws.last_residual_norm;
    if (out_max_disp_m != nullptr) *out_max_disp_m = ws.last_max_disp_m;
    if (out_max_strain != nullptr) *out_max_strain = ws.last_max_strain;
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_snapshot_save_v1(
    fullmag_fdm_cpu_hpc_backend *handle)
{
    if (handle == nullptr) return FULLMAG_FDM_ERR_INVALID;
    fullmag::fdm::cpu::cpu_hpc_snapshot_save(handle->ws, handle->ws.snapshot_slot);
    handle->ws.has_snapshot = true;
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_snapshot_restore_v1(
    fullmag_fdm_cpu_hpc_backend *handle)
{
    if (handle == nullptr || !handle->ws.has_snapshot) return FULLMAG_FDM_ERR_INVALID;
    fullmag::fdm::cpu::cpu_hpc_snapshot_restore(handle->ws, handle->ws.snapshot_slot);
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_quasistatic_load_potential_j_v1(
    const fullmag_fdm_cpu_hpc_backend *handle, double *out_load_potential_j)
{
    if (!handle || !out_load_potential_j) return FULLMAG_FDM_ERR_INVALID;
    return fullmag::fdm::cpu::cpu_hpc_quasistatic_load_potential_j(
               handle->ws, *out_load_potential_j)
        ? FULLMAG_FDM_OK
        : FULLMAG_FDM_ERR_INVALID;
}

int fullmag_fdm_cpu_hpc_copy_mech_field_f64_v1(
    const fullmag_fdm_cpu_hpc_backend *handle,
    uint32_t field_id,
    double *out_host,
    uint64_t out_len)
{
    if (handle == nullptr || out_host == nullptr) return FULLMAG_FDM_ERR_INVALID;
    return fullmag::fdm::cpu::cpu_hpc_reconstruct_and_copy_field_f64(
               handle->ws, field_id, out_host, out_len)
               ? FULLMAG_FDM_OK
               : FULLMAG_FDM_ERR_INVALID;
}

int fullmag_fdm_cpu_hpc_get_runtime_info_v1(
    const fullmag_fdm_cpu_hpc_backend *handle,
    char *out_json,
    uint64_t out_cap)
{
    if (handle == nullptr || out_json == nullptr || out_cap == 0u) return FULLMAG_FDM_ERR_INVALID;
    const std::string info = fullmag::fdm::cpu::cpu_hpc_format_runtime_info_json(handle->ws);
    if (info.size() + 1u > out_cap) return FULLMAG_FDM_ERR_INVALID;
    std::memcpy(out_json, info.data(), info.size() + 1u);
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_run_mpi_parity_check_v1(
    const fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_mech_aos,
    uint32_t n_steps,
    double dt_sub_s,
    char *out_json,
    uint64_t out_cap)
{
    if (handle == nullptr || m_mech_aos == nullptr || out_json == nullptr || out_cap == 0u) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const auto &ws = handle->ws;
    std::vector<double> m_vec(m_mech_aos, m_mech_aos + static_cast<size_t>(3u * ws.magnetic_sample_count));
    fullmag::fdm::cpu::MpiHaloParityMetrics pm{};
    std::string err;
    const double dt = (dt_sub_s > 0.0) ? dt_sub_s : (0.5 * ws.dt_mech_s);
    if (!fullmag::fdm::cpu::MpiCartesianColumnHalo::run_distributed_parity_check(
            ws, m_vec, static_cast<int>(std::max(n_steps, 1u)), dt, pm, err)) {
        const size_t n = std::min<size_t>(err.size(), static_cast<size_t>(out_cap - 1u));
        std::memcpy(out_json, err.data(), n);
        out_json[n] = '\0';
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{\"mpi_ranks\":" << pm.mpi_ranks
        << ",\"mpi_grid\":[" << pm.mpi_grid[0] << "," << pm.mpi_grid[1] << "," << pm.mpi_grid[2] << "]"
        << ",\"halo_width\":" << pm.halo_width
        << ",\"global_n_dof\":" << pm.global_n_dof
        << ",\"sum_owned_dofs\":" << pm.sum_owned_dofs
        << ",\"global_active_cells\":" << pm.global_active_cells
        << ",\"sum_owned_cells\":" << pm.sum_owned_cells
        << ",\"min_interior_cells_per_rank\":" << pm.min_interior_cells_per_rank
        << ",\"min_theta_c_interface\":" << pm.min_theta_c_interface
        << ",\"rel_u_diff\":" << pm.rel_u_diff
        << ",\"rel_v_diff\":" << pm.rel_v_diff
        << ",\"rel_e_el_diff\":" << pm.rel_e_el_diff
        << ",\"rel_e_kin_diff\":" << pm.rel_e_kin_diff
        << ",\"rel_e_mel_diff\":" << pm.rel_e_mel_diff
        << ",\"rel_residual_diff\":" << pm.rel_residual_diff
        << ",\"rel_force_balance_diff\":" << pm.rel_force_balance_diff
        << "}";
    const std::string s = oss.str();
    if (s.size() + 1u > out_cap) return FULLMAG_FDM_ERR_INVALID;
    std::memcpy(out_json, s.data(), s.size() + 1u);
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_cap)
{
    if (case_name == nullptr || out_json == nullptr || out_cap == 0u) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::string json_str, err_str;
    if (!fullmag::fdm::cpu::cpu_hpc_run_probe(case_name, json_str, err_str)) {
        const size_t n = std::min<size_t>(err_str.size(), static_cast<size_t>(out_cap - 1u));
        std::memcpy(out_json, err_str.data(), n);
        out_json[n] = '\0';
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (json_str.size() + 1u > out_cap) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::memcpy(out_json, json_str.data(), json_str.size() + 1u);
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_solve_floquet_1d_ext_v1(
    const fullmag_fdm_floquet_1d_ext_desc_v1 *desc,
    fullmag_fdm_floquet_1d_ext_result_v1 *out,
    char *err_buf,
    uint64_t err_cap)
{
    if (desc == nullptr || out == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::string err_str;
    if (!fullmag::fdm::spectral::solve_floquet_1d_ext(*desc, *out, err_str)) {
        if (err_buf != nullptr && err_cap > 0u) {
            const size_t n = std::min<size_t>(err_str.size(), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, err_str.data(), n);
            err_buf[n] = '\0';
        }
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_solve_harmonic_balance_3d_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    char *err_buf,
    uint64_t err_cap)
{
    return fullmag_fdm_solve_harmonic_balance_3d_fields_v1(desc, out, nullptr, 0, err_buf, err_cap);
}

int fullmag_fdm_solve_harmonic_balance_3d_fields_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    double *out_u_cell_re_im,
    uint64_t u_double_count,
    char *err_buf,
    uint64_t err_cap)
{
    return fullmag_fdm_solve_harmonic_balance_3d_tensors_v1(desc, out, out_u_cell_re_im, u_double_count,
                                                          nullptr, nullptr, 0, err_buf, err_cap);
}

int fullmag_fdm_solve_harmonic_balance_3d_tensors_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count,
    char *err_buf, uint64_t err_cap)
{
    if (desc == nullptr || out == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::string err_str;
    if (!fullmag::fdm::spectral::solve_harmonic_balance_3d(*desc, *out, err_str, out_u_cell_re_im, u_double_count,
            out_strain, out_stress, tensor_double_count)) {
        if (err_buf != nullptr && err_cap > 0u) {
            const size_t n = std::min<size_t>(err_str.size(), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, err_str.data(), n);
            err_buf[n] = '\0';
        }
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_spectral_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_cap)
{
    if (case_name == nullptr || out_json == nullptr || out_cap == 0u) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::string json_str, err_str;
    if (!fullmag::fdm::spectral::run_fdm_spectral_probe(case_name, json_str, err_str)) {
        const size_t n = std::min<size_t>(err_str.size(), static_cast<size_t>(out_cap - 1u));
        std::memcpy(out_json, err_str.data(), n);
        out_json[n] = '\0';
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (json_str.size() + 1u > out_cap) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::memcpy(out_json, json_str.data(), json_str.size() + 1u);
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_set_v21_physics_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const fullmag_fdm_elastodynamics_v21_physics_desc_v1 *desc)
{
    if (handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int status = validate_v21_physics_desc_v1(desc);
    if (status != FULLMAG_FDM_OK) {
        return status;
    }
    std::string err;
    if (!fullmag::fdm::cpu::cpu_hpc_set_v21_physics(handle->ws, *desc, err)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_set_dm_dt_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *dm_dt_mech_aos,
    uint64_t len)
{
    if (handle == nullptr || (len > 0u && dm_dt_mech_aos == nullptr)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    std::string err;
    if (!fullmag::fdm::cpu::cpu_hpc_set_dm_dt(handle->ws, dm_dt_mech_aos, len, err)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_solve_floquet_1d_v21_v1(
    const fullmag_fdm_floquet_1d_ext_desc_v1 *desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    fullmag_fdm_floquet_1d_ext_result_v1 *out,
    char *err_buf, uint64_t err_cap)
{
    if (desc == nullptr || out == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int v21_status = validate_spectral_v21_desc_v1(v21);
    if (v21_status != FULLMAG_FDM_OK) {
        if (err_buf != nullptr && err_cap > 0u) {
            const char *msg = v21_status == FULLMAG_FDM_ERR_ABI
                ? "fullmag_fdm_solve_floquet_1d_v21_v1 ABI version/size mismatch"
                : "fullmag_fdm_solve_floquet_1d_v21_v1 invalid v2.1 spectral descriptor";
            const size_t n = std::min<size_t>(std::strlen(msg), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, msg, n);
            err_buf[n] = '\0';
        }
        return v21_status;
    }
    std::string err_str;
    if (!fullmag::fdm::spectral::solve_floquet_1d_v21(*desc, v21, *out, err_str)) {
        if (err_buf != nullptr && err_cap > 0u) {
            const size_t n = std::min<size_t>(err_str.size(), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, err_str.data(), n);
            err_buf[n] = '\0';
        }
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_solve_harmonic_balance_3d_v21_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count,
    char *err_buf, uint64_t err_cap)
{
    if (desc == nullptr || out == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int v21_status = validate_spectral_v21_desc_v1(v21);
    if (v21_status != FULLMAG_FDM_OK) {
        if (err_buf != nullptr && err_cap > 0u) {
            const char *msg = v21_status == FULLMAG_FDM_ERR_ABI
                ? "fullmag_fdm_solve_harmonic_balance_3d_v21_v1 ABI version/size mismatch"
                : "fullmag_fdm_solve_harmonic_balance_3d_v21_v1 invalid v2.1 spectral descriptor";
            const size_t n = std::min<size_t>(std::strlen(msg), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, msg, n);
            err_buf[n] = '\0';
        }
        return v21_status;
    }
    std::string err_str;
    if (!fullmag::fdm::spectral::solve_harmonic_balance_3d_v21(
            *desc, v21, *out, err_str, out_u_cell_re_im, u_double_count,
            out_strain, out_stress, tensor_double_count)) {
        if (err_buf != nullptr && err_cap > 0u) {
            const size_t n = std::min<size_t>(err_str.size(), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, err_str.data(), n);
            err_buf[n] = '\0';
        }
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

namespace {

int validate_v22_schoenberg_interfaces_v1(
    const fullmag_fdm_schoenberg_interface_v1 *interfaces,
    uint64_t interface_count)
{
    if (interface_count > 0u && interfaces == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    for (uint64_t i = 0; i < interface_count; ++i) {
        const auto &iface = interfaces[i];
        if (iface.material_id_a == 0u || iface.material_id_b == 0u ||
            iface.material_id_a == iface.material_id_b) {
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (iface.axis > 2u && iface.axis != UINT32_MAX) {
            return FULLMAG_FDM_ERR_INVALID;
        }
        for (int c = 0; c < 3; ++c) {
            if (!std::isfinite(iface.k_principal_pa_per_m[c]) ||
                !(iface.k_principal_pa_per_m[c] > 0.0) ||
                !std::isfinite(iface.d_principal_pa_s_per_m[c]) ||
                iface.d_principal_pa_s_per_m[c] < 0.0 ||
                !std::isfinite(iface.normal_lab[c]) ||
                !std::isfinite(iface.tangent1_lab[c]) ||
                !std::isfinite(iface.tangent2_lab[c])) {
                return FULLMAG_FDM_ERR_INVALID;
            }
        }
        for (int c = 0; c < 6; ++c) {
            if (!std::isfinite(iface.k_lab_upper6_pa_per_m[c]) ||
                !std::isfinite(iface.d_lab_upper6_pa_s_per_m[c])) {
                return FULLMAG_FDM_ERR_INVALID;
            }
        }
    }
    return FULLMAG_FDM_OK;
}

int validate_v22_desc_v1(const fullmag_fdm_elastodynamics_v22_desc_v1 *desc)
{
    if (desc == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (desc->abi_version != FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 ||
        desc->struct_size != sizeof(fullmag_fdm_elastodynamics_v22_desc_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    if (desc->kinematics > FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (desc->kinematics == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
        if (desc->newton_max_iterations == 0u || desc->load_steps == 0u ||
            !std::isfinite(desc->newton_rtol) || !(desc->newton_rtol > 0.0) ||
            !std::isfinite(desc->newton_atol) || desc->newton_atol < 0.0) {
            return FULLMAG_FDM_ERR_INVALID;
        }
    }
    if (desc->material_count > 0u) {
        if (desc->mat_kinematics != nullptr) {
            for (uint32_t i = 0; i < desc->material_count; ++i) {
                if (desc->mat_kinematics[i] > FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
                    return FULLMAG_FDM_ERR_INVALID;
                }
            }
        }
        if (desc->mat_constitutive_model != nullptr) {
            for (uint32_t i = 0; i < desc->material_count; ++i) {
                if (desc->mat_constitutive_model[i] > FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN) {
                    return FULLMAG_FDM_ERR_INVALID;
                }
            }
        }
    }
    return validate_v22_schoenberg_interfaces_v1(desc->interfaces, desc->interface_count);
}

int validate_spectral_v22_interfaces_desc_v1(
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22)
{
    if (v22 == nullptr) {
        return FULLMAG_FDM_OK;
    }
    if (v22->abi_version != FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 ||
        v22->struct_size != sizeof(fullmag_fdm_spectral_v22_interfaces_desc_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    return validate_v22_schoenberg_interfaces_v1(v22->interfaces, v22->interface_count);
}

int validate_piezo_desc_v1(const fullmag_fdm_piezo_desc_v1 *desc) {
    if (desc == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (desc->abi_version != FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 ||
        desc->struct_size != sizeof(fullmag_fdm_piezo_desc_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    if (desc->material_count > 0u && desc->materials == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (desc->electric_bc_count > 0u && desc->electric_bcs == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (desc->env_table_len > 0u &&
        (desc->env_times_s == nullptr || desc->env_values == nullptr)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int validate_floquet_1d_piezo_desc_v1(
    const fullmag_fdm_floquet_1d_piezo_desc_v1 *piezo)
{
    if (piezo == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (piezo->abi_version != FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 ||
        piezo->struct_size != sizeof(fullmag_fdm_floquet_1d_piezo_desc_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    if (piezo->layer_count > 0u && piezo->layers == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

void write_fdm_piezo_err(char *err_buf, uint64_t err_cap, const char *msg) {
    if (err_buf != nullptr && err_cap > 0u && msg != nullptr) {
        const size_t n = std::min<size_t>(std::strlen(msg), static_cast<size_t>(err_cap - 1u));
        std::memcpy(err_buf, msg, n);
        err_buf[n] = '\0';
    }
}

} // namespace

/* ── Track B2 (v2.2) Append-Only FDM Mechanics C ABI Entrypoints ── */

int fullmag_fdm_context_set_elastodynamics_v22_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_elastodynamics_v22_desc_v1 *desc)
{
    if (handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int status = validate_v22_desc_v1(desc);
    if (status != FULLMAG_FDM_OK) {
#if FULLMAG_HAS_CUDA
        auto *ctx = reinterpret_cast<Context *>(handle);
        ctx->last_error = status == FULLMAG_FDM_ERR_ABI
            ? "fullmag_fdm_context_set_elastodynamics_v22_v1 ABI version/size mismatch"
            : "fullmag_fdm_context_set_elastodynamics_v22_v1 invalid v2.2 descriptor";
#endif
        return status;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!elastodynamics::elasto_set_v22_c(*ctx, *desc)) {
        if (ctx->last_error.empty()) {
            ctx->last_error = "fullmag_fdm_context_set_elastodynamics_v22_v1 failed";
        }
        if (ctx->last_error.find("unsupported") != std::string::npos) {
            return FULLMAG_FDM_ERR_UNSUPPORTED;
        }
        return FULLMAG_FDM_ERR_CUDA;
    }
    note_mechanical_field_change(*ctx);
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_context_get_elastodynamics_v22_telemetry_v1(
    const fullmag_fdm_backend *handle,
    fullmag_fdm_elastodynamics_v22_telemetry_v1 *out_telemetry)
{
    if (handle == nullptr || out_telemetry == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (out_telemetry->abi_version != FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 ||
        out_telemetry->struct_size != sizeof(fullmag_fdm_elastodynamics_v22_telemetry_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
#if FULLMAG_HAS_CUDA
    const auto *ctx = reinterpret_cast<const Context *>(handle);
    if (!elastodynamics::elasto_get_v22_telemetry_c(*ctx, *out_telemetry)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
#else
    *out_telemetry = {};
    out_telemetry->abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
    out_telemetry->struct_size =
        static_cast<uint32_t>(sizeof(fullmag_fdm_elastodynamics_v22_telemetry_v1));
    out_telemetry->min_deformation_jacobian = 1.0;
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_cpu_hpc_set_v22_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const fullmag_fdm_elastodynamics_v22_desc_v1 *desc)
{
    if (handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int status = validate_v22_desc_v1(desc);
    if (status != FULLMAG_FDM_OK) {
        return status;
    }
    std::string err;
    if (!fullmag::fdm::cpu::cpu_hpc_set_v22(handle->ws, *desc, err)) {
        handle->ws.last_error = err;
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_cpu_hpc_get_v22_telemetry_v1(
    const fullmag_fdm_cpu_hpc_backend *handle,
    fullmag_fdm_elastodynamics_v22_telemetry_v1 *out_telemetry)
{
    if (handle == nullptr || out_telemetry == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (out_telemetry->abi_version != FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 ||
        out_telemetry->struct_size != sizeof(fullmag_fdm_elastodynamics_v22_telemetry_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    fullmag::fdm::cpu::cpu_hpc_get_v22_telemetry(handle->ws, *out_telemetry);
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_solve_floquet_1d_v22_v1(
    const fullmag_fdm_floquet_1d_ext_desc_v1 *desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    fullmag_fdm_floquet_1d_ext_result_v1 *out,
    char *err_buf, uint64_t err_cap)
{
    if (desc == nullptr || out == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int v21_status = validate_spectral_v21_desc_v1(v21);
    if (v21_status != FULLMAG_FDM_OK) {
        if (err_buf != nullptr && err_cap > 0u) {
            const char *msg = v21_status == FULLMAG_FDM_ERR_ABI
                ? "fullmag_fdm_solve_floquet_1d_v22_v1 ABI version/size mismatch (v21)"
                : "fullmag_fdm_solve_floquet_1d_v22_v1 invalid v2.1 spectral descriptor";
            const size_t n = std::min<size_t>(std::strlen(msg), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, msg, n);
            err_buf[n] = '\0';
        }
        return v21_status;
    }
    const int v22_status = validate_spectral_v22_interfaces_desc_v1(v22);
    if (v22_status != FULLMAG_FDM_OK) {
        if (err_buf != nullptr && err_cap > 0u) {
            const char *msg = v22_status == FULLMAG_FDM_ERR_ABI
                ? "fullmag_fdm_solve_floquet_1d_v22_v1 ABI version/size mismatch (v22)"
                : "fullmag_fdm_solve_floquet_1d_v22_v1 invalid v2.2 spectral descriptor";
            const size_t n = std::min<size_t>(std::strlen(msg), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, msg, n);
            err_buf[n] = '\0';
        }
        return v22_status;
    }
    std::string err_str;
    if (!fullmag::fdm::spectral::solve_floquet_1d_v22(*desc, v21, v22, *out, err_str)) {
        if (err_buf != nullptr && err_cap > 0u) {
            const size_t n = std::min<size_t>(err_str.size(), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, err_str.data(), n);
            err_buf[n] = '\0';
        }
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_solve_harmonic_balance_3d_v22_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count,
    char *err_buf, uint64_t err_cap)
{
    if (desc == nullptr || out == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int v21_status = validate_spectral_v21_desc_v1(v21);
    if (v21_status != FULLMAG_FDM_OK) {
        if (err_buf != nullptr && err_cap > 0u) {
            const char *msg = v21_status == FULLMAG_FDM_ERR_ABI
                ? "fullmag_fdm_solve_harmonic_balance_3d_v22_v1 ABI version/size mismatch (v21)"
                : "fullmag_fdm_solve_harmonic_balance_3d_v22_v1 invalid v2.1 spectral descriptor";
            const size_t n = std::min<size_t>(std::strlen(msg), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, msg, n);
            err_buf[n] = '\0';
        }
        return v21_status;
    }
    const int v22_status = validate_spectral_v22_interfaces_desc_v1(v22);
    if (v22_status != FULLMAG_FDM_OK) {
        if (err_buf != nullptr && err_cap > 0u) {
            const char *msg = v22_status == FULLMAG_FDM_ERR_ABI
                ? "fullmag_fdm_solve_harmonic_balance_3d_v22_v1 ABI version/size mismatch (v22)"
                : "fullmag_fdm_solve_harmonic_balance_3d_v22_v1 invalid v2.2 spectral descriptor";
            const size_t n = std::min<size_t>(std::strlen(msg), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, msg, n);
            err_buf[n] = '\0';
        }
        return v22_status;
    }
    std::string err_str;
    if (!fullmag::fdm::spectral::solve_harmonic_balance_3d_v22(
            *desc, v21, v22, *out, err_str, out_u_cell_re_im, u_double_count,
            out_strain, out_stress, tensor_double_count)) {
        if (err_buf != nullptr && err_cap > 0u) {
            const size_t n = std::min<size_t>(err_str.size(), static_cast<size_t>(err_cap - 1u));
            std::memcpy(err_buf, err_str.data(), n);
            err_buf[n] = '\0';
        }
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

/* ── Track B1 (Piezo SAW G12) Append-Only FDM Piezoelectric C ABI Entrypoints ── */

int fullmag_fdm_context_set_piezo_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_piezo_desc_v1 *desc)
{
    if (handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int status = validate_piezo_desc_v1(desc);
    if (status != FULLMAG_FDM_OK) {
#if FULLMAG_HAS_CUDA
        auto *ctx = reinterpret_cast<Context *>(handle);
        ctx->last_error = status == FULLMAG_FDM_ERR_ABI
            ? "fullmag_fdm_context_set_piezo_v1 ABI version/size mismatch"
            : "fullmag_fdm_context_set_piezo_v1 invalid piezo descriptor";
#endif
        return status;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = reinterpret_cast<Context *>(handle);
    if (!elastodynamics::elasto_set_piezo_v1(*ctx, *desc)) {
        if (ctx->last_error.empty()) {
            ctx->last_error = "fullmag_fdm_context_set_piezo_v1 failed";
        }
        if (ctx->last_error.find("unsupported") != std::string::npos ||
            ctx->last_error.find("piezoelectric_requires_fp64_double") != std::string::npos) {
            return FULLMAG_FDM_ERR_UNSUPPORTED;
        }
        return FULLMAG_FDM_ERR_CUDA;
    }
    note_mechanical_field_change(*ctx);
    return FULLMAG_FDM_OK;
#else
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_cpu_hpc_set_piezo_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const fullmag_fdm_piezo_desc_v1 *desc)
{
    if (handle == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int status = validate_piezo_desc_v1(desc);
    if (status != FULLMAG_FDM_OK) {
        return status;
    }
    std::string err;
    if (!fullmag::fdm::cpu::cpu_hpc_set_piezo(handle->ws, *desc, err)) {
        handle->ws.last_error = err;
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_backend_get_piezo_scalars_v1(
    const fullmag_fdm_backend *handle,
    fullmag_fdm_piezo_scalars_v1 *out_scalars)
{
    if (handle == nullptr || out_scalars == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (out_scalars->abi_version != FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 ||
        out_scalars->struct_size != sizeof(fullmag_fdm_piezo_scalars_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
#if FULLMAG_HAS_CUDA
    auto *ctx = const_cast<Context *>(reinterpret_cast<const Context *>(handle));
    if (!elastodynamics::elasto_get_piezo_scalars(*ctx, *out_scalars)) {
        return FULLMAG_FDM_ERR_CUDA;
    }
    return FULLMAG_FDM_OK;
#else
    out_scalars->piezo_active = 0u;
    out_scalars->reserved0 = 0u;
    out_scalars->e_elec_j = 0.0;
    out_scalars->h_piezo_j = 0.0;
    out_scalars->gauss_residual_norm = 0.0;
    out_scalars->max_abs_phi_e_v = 0.0;
    return FULLMAG_FDM_ERR_UNSUPPORTED;
#endif
}

int fullmag_fdm_cpu_hpc_get_piezo_scalars_v1(
    const fullmag_fdm_cpu_hpc_backend *handle,
    fullmag_fdm_piezo_scalars_v1 *out_scalars)
{
    if (handle == nullptr || out_scalars == nullptr) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (out_scalars->abi_version != FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 ||
        out_scalars->struct_size != sizeof(fullmag_fdm_piezo_scalars_v1)) {
        return FULLMAG_FDM_ERR_ABI;
    }
    if (!fullmag::fdm::cpu::cpu_hpc_get_piezo_scalars(handle->ws, *out_scalars)) {
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_solve_floquet_1d_piezo_v1(
    const fullmag_fdm_floquet_1d_ext_desc_v1 *desc,
    const fullmag_fdm_floquet_1d_piezo_desc_v1 *piezo,
    fullmag_fdm_floquet_1d_ext_result_v1 *out,
    char *err_buf,
    uint64_t err_cap)
{
    if (desc == nullptr || out == nullptr) {
        write_fdm_piezo_err(err_buf, err_cap, "fullmag_fdm_solve_floquet_1d_piezo_v1 null desc/out");
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int status = validate_floquet_1d_piezo_desc_v1(piezo);
    if (status != FULLMAG_FDM_OK) {
        write_fdm_piezo_err(
            err_buf,
            err_cap,
            status == FULLMAG_FDM_ERR_ABI
                ? "fullmag_fdm_solve_floquet_1d_piezo_v1 ABI version/size mismatch"
                : "fullmag_fdm_solve_floquet_1d_piezo_v1 invalid piezo descriptor");
        return status;
    }
    std::string err_str;
    if (!fullmag::fdm::spectral::solve_floquet_1d_piezo(*desc, *piezo, *out, err_str)) {
        write_fdm_piezo_err(err_buf, err_cap, err_str.c_str());
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}

int fullmag_fdm_solve_harmonic_balance_3d_piezo_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    const fullmag_fdm_piezo_desc_v1 *piezo,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    double *out_u_cell_re_im,
    uint64_t u_double_count,
    double *out_phi_e_re_im,
    uint64_t phi_e_double_count,
    double *out_strain,
    double *out_stress,
    uint64_t tensor_double_count,
    char *err_buf,
    uint64_t err_cap)
{
    if (desc == nullptr || out == nullptr) {
        write_fdm_piezo_err(
            err_buf, err_cap, "fullmag_fdm_solve_harmonic_balance_3d_piezo_v1 null desc/out");
        return FULLMAG_FDM_ERR_INVALID;
    }
    const int status = validate_piezo_desc_v1(piezo);
    if (status != FULLMAG_FDM_OK) {
        write_fdm_piezo_err(
            err_buf,
            err_cap,
            status == FULLMAG_FDM_ERR_ABI
                ? "fullmag_fdm_solve_harmonic_balance_3d_piezo_v1 ABI version/size mismatch"
                : "fullmag_fdm_solve_harmonic_balance_3d_piezo_v1 invalid piezo descriptor");
        return status;
    }
    std::string err_str;
    if (!fullmag::fdm::spectral::solve_harmonic_balance_3d_piezo(
            *desc, *piezo, *out, err_str,
            out_u_cell_re_im, u_double_count,
            out_phi_e_re_im, phi_e_double_count,
            out_strain, out_stress, tensor_double_count)) {
        write_fdm_piezo_err(err_buf, err_cap, err_str.c_str());
        return FULLMAG_FDM_ERR_INVALID;
    }
    return FULLMAG_FDM_OK;
}
