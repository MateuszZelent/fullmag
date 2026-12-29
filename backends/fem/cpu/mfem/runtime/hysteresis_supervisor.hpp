#pragma once

/*
 * Native FEM hysteresis supervisor runtime module header.
 *
 * Owns host ring-buffer storage and CPU/GPU runtime orchestration for zero-
 * rebuild ring save/restore, Philox-4x32-10 + low-k periodic transverse
 * perturbation, setup-time thermal pre-allocation, in-place thermal toggle,
 * and in-place integrator switching. It does not own exported C ABI plumbing.
 */

#include "fullmag_fem.h"

#include <cstdint>
#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;

struct FemSupervisorCpuState {
    std::vector<std::vector<double>> ring_slots{};
    double bbox_min[3] = {0.0, 0.0, 0.0};
    double bbox_span[3] = {0.0, 0.0, 0.0};
    bool bbox_valid = false;
    bool has_saved_adaptive_dt_enabled = false;
    bool saved_adaptive_dt_enabled = false;
};

int supervisor_alloc_ring(Context &ctx, uint32_t slot_count, std::string &error);
int supervisor_save_slot(Context &ctx, uint32_t slot, std::string &error);
int supervisor_restore_slot(Context &ctx, uint32_t slot, std::string &error);
int supervisor_perturb(
    Context &ctx,
    double angle_rad,
    uint32_t mode_flags,
    uint64_t seed,
    std::string &error);
int supervisor_prepare_thermal(Context &ctx, std::string &error);
int supervisor_set_thermal(
    Context &ctx,
    double temperature_k,
    uint64_t thermal_seed,
    std::string &error);
int supervisor_set_integrator(
    Context &ctx,
    fullmag_fem_integrator integrator,
    std::string &error);

} // namespace fullmag::fem
