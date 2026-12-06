#pragma once

#include "cpu/mfem/transport/mtj_circuit_bridge.hpp"
#include "fullmag_fem_mtj_transport.h"

#include <array>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;
struct FemGpuComponentField;
struct InterfaceSttRuntimeState;

namespace transport {

struct GpuInterfaceSttState;
struct GpuTunnelTransportState;

struct TunnelGapFacetInput {
    uint32_t facet_idx = 0u;
    double cx = 0.0;
    double cy = 0.0;
    double cz = 0.0;
    double dx = 0.0;
    double dy = 0.0;
    double dz = 0.0;
};

struct TunnelBarrierGpuBuildInput {
    uint32_t n_nodes = 0u;
    std::vector<uint8_t> active_dof;
    std::vector<uint8_t> m_validation_dof;
    std::vector<uint8_t> is_essential;
    const uint32_t *minus_term_nodes = nullptr;
    size_t minus_term_node_count = 0u;
    const uint32_t *plus_term_nodes = nullptr;
    size_t plus_term_node_count = 0u;
    const uint32_t *barrier_node_indices = nullptr;
    size_t barrier_node_count = 0u;

    const std::vector<std::array<uint32_t, 3>> *minus_facets = nullptr;
    const std::vector<std::array<uint32_t, 3>> *plus_facets = nullptr;
    const std::vector<double> *facet_areas = nullptr;
    double total_area = 0.0;
    const std::vector<uint32_t> *vcma_facet_to_barrier_facet = nullptr;

    // Full CSR of constant bulk conductivity matrix K_bulk
    const int *k_bulk_row_ptr = nullptr;
    const int *k_bulk_col_idx = nullptr;
    const double *k_bulk_vals = nullptr;

    // Flattened Oersted geometry
    const double *node_coords_xyz = nullptr;
    std::vector<double> elem_sigma;
    std::vector<uint32_t> elem_dof_offsets;
    std::vector<int32_t> elem_dofs;
    std::vector<double> elem_center_dshape_xyz;
    std::vector<double> qpt_pos_x;
    std::vector<double> qpt_pos_y;
    std::vector<double> qpt_pos_z;
    std::vector<double> qpt_w_det_j;
    std::vector<uint32_t> qpt_elem_idx;
    std::vector<uint32_t> qpt_dshape_offsets;
    std::vector<double> qpt_dshape_xyz;
    std::vector<double> lead_pos_x;
    std::vector<double> lead_pos_y;
    std::vector<double> lead_pos_z;
    std::vector<double> lead_wq_area;
    std::vector<uint32_t> lead_elem_idx;
    std::vector<uint8_t> lead_is_top;
    std::vector<TunnelGapFacetInput> gap_facets;

    // Physical-spacer 2B volumetric barrier topology (empty when 2A)
    bool is_volumetric_2b = false;
    double barrier_thickness_m = 0.0;
    std::vector<uint32_t> bar_elem_dofs;
    std::vector<uint32_t> bar_elem_facet_idx;
    std::vector<double> bar_elem_k_unit;
    std::vector<double> bar_elem_flux_vec;

