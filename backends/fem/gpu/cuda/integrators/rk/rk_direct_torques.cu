/*
 * GPU CUDA RK direct torque source contract.
 *
 * This source owns direct tau contributions added to the device-resident RK
 * RHS after the LLG effective-field RHS. It delegates Slonczewski, Zhang-Li
 * STT, and prescribed-SOT validation and kernel launches. It does not own RHS
 * orchestration, exchange, demag dispatch, local field generation, H_eff
 * accumulation, LLG RHS evaluation, RK step scheduling, final statistics, GPU
 * RK planning, or C ABI entrypoints.
 */

#include "gpu/cuda/integrators/rk/rk_direct_torques.hpp"

#include "context.hpp"
#include "gpu/cuda/constraints/frozen_spins.cuh"
#include "gpu/cuda/state/device_memory.hpp"

#include "gpu/cuda/integrators/rk/rk_slonczewski_torque.hpp"
#include "gpu/cuda/integrators/rk/rk_sot_torque.hpp"
#include "gpu/cuda/integrators/rk/rk_zhang_li_torque.hpp"
#include "gpu/cuda/mechanics/mechanical_state.hpp"
#include "gpu/cuda/transport/interface_stt_gpu.hpp"
#include "gpu/cuda/transport/tier2_spin_transport_gpu.hpp"

#include <string>

namespace fullmag::fem {

bool gpu_rk_add_direct_torques(
    Context &ctx,
    const FemGpuComponentField &m,
    FemGpuComponentField &rhs,
    cudaStream_t stream,
    int n,
    double evaluation_time_s,
    std::string &reason,
    bool incoming)
{
    if (!gpu_rk_add_slonczewski_torque(ctx, m, rhs, stream, n, reason)) {
        return false;
    }
    if (!gpu_rk_add_zhang_li_torque(ctx, m, rhs, stream, n, reason)) {
        return false;
    }
    if (!gpu_rk_add_prescribed_sot_torque(
            ctx, m, rhs, stream, n, evaluation_time_s, reason, incoming)) {
        return false;
    }
    if (gpu_mechanics_has_barnett_direct_torque(ctx)) {
        if (!evaluate_gpu_mechanics_barnett_direct_torque(
                ctx, m, rhs, evaluation_time_s, stream, reason)) {
            return false;
        }
    }
    if (!gpu_rk_add_interface_stt_torque(ctx, m, rhs, stream, n, reason)) {
        return false;
    }
    if (!gpu_rk_add_tier2_spin_transport_torque(ctx, m, rhs, stream, n, reason)) {
        return false;
    }
    return true;
}

bool gpu_copy_direct_spin_torque(
    Context &ctx,
    bool prescribed_sot,
    std::vector<double> &values,
    std::string &reason)
{
    auto &gpu = ctx.gpu_state.device;
    const auto stream = static_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const int n = static_cast<int>(ctx.mesh.n_nodes);
    // Keep diagnostic RHS out of the integrator's FSAL and trial buffers.
    struct TemporaryField {
        FemGpuComponentField values{};
        ~TemporaryField() { gpu_device_free_component(values); }
    } torque;
    uint64_t bytes = 0;
    if (!gpu_device_allocate_component(torque.values, n, bytes, reason)) {
        return false;
    }
    const size_t component_bytes = static_cast<size_t>(n) * sizeof(double);
    for (double *component : {torque.values.x, torque.values.y, torque.values.z}) {
        if (const auto status = cudaMemsetAsync(component, 0, component_bytes, stream);
            status != cudaSuccess) {
            reason = std::string("zero direct spin torque buffer: ") + cudaGetErrorString(status);
            return false;
        }
    }
    const auto &m = gpu.magnetization.m;
    auto &rhs = torque.values;
    if (prescribed_sot) {
        if (!gpu_rk_add_prescribed_sot_torque(
                ctx, m, rhs, stream, n, ctx.state.current_time, reason)) {
            return false;
        }
    } else if (!gpu_rk_add_slonczewski_torque(ctx, m, rhs, stream, n, reason) ||
               !gpu_rk_add_zhang_li_torque(ctx, m, rhs, stream, n, reason)) {
        return false;
    }
    if (ctx.frozen_spins.enabled()) {
        gpu_zero_frozen_rhs(rhs, gpu.mesh_regions.frozen_mask, n, stream);
    }
    if (gpu.packed_field_download.aos_device != nullptr &&
        gpu.packed_field_download.dof_len == gpu.lifecycle.dof_len) {
        return gpu_state_download_component_aos_packed(
            gpu, rhs, values, ctx.transfer_audit.audit, stream, "direct spin torque", reason);
    }
    if (const auto status = cudaStreamSynchronize(stream); status != cudaSuccess) {
        reason = std::string("evaluate direct spin torque: ") + cudaGetErrorString(status);
        return false;
    }
    return gpu_state_download_component_aos(
        gpu, rhs, values, ctx.transfer_audit.audit, "direct spin torque", reason);
}

} // namespace fullmag::fem
