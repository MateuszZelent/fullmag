#pragma once

/*
 * Lightweight dispatch surface for the strict GPU Fredkin-Koehler runtime.
 *
 * Keep CUDA RK translation units independent of the MFEM implementation
 * headers owned by fem_bem.hpp.
 */

#include "gpu/cuda/state/component_field.hpp"

#include <cstdint>
#include <string>

namespace fullmag::fem {

struct Context;

bool gpu_demag_fem_bem_initialize(Context &ctx, std::string &error);
void gpu_demag_fem_bem_destroy(Context &ctx);
bool gpu_demag_fem_bem_ready(const Context &ctx);
uint64_t gpu_demag_fem_bem_device_bytes(const Context &ctx);
const char *gpu_demag_fem_bem_operator_mode(const Context &ctx);

bool compute_device_demag_fem_bem_for_device_stage(
    Context &ctx,
    const FemGpuComponentField &m,
    void *raw_stream,
    bool reset_initial_solution,
    bool field_and_recovered_energy,
    uint32_t purpose,
    bool has_stage_time,
    double stage_time_s,
    double step_dt_s,
    std::string &reason);

inline bool compute_device_demag_fem_bem_for_device_stage(
    Context &ctx,
    const FemGpuComponentField &m,
    void *raw_stream,
    bool reset_initial_solution,
    bool field_and_recovered_energy,
    std::string &reason)
{
    // Matches GpuDemagSolvePurpose::ObservableRefresh (static_asserted in fem_bem.cpp).
    constexpr uint32_t kObservableRefreshPurpose = 4u;
    return compute_device_demag_fem_bem_for_device_stage(
        ctx,
        m,
        raw_stream,
        reset_initial_solution,
        field_and_recovered_energy,
        kObservableRefreshPurpose,
        false,
        0.0,
        0.0,
        reason);
}

bool gpu_demag_fem_bem_predictor_commit_accepted(
    Context &ctx,
    double endpoint_time_s,
    uint64_t operator_signature,
    void *raw_stream,
    std::string &reason);

void gpu_demag_fem_bem_predictor_invalidate(Context &ctx) noexcept;

bool recover_device_demag_fem_bem_field_device(
    Context &ctx,
    void *raw_stream,
    std::string &reason);

} // namespace fullmag::fem
