#pragma once

#include "cpu/mfem/transport/tier2_spin_transport.hpp"
#include "fullmag_fem_tier2_spin_transport.h"

#include <string>

namespace fullmag::fem {
struct Context;
struct FemGpuComponentField;
} // namespace fullmag::fem

namespace fullmag::fem::transport {

#if !defined(FULLMAG_HAS_CUDA_RUNTIME) || !FULLMAG_HAS_CUDA_RUNTIME

inline bool gpu_tier2_spin_transport_available() noexcept
{
    return false;
}

inline bool gpu_tier2_spin_transport_ready(const Context &) noexcept
{
    return false;
}

inline bool gpu_tier2_spin_transport_initialize(
    Context &,
    const Tier2PrecomputedData &,
    std::string &error,
    int *error_code_out = nullptr)
{
    error = "FEM GPU Tier-2 spin transport requires CUDA + cuDSS";
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return false;
}

inline void gpu_tier2_spin_transport_release(Context &) noexcept {}

inline bool gpu_tier2_spin_transport_evaluate_stage(
    Context &,
    const FemGpuComponentField &,
    void *,
    double,
    std::string &reason)
{
    reason = "FEM GPU Tier-2 spin transport requires CUDA + cuDSS";
    return false;
}

inline bool gpu_rk_add_tier2_spin_transport_torque(
    Context &,
    const FemGpuComponentField &,
    FemGpuComponentField &,
    void *,
    int,
    std::string &reason)
{
    reason = "FEM GPU Tier-2 spin transport requires CUDA + cuDSS";
    return false;
}

inline bool gpu_tier2_spin_transport_copy_transaction_state(
    Context &,
    bool,
    void *,
    std::string &)
{
    return true;
}

inline bool gpu_tier2_spin_transport_commit_accepted_step(
    Context &,
    double,
    double,
    void *,
    std::string &)
{
    return true;
}

inline bool gpu_tier2_spin_transport_sync_host_state(
    Context &,
    std::string &error)
{
    error = "FEM GPU Tier-2 spin transport requires CUDA + cuDSS";
    return false;
}

#else

bool gpu_tier2_spin_transport_available() noexcept;
bool gpu_tier2_spin_transport_ready(const Context &ctx) noexcept;

bool gpu_tier2_spin_transport_initialize(
    Context &ctx,
    const Tier2PrecomputedData &data,
    std::string &error,
    int *error_code_out = nullptr);

void gpu_tier2_spin_transport_release(Context &ctx) noexcept;

bool gpu_tier2_spin_transport_evaluate_stage(
    Context &ctx,
    const FemGpuComponentField &m,
    void *stream_ptr,
    double evaluation_time_s,
    std::string &reason);

bool gpu_rk_add_tier2_spin_transport_torque(
    Context &ctx,
    const FemGpuComponentField &m,
    FemGpuComponentField &rhs,
    void *stream_ptr,
    int n,
    std::string &reason);

bool gpu_tier2_spin_transport_copy_transaction_state(
    Context &ctx,
    bool restore,
    void *stream_ptr,
    std::string &error);

bool gpu_tier2_spin_transport_commit_accepted_step(
    Context &ctx,
    double t_n,
    double dt,
    void *stream_ptr,
    std::string &error);

bool gpu_tier2_spin_transport_sync_host_state(
    Context &ctx,
    std::string &error);

#endif

} // namespace fullmag::fem::transport

namespace fullmag::fem {
using transport::gpu_tier2_spin_transport_available;
using transport::gpu_tier2_spin_transport_ready;
using transport::gpu_tier2_spin_transport_initialize;
using transport::gpu_tier2_spin_transport_release;
using transport::gpu_tier2_spin_transport_evaluate_stage;
using transport::gpu_rk_add_tier2_spin_transport_torque;
using transport::gpu_tier2_spin_transport_copy_transaction_state;
using transport::gpu_tier2_spin_transport_commit_accepted_step;
using transport::gpu_tier2_spin_transport_sync_host_state;
} // namespace fullmag::fem
