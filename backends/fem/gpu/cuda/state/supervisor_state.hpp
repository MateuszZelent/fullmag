#pragma once

/*
 * GPU CUDA hysteresis supervisor device-state module header.
 *
 * Owns pre-allocated VRAM magnetization ring-buffer slots and optional setup-
 * uploaded nodal coordinates + magnetic bounding box used by the device-resident
 * hysteresis supervisor perturbation kernel.
 */

#include "gpu/cuda/state/component_field.hpp"

#include <cstdint>
#include <vector>

namespace fullmag::fem {

struct FemGpuSupervisorDeviceState {
    std::vector<FemGpuComponentField> ring_slots{};
    // Optional setup-uploaded nodal coordinates [3 * node_count] when
    // mesh_geometry.nodes_xyz was not uploaded by tetrahedral-only interactions.
    double *nodes_xyz = nullptr;
    double bbox_min[3] = {0.0, 0.0, 0.0};
    double bbox_span[3] = {0.0, 0.0, 0.0};
    bool bbox_valid = false;
    uint64_t node_count = 0;
    uint64_t device_bytes = 0;
};

} // namespace fullmag::fem
