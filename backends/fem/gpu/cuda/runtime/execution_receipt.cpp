#include "gpu/cuda/runtime/execution_receipt.hpp"

namespace fullmag::fem {

// The internal operator bits are the public ABI v1 bits.
static_assert(FEM_GPU_OPERATOR_EXCHANGE == FULLMAG_FEM_GPU_OPERATOR_EXCHANGE);
static_assert(FEM_GPU_OPERATOR_DEMAG_RHS == FULLMAG_FEM_GPU_OPERATOR_DEMAG_RHS);
static_assert(FEM_GPU_OPERATOR_DEMAG_SOLVE == FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE);
static_assert(FEM_GPU_OPERATOR_DEMAG_RECOVERY == FULLMAG_FEM_GPU_OPERATOR_DEMAG_RECOVERY);
static_assert(FEM_GPU_OPERATOR_LOCAL_FIELDS == FULLMAG_FEM_GPU_OPERATOR_LOCAL_FIELDS);
static_assert(FEM_GPU_OPERATOR_DIRECT_TORQUES == FULLMAG_FEM_GPU_OPERATOR_DIRECT_TORQUES);
static_assert(FEM_GPU_OPERATOR_LLG_RHS == FULLMAG_FEM_GPU_OPERATOR_LLG_RHS);
static_assert(FEM_GPU_OPERATOR_RK_STEPPER == FULLMAG_FEM_GPU_OPERATOR_RK_STEPPER);
static_assert(FEM_GPU_OPERATOR_REDUCTIONS == FULLMAG_FEM_GPU_OPERATOR_REDUCTIONS);
static_assert(FEM_GPU_OPERATOR_PRECONDITIONER == FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER);
static_assert(
    FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB == FULLMAG_FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB);
static_assert(FEM_GPU_OPERATOR_NONLINEAR_CG == FULLMAG_FEM_GPU_OPERATOR_NONLINEAR_CG);
static_assert(FEM_GPU_OPERATOR_DIRECT_SOLVE == FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE);
static_assert(
    FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION ==
    FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION);
static_assert(
    FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE ==
    FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE);
static_assert(
    FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG ==
    FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG);
static_assert(
    FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG ==
    FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG);
static_assert(
    FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE ==
    FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE);

namespace {

void clear_attempt(FemGpuExecutionReceiptRuntimeState &state) {
    state.attempt_active = false;
    state.attempt_device_operator_mask = 0;
    state.attempt_host_operator_mask = 0;
    state.attempt_unknown_operator_mask = 0;
    state.attempt_fallback_count = 0;
    state.attempt_transfer_start_h2d_bytes = 0;
    state.attempt_transfer_start_d2h_bytes = 0;
    state.attempt_transfer_start_host_sync_count = 0;
    state.attempt_transfer_h2d_bytes = 0;
    state.attempt_transfer_d2h_bytes = 0;
    state.attempt_transfer_host_sync_count = 0;
    state.attempt_transfer_valid = true;
}

void note_operator(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t &attempt_operator_mask,
    uint64_t operator_mask) {
    if (!state.attempt_active) {
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        return;
    }
    attempt_operator_mask |= operator_mask;
}

bool masks_overlap(uint64_t first, uint64_t second, uint64_t third) {
    return (first & second) != 0 || (first & third) != 0 || (second & third) != 0;
}

bool plan_class_matches_masks(
    FemGpuExecutionClass execution_class,
    uint64_t required,
    uint64_t device,
    uint64_t host,
    uint64_t unknown) {
    switch (execution_class) {
    case FemGpuExecutionClass::DeviceResident:
        return device == required && host == 0 && unknown == 0;
    case FemGpuExecutionClass::GpuOperatorHostSolver:
    case FemGpuExecutionClass::HybridCpuPoisson:
        return device != 0 && host != 0 && unknown == 0;
    case FemGpuExecutionClass::Cpu:
        return device == 0 && host == required && unknown == 0;
    case FemGpuExecutionClass::Unknown:
        return true;
    }
    return false;
}

// A demag solve has one linear-solve realization: a preconditioned Krylov
// solve or a direct factorization, never both (docs/physics/0997).
// Similarly, a coupled mechanics direct solve excludes mechanics Krylov AMG,
// and any mechanics linear-solve bit requires the mechanics RHS/projection bit.
bool linear_solve_bits_are_consistent(uint64_t required) {
    const bool krylov = (required & FEM_GPU_OPERATOR_PRECONDITIONER) != 0;
    const bool direct = (required & FEM_GPU_OPERATOR_DIRECT_SOLVE) != 0;
    const bool mech_direct = (required & FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE) != 0;
    const bool mech_frozen = (required & FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG) != 0;
    const bool mech_krylov = (required & FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG) != 0;
    const bool mech_rhs =
        (required & FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION) != 0;
    const bool piezo_gauss =
        (required & FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE) != 0;
    const bool mech_solve = mech_direct || mech_krylov || mech_frozen;
    return !(krylov && direct) &&
        (!direct || (required & FEM_GPU_OPERATOR_DEMAG_SOLVE) != 0) &&
        !(mech_direct && mech_krylov) &&
        !(mech_frozen && mech_krylov) &&
        (!mech_solve || mech_rhs) &&
        (!piezo_gauss || mech_rhs);
}

bool plan_masks_are_valid(
    uint64_t required,
    uint64_t device,
    uint64_t host,
    uint64_t unknown,
    FemGpuExecutionClass execution_class) {
    const uint64_t all_masks = required | device | host | unknown;
    return (all_masks & ~FEM_GPU_OPERATOR_KNOWN_MASK) == 0 &&
        linear_solve_bits_are_consistent(required) &&
        !masks_overlap(device, host, unknown) &&
        (device | host | unknown) == required &&
        plan_class_matches_masks(execution_class, required, device, host, unknown);
}

bool attempt_is_valid(const FemGpuExecutionReceiptRuntimeState &state) {
    const uint64_t device = state.attempt_device_operator_mask;
    const uint64_t host = state.attempt_host_operator_mask;
    const uint64_t unknown = state.attempt_unknown_operator_mask;
    const uint64_t executed = device | host | unknown;
    return state.accounting_valid &&
        ((executed | state.required_operator_mask) & ~FEM_GPU_OPERATOR_KNOWN_MASK) == 0 &&
        !masks_overlap(device, host, unknown) &&
        unknown == 0 &&
        executed == state.required_operator_mask &&
        device == state.resolved_device_operator_mask &&
        host == state.resolved_host_operator_mask &&
        state.resolved_unknown_operator_mask == 0 &&
        state.attempt_fallback_count == 0 &&
        state.attempt_transfer_valid &&
        (state.execution_class != FemGpuExecutionClass::DeviceResident ||
         (state.attempt_transfer_h2d_bytes == 0 &&
          state.attempt_transfer_d2h_bytes == 0 &&
          state.attempt_transfer_host_sync_count == 0));
}

} // namespace

void gpu_execution_receipt_resolve_plan(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t required_operator_mask,
    uint64_t resolved_device_operator_mask,
    uint64_t resolved_host_operator_mask,
    uint64_t resolved_unknown_operator_mask,
    FemGpuExecutionClass execution_class,
    int32_t device_ordinal,
    uint32_t precision,
    uint32_t integrator) {
    std::lock_guard<std::mutex> lock(state.mutex);
    if (state.attempt_active || !state.accounting_valid) {
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        return;
    }
    state.execution_class = execution_class;
    state.device_ordinal = device_ordinal;
    state.precision = precision;
    state.integrator = integrator;
    state.required_operator_mask = required_operator_mask;
    state.resolved_device_operator_mask = resolved_device_operator_mask;
    state.resolved_host_operator_mask = resolved_host_operator_mask;
    state.resolved_unknown_operator_mask = resolved_unknown_operator_mask;
    state.executed_device_operator_mask = 0;
    state.executed_host_operator_mask = 0;
    state.executed_unknown_operator_mask = 0;
    state.fallback_count = 0;
    state.accepted_step_count = 0;
    state.rejected_attempt_count = 0;
    state.failed_attempt_count = 0;
    state.hot_loop_compute_h2d_bytes = 0;
    state.hot_loop_compute_d2h_bytes = 0;
    state.hot_loop_compute_host_sync_count = 0;
    clear_attempt(state);
    state.plan_resolved = plan_masks_are_valid(
            required_operator_mask,
            resolved_device_operator_mask,
            resolved_host_operator_mask,
            resolved_unknown_operator_mask,
            execution_class);
    if (!state.plan_resolved) {
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
    }
}

void gpu_execution_receipt_begin_attempt(FemGpuExecutionReceiptRuntimeState &state) {
    gpu_execution_receipt_begin_attempt(state, fullmag_fem_transfer_audit{});
}

void gpu_execution_receipt_begin_attempt(
    FemGpuExecutionReceiptRuntimeState &state,
    const fullmag_fem_transfer_audit &transfer) {
    std::lock_guard<std::mutex> lock(state.mutex);
    if (state.attempt_active || !state.accounting_valid || !state.plan_resolved) {
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        return;
    }
    state.attempt_active = true;
    state.attempt_device_operator_mask = 0;
    state.attempt_host_operator_mask = 0;
    state.attempt_unknown_operator_mask = 0;
    state.attempt_fallback_count = 0;
    state.attempt_transfer_start_h2d_bytes = transfer.hot_loop_compute_h2d_bytes;
    state.attempt_transfer_start_d2h_bytes = transfer.hot_loop_compute_d2h_bytes;
    state.attempt_transfer_start_host_sync_count = transfer.hot_loop_compute_host_sync_count;
    state.attempt_transfer_h2d_bytes = 0;
    state.attempt_transfer_d2h_bytes = 0;
    state.attempt_transfer_host_sync_count = 0;
    state.attempt_transfer_valid = true;
}

bool gpu_execution_receipt_update_attempt_transfer(
    FemGpuExecutionReceiptRuntimeState &state,
    const fullmag_fem_transfer_audit &transfer) {
    std::lock_guard<std::mutex> lock(state.mutex);
    if (!state.attempt_active ||
        transfer.hot_loop_compute_h2d_bytes < state.attempt_transfer_start_h2d_bytes ||
        transfer.hot_loop_compute_d2h_bytes < state.attempt_transfer_start_d2h_bytes ||
        transfer.hot_loop_compute_host_sync_count < state.attempt_transfer_start_host_sync_count) {
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        state.attempt_transfer_valid = false;
        return false;
    }
    state.attempt_transfer_h2d_bytes =
        transfer.hot_loop_compute_h2d_bytes - state.attempt_transfer_start_h2d_bytes;
    state.attempt_transfer_d2h_bytes =
        transfer.hot_loop_compute_d2h_bytes - state.attempt_transfer_start_d2h_bytes;
    state.attempt_transfer_host_sync_count =
        transfer.hot_loop_compute_host_sync_count - state.attempt_transfer_start_host_sync_count;
    const bool clean = state.execution_class != FemGpuExecutionClass::DeviceResident ||
        (state.attempt_transfer_h2d_bytes == 0 &&
         state.attempt_transfer_d2h_bytes == 0 &&
         state.attempt_transfer_host_sync_count == 0);
    if (!clean) {
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        state.attempt_transfer_valid = false;
    }
    return clean;
}

bool gpu_execution_receipt_attempt_active(
    const FemGpuExecutionReceiptRuntimeState &state) {
    std::lock_guard<std::mutex> lock(state.mutex);
    return state.attempt_active;
}

void gpu_execution_receipt_note_device(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t operator_mask) {
    std::lock_guard<std::mutex> lock(state.mutex);
    note_operator(state, state.attempt_device_operator_mask, operator_mask);
}

void gpu_execution_receipt_note_host(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t operator_mask) {
    std::lock_guard<std::mutex> lock(state.mutex);
    note_operator(state, state.attempt_host_operator_mask, operator_mask);
}

void gpu_execution_receipt_note_unknown(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t operator_mask) {
    std::lock_guard<std::mutex> lock(state.mutex);
    note_operator(state, state.attempt_unknown_operator_mask, operator_mask);
}

void gpu_execution_receipt_note_fallback(FemGpuExecutionReceiptRuntimeState &state) {
    std::lock_guard<std::mutex> lock(state.mutex);
    if (!state.attempt_active) {
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        return;
    }
    ++state.attempt_fallback_count;
}

void gpu_execution_receipt_commit_attempt(FemGpuExecutionReceiptRuntimeState &state) {
    std::lock_guard<std::mutex> lock(state.mutex);
    if (!state.attempt_active) {
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        return;
    }
    if (!attempt_is_valid(state)) {
        state.fallback_count += state.attempt_fallback_count;
        ++state.failed_attempt_count;
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        clear_attempt(state);
        return;
    }
    state.executed_device_operator_mask = state.attempt_device_operator_mask;
    state.executed_host_operator_mask = state.attempt_host_operator_mask;
    state.executed_unknown_operator_mask = 0;
    state.hot_loop_compute_h2d_bytes = state.attempt_transfer_h2d_bytes;
    state.hot_loop_compute_d2h_bytes = state.attempt_transfer_d2h_bytes;
    state.hot_loop_compute_host_sync_count = state.attempt_transfer_host_sync_count;
    ++state.accepted_step_count;
    clear_attempt(state);
}

bool gpu_execution_receipt_commit_mechanics_attempt(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t planned,
    bool converged_without_correction) {
    std::lock_guard<std::mutex> lock(state.mutex);
    constexpr uint64_t rhs = FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION;
    constexpr uint64_t solves = FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE |
        FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG | FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG;
    constexpr uint64_t mechanics = rhs | solves | FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE;
    const uint64_t required = converged_without_correction ? planned & ~solves : planned;
    const uint64_t previous = state.executed_device_operator_mask;
    const uint64_t original = state.required_operator_mask;
    const bool valid_plan = state.attempt_active && state.plan_resolved &&
        state.execution_class == FemGpuExecutionClass::DeviceResident &&
        (planned & rhs) != 0 && (planned & ~mechanics) == 0 &&
        (original == planned || original == (planned & ~solves)) &&
        state.resolved_device_operator_mask == original &&
        plan_masks_are_valid(planned, planned, 0, 0, state.execution_class);
    // Compare the current attempt in isolation. An earlier successful solve
    // must never cover for a missing operator on the next step.
    state.required_operator_mask = state.resolved_device_operator_mask = required;
    if (!valid_plan || !attempt_is_valid(state)) {
        state.required_operator_mask = state.resolved_device_operator_mask = original;
        state.fallback_count += state.attempt_fallback_count;
        ++state.failed_attempt_count;
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        clear_attempt(state);
        return false;
    }
    state.executed_device_operator_mask = previous | state.attempt_device_operator_mask;
    state.required_operator_mask = state.resolved_device_operator_mask = previous | required;
    ++state.accepted_step_count;
    clear_attempt(state);
    return true;
}

bool gpu_execution_receipt_commit_static_probe(FemGpuExecutionReceiptRuntimeState &state) {
    std::lock_guard<std::mutex> lock(state.mutex);
    constexpr uint64_t required = FEM_GPU_OPERATOR_LLG_RHS | FEM_GPU_OPERATOR_REDUCTIONS;
    constexpr uint64_t advancing = FEM_GPU_OPERATOR_RK_STEPPER |
        FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB | FEM_GPU_OPERATOR_NONLINEAR_CG;
    const bool valid = state.attempt_active && state.plan_resolved &&
        state.execution_class == FemGpuExecutionClass::DeviceResident &&
        (state.required_operator_mask & (required | advancing)) == required &&
        state.executed_device_operator_mask == 0 && state.accepted_step_count == 0 &&
        state.rejected_attempt_count == 0 && state.failed_attempt_count == 0 &&
        state.fallback_count == 0 && attempt_is_valid(state);
    if (valid) {
        state.executed_device_operator_mask = state.attempt_device_operator_mask;
    } else {
        ++state.failed_attempt_count;
        state.fallback_count += state.attempt_fallback_count;
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
    }
    clear_attempt(state);
    return valid;
}

bool gpu_execution_receipt_commit_equilibrium_observation(
    FemGpuExecutionReceiptRuntimeState &state) {
    std::lock_guard<std::mutex> lock(state.mutex);
    constexpr uint64_t minimizer_mask =
        FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB | FEM_GPU_OPERATOR_NONLINEAR_CG;
    const uint64_t algorithm = state.required_operator_mask & minimizer_mask;
    const uint64_t field_operators = state.required_operator_mask & ~minimizer_mask;
    const bool valid = state.attempt_active && state.plan_resolved &&
        state.accounting_valid &&
        state.execution_class == FemGpuExecutionClass::DeviceResident &&
        state.accepted_step_count == 0 && state.failed_attempt_count == 0 &&
        (algorithm == FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB ||
         algorithm == FEM_GPU_OPERATOR_NONLINEAR_CG) &&
        (field_operators & FEM_GPU_OPERATOR_REDUCTIONS) != 0 &&
        state.resolved_device_operator_mask == state.required_operator_mask &&
        state.resolved_host_operator_mask == 0 &&
        state.resolved_unknown_operator_mask == 0 &&
        state.attempt_device_operator_mask == field_operators &&
        state.attempt_host_operator_mask == 0 &&
        state.attempt_unknown_operator_mask == 0 &&
        state.fallback_count == 0 && state.attempt_fallback_count == 0 &&
        state.attempt_transfer_valid &&
        state.attempt_transfer_h2d_bytes == 0 &&
        state.attempt_transfer_d2h_bytes == 0 &&
        state.attempt_transfer_host_sync_count == 0;
    if (!valid) {
        ++state.failed_attempt_count;
        state.fallback_count += state.attempt_fallback_count;
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        clear_attempt(state);
        return false;
    }

    // This was a field/torque evaluation at the existing endpoint.
    state.executed_device_operator_mask = field_operators;
    clear_attempt(state);
    return true;
}

void gpu_execution_receipt_reject_attempt(FemGpuExecutionReceiptRuntimeState &state) {
    std::lock_guard<std::mutex> lock(state.mutex);
    if (!state.attempt_active) {
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        return;
    }
    ++state.rejected_attempt_count;
    clear_attempt(state);
}

void gpu_execution_receipt_fail_attempt(FemGpuExecutionReceiptRuntimeState &state) {
    std::lock_guard<std::mutex> lock(state.mutex);
    if (!state.attempt_active) {
        state.accounting_valid = false;
        state.execution_class = FemGpuExecutionClass::Unknown;
        return;
    }
    ++state.failed_attempt_count;
    clear_attempt(state);
}

FemGpuExecutionSnapshot gpu_execution_receipt_snapshot(
    const FemGpuExecutionReceiptRuntimeState &state) {
    std::lock_guard<std::mutex> lock(state.mutex);
    FemGpuExecutionSnapshot snapshot{};
    snapshot.accounting_valid = state.accounting_valid;
    snapshot.plan_resolved = state.plan_resolved;
    snapshot.execution_class = state.execution_class;
    snapshot.device_ordinal = state.device_ordinal;
    snapshot.precision = state.precision;
    snapshot.integrator = state.integrator;
    snapshot.required_operator_mask = state.required_operator_mask;
    snapshot.resolved_device_operator_mask = state.resolved_device_operator_mask;
    snapshot.resolved_host_operator_mask = state.resolved_host_operator_mask;
    snapshot.resolved_unknown_operator_mask = state.resolved_unknown_operator_mask;
    snapshot.executed_device_operator_mask = state.executed_device_operator_mask;
    snapshot.executed_host_operator_mask = state.executed_host_operator_mask;
    snapshot.executed_unknown_operator_mask = state.executed_unknown_operator_mask;
    snapshot.fallback_count = state.fallback_count;
    snapshot.accepted_step_count = state.accepted_step_count;
    snapshot.rejected_attempt_count = state.rejected_attempt_count;
    snapshot.failed_attempt_count = state.failed_attempt_count;
    snapshot.hot_loop_compute_h2d_bytes = state.hot_loop_compute_h2d_bytes;
    snapshot.hot_loop_compute_d2h_bytes = state.hot_loop_compute_d2h_bytes;
    snapshot.hot_loop_compute_host_sync_count = state.hot_loop_compute_host_sync_count;
    return snapshot;
}

} // namespace fullmag::fem
