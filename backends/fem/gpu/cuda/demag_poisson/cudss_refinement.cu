#include "gpu/cuda/demag_poisson/demag_kernels.hpp"

namespace fullmag::fem {
namespace {

constexpr int kBlockSize = 256;

__global__ void scale_residual(const double *residual, float *rhs, int rows, int exponent)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < rows) {
        rhs[i] = static_cast<float>(ldexp(residual[i], -exponent));
    }
}

__global__ void subtract_correction(
    const float *correction, double *solution, int rows, int exponent)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < rows) {
        // HYPRE stores K*x - b. Widen before restoring the original scale.
        solution[i] -= ldexp(static_cast<double>(correction[i]), exponent);
    }
}

} // namespace

cudaError_t demag_scale_residual_fp32(
    const double *residual, float *rhs, int rows, int exponent, cudaStream_t stream)
{
    scale_residual<<<1 + (rows - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        residual, rhs, rows, exponent);
    return cudaGetLastError();
}

cudaError_t demag_subtract_correction_fp64(
    const float *correction, double *solution, int rows, int exponent, cudaStream_t stream)
{
    subtract_correction<<<1 + (rows - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        correction, solution, rows, exponent);
    return cudaGetLastError();
}

} // namespace fullmag::fem
