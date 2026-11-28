/*
 * GPU CUDA RK effective field accumulation source contract.
 *
 * This source owns H_eff accumulation for the device-resident RK RHS: base
 * exchange/demag/external composition, local field additions, DMI additions,
 * and specialized interaction accumulation delegation. It does not own local
 * field generation, exchange, demag dispatch, LLG RHS evaluation, direct torque
 * terms, RK step scheduling, final statistics, GPU RK planning, or C ABI
 * entrypoints.
 */

#include "gpu/cuda/integrators/rk/rk_effective_field.hpp"

#include "context.hpp"
#include "gpu/cuda/fields/vector_field_kernels.hpp"
#include "gpu/cuda/integrators/rk/rk_oersted_field.hpp"
#include "gpu/cuda/interactions/zeeman/regional_field_kernels.cuh"
#include "gpu/cuda/mechanics/mechanical_state.hpp"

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

bool gpu_rk_accumulate_effective_field(
    Context &ctx,
    cudaStream_t stream,
    int n,
    double evaluation_time_s,
    const char *base_label,
    std::string &reason)
{
    auto &gpu = ctx.gpu_state.device;
    // The resolved plan, not buffer allocation, owns whether the uniform
    // external field participates in H_eff. Regional drives are materialized
    // separately below and must not be inferred from this flag.
    const bool has_external_field = ctx.zeeman.has_external_field;
    fullmag_cuda_accumulate_heff(gpu.fields.h_ex.x, gpu.fields.h_demag.x, gpu.fields.h_ext.x, gpu.fields.h_eff.x, n, has_external_field, stream);
    fullmag_cuda_accumulate_heff(gpu.fields.h_ex.y, gpu.fields.h_demag.y, gpu.fields.h_ext.y, gpu.fields.h_eff.y, n, has_external_field, stream);
    fullmag_cuda_accumulate_heff(gpu.fields.h_ex.z, gpu.fields.h_demag.z, gpu.fields.h_ext.z, gpu.fields.h_eff.z, n, has_external_field, stream);
    if (!cuda_launch_ok(base_label, reason)) {
        return false;
    }
    if (!gpu_regional_field_drive_materialize_and_accumulate(
            ctx, stream, n, evaluation_time_s, true, reason)) {
        return false;
    }
    if (ctx.anisotropy.uniaxial_enabled) {
        fullmag_cuda_add_field_inplace(gpu.fields.h_ani.x, gpu.fields.h_eff.x, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_ani.y, gpu.fields.h_eff.y, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_ani.z, gpu.fields.h_eff.z, n, stream);
        if (!cuda_launch_ok("launch GPU RK uniaxial anisotropy h_eff accumulation", reason)) {
            return false;
        }
    }
    if (ctx.anisotropy.cubic_enabled) {
        fullmag_cuda_add_field_inplace(gpu.fields.h_cubic_ani.x, gpu.fields.h_eff.x, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_cubic_ani.y, gpu.fields.h_eff.y, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_cubic_ani.z, gpu.fields.h_eff.z, n, stream);
        if (!cuda_launch_ok("launch GPU RK cubic anisotropy h_eff accumulation", reason)) {
            return false;
        }
    }
    if (ctx.dmi.interfacial_enabled || ctx.dmi.rotated_interfacial_enabled) {
        fullmag_cuda_add_field_inplace(gpu.fields.h_dmi.x, gpu.fields.h_eff.x, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_dmi.y, gpu.fields.h_eff.y, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_dmi.z, gpu.fields.h_eff.z, n, stream);
        if (!cuda_launch_ok("launch GPU RK interfacial DMI h_eff accumulation", reason)) {
            return false;
        }
    }
    if (ctx.dmi.bulk_enabled) {
        fullmag_cuda_add_field_inplace(gpu.fields.h_bulk_dmi.x, gpu.fields.h_eff.x, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_bulk_dmi.y, gpu.fields.h_eff.y, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_bulk_dmi.z, gpu.fields.h_eff.z, n, stream);
        if (!cuda_launch_ok("launch GPU RK bulk DMI h_eff accumulation", reason)) {
            return false;
        }
    }
    if (!gpu_rk_accumulate_oersted_field(ctx, stream, n, evaluation_time_s, reason)) {
        return false;
    }
    if (ctx.magnetoelastic.enabled || gpu_mechanics_is_active(ctx)) {
        fullmag_cuda_add_field_inplace(gpu.fields.h_mel.x, gpu.fields.h_eff.x, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_mel.y, gpu.fields.h_eff.y, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_mel.z, gpu.fields.h_eff.z, n, stream);
        if (!cuda_launch_ok("launch GPU RK magnetoelastic h_eff accumulation", reason)) {
            return false;
        }
    }
    if (ctx.thermal_brown.temperature > 0.0) {
        fullmag_cuda_add_field_inplace(gpu.fields.h_therm.x, gpu.fields.h_eff.x, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_therm.y, gpu.fields.h_eff.y, n, stream);
        fullmag_cuda_add_field_inplace(gpu.fields.h_therm.z, gpu.fields.h_eff.z, n, stream);
        if (!cuda_launch_ok("launch GPU RK thermal h_eff accumulation", reason)) {
            return false;
        }
    }
    return true;
}

} // namespace fullmag::fem