    const InterfaceSttRuntimeState *stt = nullptr;
};

#if !defined(FULLMAG_HAS_CUDA_RUNTIME) || !FULLMAG_HAS_CUDA_RUNTIME

inline bool gpu_tunnel_transport_available() noexcept
{
    return false;
}

inline bool gpu_tunnel_transport_ready(const Context &) noexcept
{
    return false;
}

inline bool gpu_tunnel_transport_initialize(
    Context &,
    const TunnelBarrierGpuBuildInput &,
    std::string &error,
    int *error_code_out = nullptr)
{
    error = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return false;
}

inline bool gpu_tunnel_transport_configure_circuit(
    Context &,
    const MtjCircuitBridgeConfig *,
    bool,
    uint32_t,
    const std::vector<double> &,
    std::string &error,
    int *error_code_out = nullptr)
{
    error = "FEM GPU MTJ ExternalCircuit DAE requires CUDA + cuDSS";
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return false;
}

inline void gpu_tunnel_transport_clear_circuit_and_oersted(Context &) noexcept {}

inline bool gpu_tunnel_transport_invalidate_solution(
    Context &,
    std::string &)
{
    return true;
}

inline bool gpu_tunnel_transport_evaluate_stage(
    Context &,
    const FemGpuComponentField &,
    void *,
    double,
    double,
    bool,
    std::string &reason)
{
    reason = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    return false;
}

inline bool gpu_tunnel_transport_accumulate_oersted_heff(
    const Context &,
    void *,
    int,
    std::string &reason)
{
    reason = "FEM GPU MTJ Oersted requires CUDA + cuDSS";
    return false;
}

inline bool gpu_tunnel_transport_check_step_abort(
    Context &,
    void *,
    std::string &reason)
{
    reason = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    return false;
}

inline bool gpu_tunnel_transport_commit_accepted_step(
    Context &,
    double,
    double,
    void *,
    std::string &reason)
{
    reason = "FEM GPU MTJ ExternalCircuit DAE requires CUDA + cuDSS";
    return false;
}

inline bool gpu_tunnel_transport_copy_transaction_state(
    Context &,
    bool,
    void *,
    std::string &reason)
{
    reason = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    return false;
}

inline bool gpu_tunnel_transport_sync_host_state(
    Context &,
    std::string &error)
{
    error = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    return false;
}

inline bool gpu_tunnel_transport_copy_potential_to_host(
    Context &,
    double *,
    uint64_t,
    double *,
    uint64_t,
    std::string &error)
{
    error = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    return false;
}

inline bool gpu_tunnel_transport_query_electrical_observables(
    const Context &,
    fullmag_mtj_circuit_stage_state_v1 *,
    fullmag_mtj_electrical_observables_v1 *,
    double *,
    std::string &error)
{
    error = "FEM GPU MTJ electrical observables query requires CUDA + cuDSS";
    return false;
}

inline const double *gpu_tunnel_transport_device_delta_phi_ptr(const Context &) noexcept
{
    return nullptr;
}

inline const double *gpu_tunnel_transport_device_vcma_delta_phi_ptr(const Context &) noexcept
{
    return nullptr;
}

inline std::shared_ptr<GpuInterfaceSttState> gpu_tunnel_transport_interface_stt_state(
    const Context &) noexcept
{
    return nullptr;
}

#else

bool gpu_tunnel_transport_available() noexcept;

bool gpu_tunnel_transport_ready(const Context &ctx) noexcept;

bool gpu_tunnel_transport_initialize(
    Context &ctx,
    const TunnelBarrierGpuBuildInput &in,
    std::string &error,
    int *error_code_out = nullptr);

bool gpu_tunnel_transport_configure_circuit(
    Context &ctx,
    const MtjCircuitBridgeConfig *circuit_cfg_or_null,
    bool oersted_enabled,
    uint32_t oersted_lead_closure,
    const std::vector<double> &field_line_h_basis_xyz,
    std::string &error,
    int *error_code_out = nullptr);

void gpu_tunnel_transport_clear_circuit_and_oersted(Context &ctx) noexcept;

bool gpu_tunnel_transport_invalidate_solution(
    Context &ctx,
    std::string &error);

bool gpu_tunnel_transport_evaluate_stage(
    Context &ctx,
    const FemGpuComponentField &m,
    void *raw_stream,
    double evaluation_time_s,
    double dt_stage_s,
    bool is_configure_initial_eval,
    std::string &reason);

bool gpu_tunnel_transport_accumulate_oersted_heff(
    const Context &ctx,
    void *raw_stream,
    int n,
    std::string &reason);

bool gpu_tunnel_transport_check_step_abort(
    Context &ctx,
    void *raw_stream,
    std::string &reason);

bool gpu_tunnel_transport_commit_accepted_step(
    Context &ctx,
    double t_n,
    double dt,
    void *raw_stream,
    std::string &reason);

bool gpu_tunnel_transport_copy_transaction_state(
    Context &ctx,
    bool restore,
    void *raw_stream,
    std::string &reason);

bool gpu_tunnel_transport_sync_host_state(
    Context &ctx,
    std::string &error);

bool gpu_tunnel_transport_copy_potential_to_host(
    Context &ctx,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_delta_phi_per_facet,
    uint64_t facet_len,
    std::string &error);

bool gpu_tunnel_transport_query_electrical_observables(
    const Context &ctx,
    fullmag_mtj_circuit_stage_state_v1 *out_stage_state,
    fullmag_mtj_electrical_observables_v1 *out_observables,
    double *out_r_p_ref_ohm,
    std::string &error);

const double *gpu_tunnel_transport_device_delta_phi_ptr(const Context &ctx) noexcept;
const double *gpu_tunnel_transport_device_vcma_delta_phi_ptr(const Context &ctx) noexcept;
std::shared_ptr<GpuInterfaceSttState> gpu_tunnel_transport_interface_stt_state(
    const Context &ctx) noexcept;

#endif

} // namespace transport

using transport::gpu_tunnel_transport_available;
using transport::gpu_tunnel_transport_ready;
using transport::gpu_tunnel_transport_invalidate_solution;
using transport::gpu_tunnel_transport_evaluate_stage;
using transport::gpu_tunnel_transport_accumulate_oersted_heff;
using transport::gpu_tunnel_transport_check_step_abort;
using transport::gpu_tunnel_transport_commit_accepted_step;
using transport::gpu_tunnel_transport_copy_transaction_state;
using transport::gpu_tunnel_transport_sync_host_state;
using transport::gpu_tunnel_transport_copy_potential_to_host;
using transport::gpu_tunnel_transport_query_electrical_observables;

} // namespace fullmag::fem
