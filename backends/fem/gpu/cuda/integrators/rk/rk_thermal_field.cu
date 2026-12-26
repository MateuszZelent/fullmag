/*
 * GPU CUDA RK thermal local field source contract.
 *
 * This source owns deterministic Brown thermal field validation and kernel
 * launch for the device-resident RK local-field path. It does not own generic
 * local-field orchestration, H_eff accumulation, LLG RHS evaluation, RK step
 * scheduling, final statistics, GPU RK planning, or C ABI entrypoints.
 */

#include "gpu/cuda/integrators/rk/rk_thermal_field.hpp"

#include "context.hpp"
#include "gpu/cuda/interactions/thermal/thermal_kernels.hpp"

#include <cuda_runtime.h>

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

bool gpu_rk_compute_thermal_field_contribution(
    Context &ctx,
    cudaStream_t stream,
    int n,
    std::string &reason)
{
    if (ctx.thermal_brown.temperature <= 0.0) {
        return true;
    }

    auto &gpu = ctx.gpu_state.device;
    if (ctx.thermal_brown.seed == 0) {
        reason = "GPU RK thermal field requires deterministic thermal seed";
        return false;
    }
    if (ctx.adaptive_dt.current_dt <= 0.0) {
        reason = "GPU RK thermal field requires positive timestep";
        return false;
    }
    if (gpu.materials.ms == nullptr || gpu.materials.alpha == nullptr || gpu.mesh_metrics.node_volumes == nullptr ||
        gpu.fields.h_therm.x == nullptr || gpu.fields.h_therm.y == nullptr || gpu.fields.h_therm.z == nullptr) {
        reason = "GPU RK thermal field requires device-resident Ms, alpha, node volumes, and H_therm buffers";
        return false;
    }
    const bool use_alpha_field = !ctx.material_fields.alpha_field.empty();
    const bool use_ms_weighted_moment = ctx.material_fields.runtime.has_value();
    if (use_ms_weighted_moment &&
        (!gpu.mesh_metrics.ms_weighted_node_volumes_uploaded ||
         gpu.mesh_metrics.ms_weighted_node_volumes == nullptr)) {
        reason = "GPU RK thermal field requires uploaded variational Ms-weighted nodal moments";
        return false;
    }
    if (gpu.fields.h_therm_cache_valid &&
        gpu.fields.h_therm_cached_seed == ctx.thermal_brown.seed &&
        gpu.fields.h_therm_cached_step_count == ctx.state.step_count &&
        gpu.fields.h_therm_cached_dt == ctx.adaptive_dt.current_dt &&
        gpu.fields.h_therm_cached_temperature == ctx.thermal_brown.temperature &&
        gpu.fields.h_therm_cached_gamma == ctx.material_fields.material.gyromagnetic_ratio &&
        gpu.fields.h_therm_cached_damping == ctx.material_fields.material.damping &&
        gpu.fields.h_therm_cached_use_alpha_field == use_alpha_field &&
        gpu.fields.h_therm_cached_use_ms_weighted_moment == use_ms_weighted_moment &&
        gpu.fields.h_therm_cached_node_count == n) {
        return true;
    }
    fullmag_cuda_thermal_field_blocks(
        gpu.materials.ms,
        gpu.materials.alpha,
        gpu.mesh_metrics.node_volumes,
        gpu.mesh_regions.magnetic_node_mask,
        gpu.fields.h_therm.x,
        gpu.fields.h_therm.y,
        gpu.fields.h_therm.z,
        nullptr,
        ctx.material_fields.material.gyromagnetic_ratio,
        ctx.material_fields.material.damping,
        ctx.thermal_brown.temperature,
        ctx.adaptive_dt.current_dt,
        ctx.thermal_brown.seed,
        ctx.thermal_brown.interval_offset + ctx.state.step_count,
        use_alpha_field,
        n,
        stream,
        use_ms_weighted_moment ? gpu.mesh_metrics.ms_weighted_node_volumes : nullptr);
    if (!cuda_launch_ok("launch GPU RK deterministic thermal field", reason)) {
        gpu.fields.h_therm_cache_valid = false;
        return false;
    }
    gpu.fields.h_therm_cache_valid = true;
    gpu.fields.h_therm_cached_seed = ctx.thermal_brown.seed;
    gpu.fields.h_therm_cached_step_count = ctx.state.step_count;
    gpu.fields.h_therm_cached_dt = ctx.adaptive_dt.current_dt;
    gpu.fields.h_therm_cached_temperature = ctx.thermal_brown.temperature;
    gpu.fields.h_therm_cached_gamma = ctx.material_fields.material.gyromagnetic_ratio;
    gpu.fields.h_therm_cached_damping = ctx.material_fields.material.damping;
    gpu.fields.h_therm_cached_use_alpha_field = use_alpha_field;
    gpu.fields.h_therm_cached_use_ms_weighted_moment = use_ms_weighted_moment;
    gpu.fields.h_therm_cached_node_count = n;
    gpu.fields.h_therm_kernel_launches += 1u;

    return true;
}

} // namespace fullmag::fem
