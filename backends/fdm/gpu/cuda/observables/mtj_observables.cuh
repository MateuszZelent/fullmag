/*
 * mtj_observables.cuh - Device-resident FP64 reductions for MTJ terminal
 * electrical, spin-diode lock-in, online polarity-agnostic vortex core
 * tracking, and moving-aperture core-local energy (`docs/physics/1040`).
 */

#ifndef FULLMAG_FDM_GPU_CUDA_OBSERVABLES_MTJ_OBSERVABLES_CUH
#define FULLMAG_FDM_GPU_CUDA_OBSERVABLES_MTJ_OBSERVABLES_CUH

#include "context.hpp"

namespace fullmag {
namespace fdm {

bool context_configure_multilayer_mtj_observables_v1(
    Context &ctx,
    const fullmag_mtj_vortex_tracker_config_v1 *config,
    bool &out_abi_error);

bool context_mtj_observables_vortex_enabled(const Context &ctx);

bool context_snapshot_multilayer_mtj_observables_v1(
    Context &ctx,
    fullmag_mtj_electrical_observables_v1 *out_electrical,
    fullmag_vortex_core_state_v1 *out_vortex);

void context_destroy_multilayer_mtj_observables(Context &ctx);

} // namespace fdm
} // namespace fullmag

#endif /* FULLMAG_FDM_GPU_CUDA_OBSERVABLES_MTJ_OBSERVABLES_CUH */
