/*
 * FEM backend lifecycle runtime source contract.
 *
 * This source owns runtime initialization and teardown for a native FEM
 * Context: Context construction delegation, transfer-audit environment import,
 * GPU state release, and, when compiled with MFEM, MFEM context destruction. It
 * does not own C ABI handle allocation/deletion, exported backend create/destroy
 * entrypoints, or solver execution.
 */

#include "cpu/mfem/runtime/backend_lifecycle.hpp"

#include "context.hpp"
#include "cpu/mfem/mechanics/mechanics_runtime.hpp"
#include "cpu/mfem/runtime/eigen_dense.hpp"
#include "cpu/mfem/runtime/mfem_context.hpp"
#if FULLMAG_HAS_MFEM_STACK
#include "cpu/mfem/interactions/oersted/vector_potential.hpp"
#endif
#include "core/fem_mesh.hpp"
#include "fem_memory_trace.hpp"
#include "gpu/cuda/integrators/rk/rk_step_stats.hpp"
#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/mechanics/mechanical_state.hpp"
#endif
#include "gpu/cuda/runtime/performance_counters.hpp"
#include "gpu/cuda/state/gpu_state.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"

namespace fullmag::fem {

bool initialize_backend_runtime(
    Context &ctx,
    const fullmag_fem_plan_desc &plan,
    std::string &error,
    const fullmag_fem_mixed_body_certificate_v2 *mixed_body_certificate_v2,
    const uint32_t *canonical_boundary_marker)
{
    if (!validate_mixed_body_certificate_v2(
            plan, mixed_body_certificate_v2, error,
            ctx.mesh.non_magnetic_solid_markers.empty()
                ? nullptr
                : &ctx.mesh.non_magnetic_solid_markers,
            ctx.dmi.rotated_interfacial_enabled,
            !ctx.mesh.scalar_potential_tie_pairs.empty())) {
        return false;
    }
    if (!context_from_plan(ctx, plan, error, canonical_boundary_marker)) {
        return false;
    }
    configure_transfer_audit_from_env(ctx.transfer_audit.audit);
    return true;
}

void destroy_backend_runtime(Context &ctx)
{
    fem_memory_trace_phase("destroy:enter");
    destroy_cpu_mechanics_runtime(ctx);
#if FULLMAG_HAS_CUDA_RUNTIME
    destroy_gpu_mechanics_runtime(ctx);
    gpu_rk_destroy_phase_timing_events(ctx);
#endif
#if FULLMAG_HAS_MFEM_STACK
    context_destroy_mfem(ctx);
#endif
    gpu_state_destroy(ctx.gpu_state.device);
    gpu_performance_reset(ctx.gpu_state.performance_counters);
    fem_memory_trace_phase("destroy:exit");
}

void finalize_backend_process_runtime() noexcept
{
    // Drop cached operators and solver handles while their device is still
    // valid. Windows DLL exit callbacks can run after CUDA has shut down.
#if FULLMAG_HAS_MFEM_STACK
    oersted::VectorPotentialCache::Invalidate();
#endif
    finalize_dense_eigen_runtime();
#if FULLMAG_HAS_MFEM_STACK
    release_owned_mfem_device();
#endif
}

} // namespace fullmag::fem
