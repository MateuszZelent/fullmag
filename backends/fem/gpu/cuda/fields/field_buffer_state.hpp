#pragma once

/*
 * GPU CUDA field-buffer device-state module header.
 *
 * Owns device-resident effective-field components and interaction field
 * buffers used by CUDA RK, demag, exchange, local interactions, and metrics.
 */

#include "gpu/cuda/state/component_field.hpp"

#include <cstdint>

namespace fullmag::fem {

struct RegionalFieldDriveDeviceDesc;

struct FemGpuFieldBufferDeviceState {
    // Published interaction fields are derived from the accepted magnetic
    // state. A failed RK attempt invalidates them instead of copying eleven
    // full vector fields through the per-step transaction journal.
    bool accepted_observables_valid = false;
    uint64_t accepted_observables_step = 0;
    FemGpuComponentField h_ex;
    FemGpuComponentField h_demag;
    FemGpuComponentField h_ext;
    FemGpuComponentField h_drive;
    FemGpuComponentField h_ani;
    FemGpuComponentField h_cubic_ani;
    FemGpuComponentField h_dmi;
    FemGpuComponentField h_bulk_dmi;
    FemGpuComponentField h_oe_basis_per_ampere;
    FemGpuComponentField h_oe;
    FemGpuComponentField h_therm;
    FemGpuComponentField h_mel;
    FemGpuComponentField h_iec;
    FemGpuComponentField h_eb;
    FemGpuComponentField h_ipma;
    FemGpuComponentField h_eff;
    FemGpuComponentField regional_drive_basis;
    RegionalFieldDriveDeviceDesc *regional_drive_descs = nullptr;
    double *regional_drive_point_times = nullptr;
    double *regional_drive_point_values = nullptr;
    uint64_t regional_drive_count = 0;
    uint64_t regional_drive_point_count = 0;
    uint64_t regional_drive_device_bytes = 0;
    // Raw cudaMalloc leaves h_drive uninitialized; start false and set true only
    // after an explicit cudaMemset/cudaMemsetAsync zeroes all three components.
    bool h_drive_zeroed = false;
    // Cache key for deterministic Brown thermal field in h_therm across RK
    // stages sharing the same (seed, step_count, dt, material parameters).
    bool h_therm_cache_valid = false;
    uint64_t h_therm_cached_seed = 0;
    uint64_t h_therm_cached_step_count = 0;
    double h_therm_cached_dt = 0.0;
    double h_therm_cached_temperature = 0.0;
    double h_therm_cached_gamma = 0.0;
    double h_therm_cached_damping = 0.0;
    bool h_therm_cached_use_alpha_field = false;
    bool h_therm_cached_use_ms_weighted_moment = false;
    int h_therm_cached_node_count = 0;
    uint64_t h_therm_kernel_launches = 0;
};

} // namespace fullmag::fem
