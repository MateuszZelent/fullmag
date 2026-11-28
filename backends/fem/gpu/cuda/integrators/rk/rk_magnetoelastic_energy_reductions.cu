/*
 * GPU CUDA RK magnetoelastic final energy reductions source contract.
 *
 * This source owns final prescribed-strain magnetoelastic energy validation,
 * kernel launch, and scalar reduction for the device-resident RK stats path.
 * It does not own generic final energy orchestration, scalar readback, stats
 * publication, or C ABI entrypoints.
 */

#include "gpu/cuda/integrators/rk/rk_magnetoelastic_energy_reductions.hpp"

#include "context.hpp"
#include "gpu/cuda/integrators/rk/rk_step_stats.hpp"
#include "gpu/cuda/interactions/magnetoelastic/magnetoelastic_kernels.hpp"
#include "gpu/cuda/mechanics/mechanical_state.hpp"
#include "gpu/cuda/reductions/reduction_kernels.hpp"

#include <cuda_runtime.h>

#include <cstddef>
#include <cstdint>
#include <string>

namespace fullmag::fem {

namespace {

bool cuda_ok(cudaError_t rc, const char *operation, std::string &reason)
{
    if (rc == cudaSuccess) {
        return true;
    }
    reason = std::string(operation) + " failed: " + cudaGetErrorString(rc);
    return false;
}

bool cuda_launch_ok(const char *operation, std::string &reason)
{
    return cuda_ok(cudaPeekAtLastError(), operation, reason);
}

} // namespace

bool gpu_rk_reduce_final_magnetoelastic_energy_terms(
    Context &ctx,
    cudaStream_t stream,
    int n,
    int blocks,
    std::string &reason)
{
    if (gpu_mechanics_is_active(ctx)) {
        auto &gpu = ctx.gpu_state.device;
        return evaluate_gpu_mechanics_h_mel(
            ctx,
            gpu.magnetization.m,
            ctx.state.current_time,
            gpu_rk_final_scalar_result(gpu, GpuFinalScalarSlot::MagnetoelasticEnergy),
            true,
            false,
            reason);
    }
    if (!ctx.magnetoelastic.enabled) {
        return true;
    }

    auto &gpu = ctx.gpu_state.device;
    const uint64_t per_node_strain_len = static_cast<uint64_t>(ctx.mesh.n_nodes) * 6ull;
    const bool use_per_node_strain = !ctx.magnetoelastic.uniform_strain;
    if (!use_per_node_strain && ctx.magnetoelastic.strain_voigt.size() < 6u) {
        reason = "GPU RK magnetoelastic energy requires prescribed strain data";
        return false;
    }
    if (use_per_node_strain &&
        static_cast<uint64_t>(ctx.magnetoelastic.strain_voigt.size()) != per_node_strain_len) {
        reason = "GPU RK magnetoelastic energy requires 6 prescribed strain Voigt values per node";
        return false;
    }
    if (use_per_node_strain &&
        (gpu.magnetoelastic.strain_voigt == nullptr || !gpu.magnetoelastic.strain_uploaded ||
            gpu.magnetoelastic.strain_voigt_len != per_node_strain_len)) {
        reason = "GPU RK magnetoelastic energy requires device-resident per-node strain";
        return false;
    }
    if (gpu.materials.ms == nullptr || gpu.mesh_metrics.lumped_mass == nullptr ||
        gpu.fields.h_mel.x == nullptr || gpu.fields.h_mel.y == nullptr || gpu.fields.h_mel.z == nullptr) {
        reason = "GPU RK magnetoelastic energy requires device-resident Ms, lumped mass, and H_mel buffers";
        return false;
    }
    const double *eps = ctx.magnetoelastic.strain_voigt.data();
    fullmag_cuda_magnetoelastic_field_energy_blocks(
        gpu.magnetization.m.x,
        gpu.magnetization.m.y,
        gpu.magnetization.m.z,
        gpu.materials.ms,
        gpu.mesh_metrics.lumped_mass,
        gpu.mesh_regions.magnetic_node_mask,
        use_per_node_strain ? gpu.magnetoelastic.strain_voigt : nullptr,
        gpu.fields.h_mel.x,
        gpu.fields.h_mel.y,
        gpu.fields.h_mel.z,
        gpu.reductions.scalar_workspace,
        ctx.magnetoelastic.b1,
        ctx.magnetoelastic.b2,
        eps[0],
        eps[1],
        eps[2],
        eps[3] * 0.5,
        eps[4] * 0.5,
        eps[5] * 0.5,
        use_per_node_strain,
        n,
        stream);
    if (!cuda_launch_ok("launch GPU RK magnetoelastic energy blocks", reason)) {
        return false;
    }
    size_t reduce_bytes = static_cast<size_t>(gpu.reductions.temp_storage_bytes);
    fullmag_cuda_device_sum(
        gpu.reductions.scalar_workspace,
        blocks,
        gpu_rk_final_scalar_result(gpu, GpuFinalScalarSlot::MagnetoelasticEnergy),
        gpu.reductions.temp_storage,
        reduce_bytes,
        stream);
    if (!cuda_launch_ok("launch GPU RK magnetoelastic energy reduction", reason)) {
        return false;
    }

    return true;
}

} // namespace fullmag::fem
