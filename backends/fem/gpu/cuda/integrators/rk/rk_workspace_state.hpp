#pragma once

/*
 * GPU CUDA RK workspace device-state module header.
 *
 * Owns stepper scratch magnetization, embedded-error, stage RHS, FSAL cache,
 * and the minimal device-to-device journal used by the device-resident
 * explicit Runge-Kutta integrator.
 */

#include "gpu/cuda/state/component_field.hpp"
#include "gpu/cuda/integrators/rk/rk_attempt_control_state.hpp"

#include <array>
#include <cstdint>

namespace fullmag::fem {

static constexpr uint32_t FEM_GPU_MAX_RK_STAGES = 7;

struct FemGpuRkWorkspaceDeviceState {
    FemGpuComponentField m_backup;
    FemGpuComponentField m_stage;
    FemGpuComponentField error;
    std::array<FemGpuComponentField, FEM_GPU_MAX_RK_STAGES> k{};
    bool fsal_valid = false;
    double fsal_time_seconds = 0.0;
    uint64_t fsal_operator_signature = 0;
    double active_step_dt_s = 0.0;
    // Exact normalized endpoint captured by DP54 stage-6. The buffer uses the
    // existing error scratch until the accepted attempt is promoted.
    bool endpoint_valid = false;
    uint32_t endpoint_integrator = 0;
    uint64_t endpoint_generation = 0;
    double endpoint_time_seconds = 0.0;
    uint64_t endpoint_operator_signature = 0;
    bool endpoint_consumed = false;
    // True while fields.h_demag is the field that the last demag solve computed
    // for exactly the current content of magnetization.m (docs/physics/0998).
    // Every writer of one of the two buffers calls gpu_rk_forget_demag_field.
    bool demag_field_valid = false;
    uint64_t demag_field_state_generation = 0;
    // FULLMAG_FEM_DEMAG_ALWAYS_SOLVE, read once when the GPU state is created.
    bool demag_always_solve = false;
    GpuRkAttemptControlDeviceState attempt_control{};

    // Only authoritative magnetization and FSAL endpoint state are journaled.
    // Derived fields and Poisson iterates are invalidated after rollback.
    FemGpuComponentField transaction_m;
    FemGpuComponentField transaction_k0;
};

inline void gpu_rk_forget_demag_field(FemGpuRkWorkspaceDeviceState &rk) noexcept
{
    rk.demag_field_valid = false;
}

} // namespace fullmag::fem
