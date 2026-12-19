#pragma once

/*
 * GPU CUDA hysteresis supervisor perturbation kernel header.
 *
 * Declares the device-resident Philox-4x32-10 + vertex-coordinate low-k
 * periodic transverse perturbation kernel launcher for native FEM GPU.
 */

#include <cstdint>

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_CUDA_RUNTIME
void fullmag_cuda_fem_supervisor_perturb(
    double *mx,
    double *my,
    double *mz,
    const double *nodes_xyz,
    const uint8_t *magnetic_node_mask,
    const uint8_t *frozen_mask,
    const uint8_t *active_nonzero_ms_mask,
    const double *ms,
    const uint32_t *periodic_reduced_node,
    uint64_t node_count,
    double bbox_min_x,
    double bbox_min_y,
    double bbox_min_z,
    double bbox_span_x,
    double bbox_span_y,
    double bbox_span_z,
    double angle_rad,
    uint32_t mode_flags,
    uint64_t seed,
    cudaStream_t stream);
#endif

} // namespace fullmag::fem
