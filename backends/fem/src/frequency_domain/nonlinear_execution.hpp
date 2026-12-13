#pragma once

#include "fullmag_fem_nonlinear_gpu.h"
#include "backend_handle.hpp"

#include <string>
#include <type_traits>

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"
#if FULLMAG_FEM_NONLINEAR_CUDA
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"
#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"
#endif
#endif

void fullmag_fem_set_global_error(const std::string &message);
void fullmag_fem_set_handle_error(fullmag_fem_backend *handle, const std::string &message);

namespace fullmag::fem::nonlinear::abi {

// Share ABI validation and result serialization. A lane owns exactly one field
// provider. The GPU specialization cannot bind a CPU field or solver callback.
template <bool Device>
struct Execution;

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
template <>
struct Execution<false> {
    FemOrbitField field;

    explicit Execution(Context &context) : field(context) {}
    void prepared() const {}
    void finish(fullmag_fem_nonlinear_gpu_receipt_v1 *) const {}
};

#if FULLMAG_FEM_NONLINEAR_CUDA
template <>
struct Execution<true> {
    gpu::Workspace workspace;
    const gpu::Workspace::Clock::time_point start = gpu::Workspace::Clock::now();
    gpu::OrbitField field;

    explicit Execution(Context &context)
        : workspace(context.mfem_context.selected_device_index), field(context, workspace) {}

    void prepared() {
        workspace.synchronize();
        workspace.stats().preparation_seconds += gpu::Workspace::elapsed(start);
    }
    void finish(fullmag_fem_nonlinear_gpu_receipt_v1 *receipt) {
        *receipt = workspace.finish();
    }
};
#endif
#endif

template <class Function>
int invoke_gpu(fullmag_fem_backend *handle, fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
               Function invoke) {
    if (receipt) *receipt = {};
    if (!handle) {
        fullmag_fem_set_global_error("nonlinear FEM GPU execution requires a backend handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!receipt) {
        fullmag_fem_set_handle_error(handle, "nonlinear FEM GPU execution requires a receipt");
        return FULLMAG_FEM_ERR_INVALID;
    }
#if FULLMAG_FEM_NONLINEAR_CUDA
    const auto &ctx = handle->context;
    if (!ctx.mfem_context.ready || !mfem_device_requests_gpu(ctx) ||
        ctx.mfem_context.selected_device_index < 0 || ctx.base_plan.fe_order != 1 ||
        ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
        fullmag_fem_set_handle_error(handle, "nonlinear FEM GPU requires an initialized CUDA P1 FP64 context");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return invoke(std::true_type{});
#else
    (void)invoke;
    fullmag_fem_set_handle_error(handle, "nonlinear FEM GPU requires the CUDA MFEM build with PETSc/SLEPc");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

} // namespace fullmag::fem::nonlinear::abi
