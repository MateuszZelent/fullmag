#pragma once

#include <cuda_runtime.h>

#include <cstdint>
#include <memory>
#include <string>

namespace fullmag::fem {

struct Context;
struct FemGpuComponentField;
struct InterfaceSttRuntimeState;

namespace transport {

struct GpuInterfaceSttState {
    uint64_t node_count = 0u;
    int facet_count = 0;
    bool reaction_on_reference = true;
    double dl_a1 = 0.0;
    double dl_a2 = 0.0;
    double fl_b0 = 0.0;
    double fl_b1 = 0.0;
    double fl_b2 = 0.0;
    uint64_t total_device_bytes = 0u;

    double *d_ms_weighted_node_volumes = nullptr;
    uint32_t *d_node_offsets = nullptr;
    uint32_t *d_entry_facet = nullptr;
    uint8_t *d_entry_side_corner = nullptr;

    uint32_t *d_m0 = nullptr;
    uint32_t *d_m1 = nullptr;
    uint32_t *d_m2 = nullptr;
    uint32_t *d_p0 = nullptr;
    uint32_t *d_p1 = nullptr;
    uint32_t *d_p2 = nullptr;
    double *d_area = nullptr;

    double *d_torque_g_sq = nullptr;
    double *d_reduce_partials = nullptr;
    double *d_max_torque_sq = nullptr;
    size_t reduce_capacity = 0u;

    GpuInterfaceSttState() = default;
    ~GpuInterfaceSttState();

    GpuInterfaceSttState(const GpuInterfaceSttState &) = delete;
    GpuInterfaceSttState &operator=(const GpuInterfaceSttState &) = delete;

    void release() noexcept;
};

bool gpu_interface_stt_initialize(
    const Context &ctx,
    const InterfaceSttRuntimeState &stt,
    std::shared_ptr<GpuInterfaceSttState> &out_state,
    std::string &error);

bool gpu_interface_stt_refresh_diagnostic(
    const Context &ctx,
    const GpuInterfaceSttState &state,
    const FemGpuComponentField &m,
    const double *d_delta_phi_per_facet,
    cudaStream_t stream,
    std::string &reason);

bool gpu_rk_add_interface_stt_torque(
    Context &ctx,
    const FemGpuComponentField &m,
    FemGpuComponentField &rhs,
    cudaStream_t stream,
    int n,
    std::string &reason);

bool gpu_interface_stt_download_max_torque(
    const GpuInterfaceSttState &state,
    cudaStream_t stream,
    double &out_max_torque_per_s,
    std::string &error);

} // namespace transport

using transport::gpu_rk_add_interface_stt_torque;

} // namespace fullmag::fem
