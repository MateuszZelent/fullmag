#pragma once

/*
 * GPU CUDA mesh region device-state module header.
 *
 * Owns device-side magnetic node masks and periodic node maps shared by
 * exchange, demag, local interactions, and observable reductions.
 */

#include <cstdint>

namespace fullmag::fem {

struct FemGpuMeshRegionDeviceState {
    uint64_t node_count = 0;
    bool has_periodic_reduced_nodes = false;
    uint8_t *magnetic_node_mask = nullptr;
    // Optional canonical Slonczewski target-region mask.  A null pointer is
    // the explicit all-node target; ownership stays with the GPU state layer.
    uint8_t *stt_active_node_mask = nullptr;
    uint64_t stt_active_node_count = 0;
    // Optional canonical prescribed-SOT target-region mask.  Kept separate from
    // Slonczewski STT so enabling both modules never aliases masks on device.
    uint8_t *sot_active_node_mask = nullptr;
    uint64_t sot_active_node_count = 0;
    // Optional canonical Zhang-Li target-element mask.  A null pointer is the
    // explicit all-magnetic-element target; ownership stays with GPU state.
    uint8_t *stt_active_element_mask = nullptr;
    uint64_t stt_active_element_count = 0;
    // Optional canonical Frozen Spins constraint mask and reference.
    uint8_t *frozen_mask = nullptr;
    // Magnetic nodes eligible for minimizer updates: magnetic && !frozen.
    // This is uploaded once during bootstrap so relaxation reductions remain
    // device-resident and never mistake constrained nodes for free DOFs.
    uint8_t *free_node_mask = nullptr;
    uint64_t free_node_mask_count = 0;
    // Magnetic, non-frozen nodes with strictly positive Ms > 0 when allow_zero_ms
    // is enabled; used by GPU relaxation minimizers so paramagnetic Ms == 0
    // subdomains are excluded from unit-sphere retraction and tangent projections.
    uint8_t *active_nonzero_ms_node_mask = nullptr;
    uint64_t active_nonzero_ms_node_count = 0;
    double *frozen_reference_x = nullptr;
    double *frozen_reference_y = nullptr;
    double *frozen_reference_z = nullptr;
    uint64_t frozen_node_count = 0;
    uint32_t *periodic_reduced_node = nullptr;
    // Node-indexed representative map retained for projection kernels.
    uint32_t *periodic_representative_nodes = nullptr;
    // Reduced-row-indexed representative list used by reduced CSR operators.
    uint32_t *periodic_reduced_representative_nodes = nullptr;
    uint64_t periodic_reduced_node_count = 0;
    // Periodic class members in CSR form: class r owns
    // members[offsets[r]..offsets[r + 1]) in ascending node order, so class
    // reductions visit only their own nodes in a fixed order.
    uint32_t *periodic_class_member_offsets = nullptr;
    uint32_t *periodic_class_members = nullptr;
};

} // namespace fullmag::fem
