#pragma once

/*
 * Native FEM GPU execution-receipt owner.
 *
 * The receipt records plan resolution separately from operators observed in
 * the current execution attempt. Only a committed attempt becomes visible in
 * the published snapshot.
 */

#include <cstdint>
#include <mutex>

#include "fullmag_fem.h"

namespace fullmag::fem {

enum class FemGpuExecutionClass : uint32_t {
    Unknown = 0,
    DeviceResident = 1,
    GpuOperatorHostSolver = 2,
    HybridCpuPoisson = 3,
    Cpu = 4,
};

enum FemGpuOperatorMask : uint64_t {
    FEM_GPU_OPERATOR_EXCHANGE = UINT64_C(1) << 0,
    FEM_GPU_OPERATOR_DEMAG_RHS = UINT64_C(1) << 1,
    FEM_GPU_OPERATOR_DEMAG_SOLVE = UINT64_C(1) << 2,
    FEM_GPU_OPERATOR_DEMAG_RECOVERY = UINT64_C(1) << 3,
    FEM_GPU_OPERATOR_LOCAL_FIELDS = UINT64_C(1) << 4,
    FEM_GPU_OPERATOR_DIRECT_TORQUES = UINT64_C(1) << 5,
    FEM_GPU_OPERATOR_LLG_RHS = UINT64_C(1) << 6,
    FEM_GPU_OPERATOR_RK_STEPPER = UINT64_C(1) << 7,
    FEM_GPU_OPERATOR_REDUCTIONS = UINT64_C(1) << 8,
    FEM_GPU_OPERATOR_PRECONDITIONER = UINT64_C(1) << 9,
    FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB = UINT64_C(1) << 10,
    FEM_GPU_OPERATOR_NONLINEAR_CG = UINT64_C(1) << 11,
    // The linear solve applied a sparse direct factorization: no Krylov
    // iteration and no preconditioner ran (docs/physics/0997).
    FEM_GPU_OPERATOR_DIRECT_SOLVE = UINT64_C(1) << 12,
    // Coupled mechanics & piezoelectric operators (append-only bits 13..17).
    FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION = UINT64_C(1) << 13,
    FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE = UINT64_C(1) << 14,
    FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG = UINT64_C(1) << 15,
    FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG = UINT64_C(1) << 16,
    FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE = UINT64_C(1) << 17,
};

constexpr uint64_t FEM_GPU_OPERATOR_KNOWN_MASK =
    FEM_GPU_OPERATOR_EXCHANGE |
    FEM_GPU_OPERATOR_DEMAG_RHS |
    FEM_GPU_OPERATOR_DEMAG_SOLVE |
    FEM_GPU_OPERATOR_DEMAG_RECOVERY |
    FEM_GPU_OPERATOR_LOCAL_FIELDS |
    FEM_GPU_OPERATOR_DIRECT_TORQUES |
    FEM_GPU_OPERATOR_LLG_RHS |
    FEM_GPU_OPERATOR_RK_STEPPER |
    FEM_GPU_OPERATOR_REDUCTIONS |
    FEM_GPU_OPERATOR_PRECONDITIONER |
    FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB |
    FEM_GPU_OPERATOR_NONLINEAR_CG |
    FEM_GPU_OPERATOR_DIRECT_SOLVE |
    FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION |
    FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE |
    FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG |
    FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG |
    FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE;

struct FemGpuExecutionSnapshot {
    bool accounting_valid = true;
    bool plan_resolved = false;
    FemGpuExecutionClass execution_class = FemGpuExecutionClass::Unknown;
    int32_t device_ordinal = -1;
    uint32_t precision = 0;
    uint32_t integrator = 0;
    uint64_t required_operator_mask = 0;
    uint64_t resolved_device_operator_mask = 0;
    uint64_t resolved_host_operator_mask = 0;
    uint64_t resolved_unknown_operator_mask = 0;
    uint64_t executed_device_operator_mask = 0;
    uint64_t executed_host_operator_mask = 0;
    uint64_t executed_unknown_operator_mask = 0;
    uint64_t fallback_count = 0;
    uint64_t accepted_step_count = 0;
    uint64_t rejected_attempt_count = 0;
    uint64_t failed_attempt_count = 0;
    uint64_t hot_loop_compute_h2d_bytes = 0;
    uint64_t hot_loop_compute_d2h_bytes = 0;
    uint64_t hot_loop_compute_host_sync_count = 0;
};

struct FemGpuExecutionReceiptRuntimeState {
    mutable std::mutex mutex{};
    bool accounting_valid = true;
    bool plan_resolved = false;
    FemGpuExecutionClass execution_class = FemGpuExecutionClass::Unknown;
    int32_t device_ordinal = -1;
    uint32_t precision = 0;
    uint32_t integrator = 0;
    uint64_t required_operator_mask = 0;
    uint64_t resolved_device_operator_mask = 0;
    uint64_t resolved_host_operator_mask = 0;
    uint64_t resolved_unknown_operator_mask = 0;
    uint64_t executed_device_operator_mask = 0;
    uint64_t executed_host_operator_mask = 0;
    uint64_t executed_unknown_operator_mask = 0;
    uint64_t fallback_count = 0;
    uint64_t accepted_step_count = 0;
    uint64_t rejected_attempt_count = 0;
    uint64_t failed_attempt_count = 0;
    uint64_t hot_loop_compute_h2d_bytes = 0;
    uint64_t hot_loop_compute_d2h_bytes = 0;
    uint64_t hot_loop_compute_host_sync_count = 0;
    bool attempt_active = false;
    uint64_t attempt_device_operator_mask = 0;
    uint64_t attempt_host_operator_mask = 0;
    uint64_t attempt_unknown_operator_mask = 0;
    uint64_t attempt_fallback_count = 0;
    uint64_t attempt_transfer_start_h2d_bytes = 0;
    uint64_t attempt_transfer_start_d2h_bytes = 0;
    uint64_t attempt_transfer_start_host_sync_count = 0;
    uint64_t attempt_transfer_h2d_bytes = 0;
    uint64_t attempt_transfer_d2h_bytes = 0;
    uint64_t attempt_transfer_host_sync_count = 0;
    bool attempt_transfer_valid = true;
};

void gpu_execution_receipt_resolve_plan(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t required_operator_mask,
    uint64_t resolved_device_operator_mask,
    uint64_t resolved_host_operator_mask,
    uint64_t resolved_unknown_operator_mask,
    FemGpuExecutionClass execution_class,
    int32_t device_ordinal,
    uint32_t precision,
    uint32_t integrator);

void gpu_execution_receipt_begin_attempt(FemGpuExecutionReceiptRuntimeState &state);
void gpu_execution_receipt_begin_attempt(
    FemGpuExecutionReceiptRuntimeState &state,
    const fullmag_fem_transfer_audit &transfer);
bool gpu_execution_receipt_update_attempt_transfer(
    FemGpuExecutionReceiptRuntimeState &state,
    const fullmag_fem_transfer_audit &transfer);
bool gpu_execution_receipt_attempt_active(
    const FemGpuExecutionReceiptRuntimeState &state);
void gpu_execution_receipt_note_device(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t operator_mask);
void gpu_execution_receipt_note_host(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t operator_mask);
void gpu_execution_receipt_note_unknown(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t operator_mask);
void gpu_execution_receipt_note_fallback(FemGpuExecutionReceiptRuntimeState &state);
void gpu_execution_receipt_commit_attempt(FemGpuExecutionReceiptRuntimeState &state);
bool gpu_execution_receipt_commit_mechanics_attempt(
    FemGpuExecutionReceiptRuntimeState &state,
    uint64_t planned,
    bool converged_without_correction);
bool gpu_execution_receipt_commit_static_probe(FemGpuExecutionReceiptRuntimeState &state);
bool gpu_execution_receipt_commit_equilibrium_observation(
    FemGpuExecutionReceiptRuntimeState &state);
void gpu_execution_receipt_reject_attempt(FemGpuExecutionReceiptRuntimeState &state);
void gpu_execution_receipt_fail_attempt(FemGpuExecutionReceiptRuntimeState &state);
FemGpuExecutionSnapshot gpu_execution_receipt_snapshot(
    const FemGpuExecutionReceiptRuntimeState &state);

} // namespace fullmag::fem
