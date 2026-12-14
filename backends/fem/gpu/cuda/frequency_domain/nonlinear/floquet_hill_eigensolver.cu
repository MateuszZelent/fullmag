#include "gpu/cuda/frequency_domain/nonlinear/floquet_hill_internal.cuh"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"

#include <cuComplex.h>

#include <stdexcept>

namespace fullmag::fem::nonlinear::gpu {
namespace {

struct SolverParams final {
    cusolverDnParams_t value = nullptr;
    SolverParams() { check_solver(cusolverDnCreateParams(&value), "create Xgeev parameters"); }
    ~SolverParams() { if (value) cusolverDnDestroyParams(value); }
    SolverParams(const SolverParams &) = delete;
    SolverParams &operator=(const SolverParams &) = delete;
};

struct PinnedHostWorkspace final {
    void *data = nullptr;
    std::size_t size = 0u;
    PinnedHostWorkspace(std::size_t bytes, std::size_t limit) : size(bytes)
    {
        if (bytes > limit) throw std::runtime_error("Xgeev host workspace exceeds its configured bound");
        if (bytes != 0u) check_cuda(cudaHostAlloc(&data, bytes, cudaHostAllocPortable),
                                   "allocate pinned Xgeev host workspace");
    }
    ~PinnedHostWorkspace() { if (data) cudaFreeHost(data); }
    PinnedHostWorkspace(const PinnedHostWorkspace &) = delete;
    PinnedHostWorkspace &operator=(const PinnedHostWorkspace &) = delete;
};

} // namespace

void solve_fp64_hill_xgeev(
    Workspace &workspace, int dimension, Complex64 *matrix,
    Complex64 *eigenvalues, Complex64 *eigenvectors, int *info,
    std::size_t host_workspace_byte_limit)
{
    SolverParams params;
    std::size_t device_workspace_bytes = 0u;
    std::size_t host_workspace_bytes = 0u;
    check_solver(cusolverDnXgeev_bufferSize(workspace.solver(), params.value,
        CUSOLVER_EIG_MODE_NOVECTOR, CUSOLVER_EIG_MODE_VECTOR, dimension, CUDA_C_64F,
        matrix, dimension, CUDA_C_64F, eigenvalues, CUDA_C_64F, nullptr, 1,
        CUDA_C_64F, eigenvectors, dimension, CUDA_C_64F,
        &device_workspace_bytes, &host_workspace_bytes),
        "query FP64 Xgeev workspace");
    StorageEstimate estimate;
    estimate.add<unsigned char>(device_workspace_bytes);
    estimate.require_available("GPU Xgeev additional device workspace");
    Buffer<unsigned char> device_workspace(workspace, device_workspace_bytes);
    PinnedHostWorkspace host_workspace(host_workspace_bytes, host_workspace_byte_limit);
    {
        ScopedTimer timer(workspace, workspace.stats().linear_solve_seconds);
        check_solver(cusolverDnXgeev(workspace.solver(), params.value,
            CUSOLVER_EIG_MODE_NOVECTOR, CUSOLVER_EIG_MODE_VECTOR, dimension,
            CUDA_C_64F, matrix, dimension, CUDA_C_64F, eigenvalues, CUDA_C_64F,
            nullptr, 1, CUDA_C_64F, eigenvectors, dimension,
            CUDA_C_64F, device_workspace.data(), device_workspace_bytes,
            host_workspace.data, host_workspace.size, info),
            "run default ALG_0 FP64 Xgeev on GPU Hill matrix");
        ++workspace.stats().linear_solve_count;
    }
}

} // namespace fullmag::fem::nonlinear::gpu
