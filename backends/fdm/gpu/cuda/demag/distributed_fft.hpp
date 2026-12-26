#pragma once

#include "fullmag_fdm.h"

#include <string>

#if FULLMAG_HAS_CUDA
#include <cufft.h>
#endif

namespace fullmag {
namespace fdm {

// Private qualification entry point. The caller owns an idle, dedicated
// single-grid CUDA handle on visible device 0, and 3*cell_count host doubles.
// devices=parts=1 runs the stock batched plan. Only devices=1 may emulate
// multiple parts. The caller must exclusively own the participating devices.
bool measure_demag_fft_2d(
    fullmag_fdm_backend *handle, int devices, int parts, int repetitions,
    double *out_xyz, double &seconds_per_field, std::string &error);

struct Context;
struct DistributedFFT2D;

// Attach once before the first step of a dedicated FP64 Heun handle.
// Use (2,2) or (4,4) for physical devices. (1,2) and (1,4) are test-only
// logical decompositions. The caller exclusively owns these GPUs until
// fullmag_fdm_backend_destroy. Failure leaves the handle unconfigured.
bool enable_distributed_heun_2d(
    fullmag_fdm_backend *handle, int devices, int parts, std::string &error);
void release_distributed_fft_2d(Context &ctx);
void launch_demag_field_fp64_with_plan(Context &ctx, DistributedFFT2D *distributed);
bool execute_distributed_fft_2d(Context &ctx, DistributedFFT2D &plan);

#if FULLMAG_HAS_CUDA
void launch_partition_tensor_fp64(
    cufftDoubleComplex *field, const cufftDoubleComplex *kernel,
    int count, cudaStream_t stream);
#endif

} // namespace fdm
} // namespace fullmag
