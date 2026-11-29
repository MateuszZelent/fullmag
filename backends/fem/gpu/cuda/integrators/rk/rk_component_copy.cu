// ── GPU CUDA RK component copy source contract ────────────────────────
// This source owns component-field device copies and device-to-host AoS
// downloads used by device-resident RK. It does not own scalar readback, RK
// orchestration, RHS assembly, adaptive policy, interaction kernels, or C ABI
// entrypoints.

#include "gpu/cuda/integrators/rk/rk_component_copy.hpp"

#include "context.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"

namespace fullmag::fem {

namespace {

constexpr int kPackBlockSize = 256;

__global__ void rk_pack_soa_to_aos_kernel(
    const double *__restrict__ x,
    const double *__restrict__ y,
    const double *__restrict__ z,
    double *__restrict__ aos_xyz,
    uint64_t node_count)
{
    const uint64_t i =
        static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < node_count) {
        const uint64_t base = i * 3ull;
        aos_xyz[base + 0ull] = x[i];
        aos_xyz[base + 1ull] = y[i];
        aos_xyz[base + 2ull] = z[i];
    }
}

bool cuda_ok(cudaError_t rc, const char *operation, std::string &reason)
{
    if (rc == cudaSuccess) {
        return true;
    }
    reason = std::string(operation) + " failed: " + cudaGetErrorString(rc);
    return false;
}

} // namespace

bool gpu_rk_copy_component_device(
    const FemGpuComponentField &src,
    FemGpuComponentField &dst,
    uint64_t node_count,
    cudaStream_t stream,
    const char *operation,
    std::string &reason)
{
    const size_t bytes = static_cast<size_t>(node_count) * sizeof(double);
    if (!cuda_ok(
            cudaMemcpyAsync(dst.x, src.x, bytes, cudaMemcpyDeviceToDevice, stream),
            operation,
            reason) ||
        !cuda_ok(
            cudaMemcpyAsync(dst.y, src.y, bytes, cudaMemcpyDeviceToDevice, stream),
            operation,
            reason) ||
        !cuda_ok(
            cudaMemcpyAsync(dst.z, src.z, bytes, cudaMemcpyDeviceToDevice, stream),
            operation,
            reason)) {
        return false;
    }
    return true;
}

bool gpu_rk_download_component_device_to_aos(
    Context &ctx,
    const FemGpuComponentField &src,
    std::vector<double> &out_xyz,
    cudaStream_t stream,
    const char *operation,
    std::string &reason)
{
    auto &gpu = ctx.gpu_state.device;
    if (src.x == nullptr || src.y == nullptr || src.z == nullptr) {
        reason = std::string(operation) + " requires allocated source component buffers";
        return false;
    }
    out_xyz.resize(static_cast<size_t>(gpu.lifecycle.dof_len));
    const size_t node_count = static_cast<size_t>(gpu.lifecycle.node_count);
    const size_t component_bytes = node_count * sizeof(double);
    if (node_count == 0u) {
        return true;
    }
    if (gpu.packed_field_download.aos_device != nullptr &&
        gpu.packed_field_download.dof_len == gpu.lifecycle.dof_len) {
        const unsigned int blocks = static_cast<unsigned int>(
            (gpu.lifecycle.node_count + static_cast<uint64_t>(kPackBlockSize) - 1ull) /
            static_cast<uint64_t>(kPackBlockSize));
        rk_pack_soa_to_aos_kernel<<<blocks, kPackBlockSize, 0, stream>>>(
            src.x,
            src.y,
            src.z,
            gpu.packed_field_download.aos_device,
            gpu.lifecycle.node_count);
        if (!cuda_ok(cudaPeekAtLastError(), operation, reason) ||
            !cuda_ok(
                cudaMemcpyAsync(
                    out_xyz.data(),
                    gpu.packed_field_download.aos_device,
                    component_bytes * 3u,
                    cudaMemcpyDeviceToHost,
                    stream),
                operation,
                reason)) {
            return false;
        }
    } else {
        const size_t host_pitch = 3u * sizeof(double);
        if (!cuda_ok(cudaMemcpy2DAsync(
                    out_xyz.data() + 0u,
                    host_pitch,
                    src.x,
                    sizeof(double),
                    sizeof(double),
                    node_count,
                    cudaMemcpyDeviceToHost,
                    stream),
                operation,
                reason) ||
            !cuda_ok(cudaMemcpy2DAsync(
                    out_xyz.data() + 1u,
                    host_pitch,
                    src.y,
                    sizeof(double),
                    sizeof(double),
                    node_count,
                    cudaMemcpyDeviceToHost,
                    stream),
                operation,
                reason) ||
            !cuda_ok(cudaMemcpy2DAsync(
                    out_xyz.data() + 2u,
                    host_pitch,
                    src.z,
                    sizeof(double),
                    sizeof(double),
                    node_count,
                    cudaMemcpyDeviceToHost,
                    stream),
                operation,
                reason)) {
            return false;
        }
    }
    if (!cuda_ok(cudaStreamSynchronize(stream), operation, reason)) {
        return false;
    }
    record_device_to_host(ctx.transfer_audit.audit, static_cast<uint64_t>(component_bytes) * 3ull);
    return true;
}

} // namespace fullmag::fem
