#pragma once

#include "fullmag_fem_tier2_spin_transport.h"

#include <array>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace fullmag::fem {
struct Context;
struct FemMeshRuntimeState;
} // namespace fullmag::fem

namespace fullmag::fem::transport {

struct Tier2SpinTransportSession;
struct GpuTier2SpinTransportState;

struct Tier2MixingInterfaceData {
    fullmag_fem_tier2_mixing_interface_desc_v1 desc{};
    std::vector<std::array<uint32_t, 3>> minus_facets;
    std::vector<std::array<uint32_t, 3>> plus_facets;
    std::vector<double> facet_areas_m2;
    uint32_t global_facet_offset = 0u;
};

struct Tier2CsrGatherRef {
    uint32_t obj_idx = 0u;
    uint8_t local_row = 0u;
    uint8_t local_col = 0u;
    uint16_t pad = 0u;
};

struct Tier2PrecomputedData {
    uint32_t n_nodes = 0u;
    uint32_t n_elements = 0u;
    uint32_t active_elem_count = 0u;
    uint32_t total_mixing_facets = 0u;
    uint32_t total_tunnel_facets = 0u;
    uint32_t nnz_nodal = 0u;
    uint32_t nnz_global = 0u;
    double gamma_e_rad_per_s_t = 1.76085963023e11;
    double linear_rel_tol = 1.0e-12;
    uint32_t linear_max_iters = 2000u;
    bool apply_torque_in_rk = true;

    std::vector<uint8_t> active_node;
    std::vector<uint8_t> dirichlet_mask;
    std::vector<double> dirichlet_values;
    std::vector<uint32_t> charge_dirichlet_nodes;
    std::vector<double> charge_dirichlet_values_v;
    std::vector<double> ms_weighted_node_volumes;

    // Active elements (conducting OR 2B barrier elements), indexed 0 .. active_elem_count - 1
    std::vector<fullmag_fem_tier2_element_material_v1> active_elem_materials;
    std::vector<uint8_t> active_elem_ndof;
    std::vector<uint32_t> active_elem_nodes;       // stride 8
    std::vector<uint8_t> active_elem_nq;
    std::vector<double> active_elem_w_det_j;       // stride 8
    std::vector<double> active_elem_shape;         // stride 64 (q * 8 + a)
    std::vector<double> active_elem_dshape_xyz;    // stride 192 ((q * 8 + a) * 3 + d)
    std::vector<uint32_t> active_elem_ke_offsets;  // prefix sum of ndof * ndof * 16 (len = active_elem_count + 1)
    std::vector<uint32_t> active_elem_barrier_facet; // UINT32_MAX unless 2B barrier element

    // Flattened mixing interfaces + global facet arrays
    std::vector<Tier2MixingInterfaceData> mixing_interfaces;
    std::vector<uint32_t> mix_facet_iface_idx;
    std::vector<std::array<uint32_t, 3>> mix_minus_facets;
    std::vector<std::array<uint32_t, 3>> mix_plus_facets;
    std::vector<double> mix_facet_areas_m2;

    // Optional tunnel coupling (2A broken-H1 or 2B volumetric slab)
    uint32_t tunnel_mode = FULLMAG_FEM_TIER2_TUNNEL_NONE;
    uint32_t tunnel_spin_coupling_mode = FULLMAG_FEM_TIER2_TUNNEL_SPIN_INSULATING;
    double tunnel_g_p_spm2 = 0.0;
    double tunnel_g_ap_spm2 = 0.0;
    double tunnel_barrier_thickness_m = 0.0;
    double tunnel_polarization_t = 0.0;
    std::vector<std::array<uint32_t, 3>> tunnel_minus_facets;
    std::vector<std::array<uint32_t, 3>> tunnel_plus_facets;
    std::vector<double> tunnel_facet_areas_m2;

    // Canonical sorted CSR (nodal & global byNODES 4*n_nodes)
    std::vector<int> node_row_ptr;
    std::vector<int> node_col_idx;
    std::vector<int> global_row_ptr;
    std::vector<int> global_col_idx;

    // Atomic-free deterministic gather maps per nodal pair (0 .. nnz_nodal - 1)
    std::vector<uint32_t> pair_elem_offsets;
    std::vector<Tier2CsrGatherRef> pair_elem_refs;
    std::vector<uint32_t> pair_mix_offsets;
    std::vector<Tier2CsrGatherRef> pair_mix_refs;
    std::vector<uint32_t> pair_tun_offsets;
    std::vector<Tier2CsrGatherRef> pair_tun_refs;

    // Atomic-free deterministic torque gather maps per node (0 .. n_nodes - 1)
    std::vector<uint32_t> node_elem_torque_offsets;
    std::vector<uint32_t> node_elem_torque_elem;
    std::vector<uint8_t> node_elem_torque_local_a;
    std::vector<uint32_t> node_mix_torque_offsets;
    std::vector<uint32_t> node_mix_torque_facet;
    std::vector<uint8_t> node_mix_torque_local_a;
};

/*
 * Thin Context-owned runtime handle for native Tier-2 3D coupled (Phi, mu_s)
 * Valet-Fert + broken-H1 mortar transport (`fem_charge_spin_broken_h1_mortar.v1`).
 */
struct Tier2SpinTransportRuntimeState {
    bool enabled = false;
    bool apply_torque_in_rk = true;
    bool has_valid_solution = false;
    bool last_converged = false;
    bool resolved_on_gpu = false;
    uint32_t execution_lane = FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE;
    uint32_t last_linear_iterations = 0u;
    uint64_t solve_count = 0u;
    double relative_residual = 0.0;
    double max_onsager_asymmetry = 0.0;
    double total_charge_current_a = 0.0;
    double max_torque_per_s = 0.0;
    double torque_balance_rel_error = 0.0;
    std::string resolved_solver;
    std::vector<double> potential_v;
    std::vector<double> mu_s_xyz;
    std::vector<double> torque_g_xyz_per_s;
    std::vector<fullmag_fem_tier2_interface_obs_v1> interface_obs;
    std::shared_ptr<Tier2SpinTransportSession> session;
    std::shared_ptr<GpuTier2SpinTransportState> gpu;
};

bool configure_tier2_spin_transport(
    Context &ctx,
    const fullmag_fem_tier2_spin_config_v1 *config,
    std::string &error,
    int *error_code_out = nullptr);

// Copy CPU solver state for an observation without modifying the live session.
bool clone_tier2_spin_transport_for_snapshot(
    const Tier2SpinTransportRuntimeState &source,
    Tier2SpinTransportRuntimeState &snapshot,
    std::string &error);

bool evaluate_tier2_spin_transport_stage(
    Context &ctx,
    const std::vector<double> &m_xyz,
    double evaluation_time_s,
    uint64_t stage_identity,
    std::string &error);

void add_tier2_spin_transport_rhs_aos(
    const Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &out_k,
    double &max_rhs);

bool query_tier2_spin_transport_state(
    Context &ctx,
    fullmag_fem_tier2_spin_state_v1 *out_state,
    fullmag_fem_tier2_interface_obs_v1 *out_interface_obs,
    uint32_t interface_obs_cap,
    std::string &error);

bool copy_tier2_spin_transport_fields(
    Context &ctx,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_mu_s_xyz,
    uint64_t mu_s_len,
    double *out_torque_xyz,
    uint64_t torque_len,
    std::string &error);

void tier2_compute_post_solve_diagnostics(
    const Tier2PrecomputedData &data,
    const std::vector<double> &m_xyz,
    const std::vector<double> &solution_4n,
    const std::vector<double> &uneliminated_charge_flux,
    std::vector<double> &out_potential_v,
    std::vector<double> &out_mu_s_xyz,
    std::vector<fullmag_fem_tier2_interface_obs_v1> &out_interface_obs,
    double &out_max_onsager_asymmetry,
    double &out_total_charge_current_a,
    double &out_max_torque_per_s,
    double &out_torque_balance_rel_error,
    const std::vector<double> &torque_g_xyz_per_s);

} // namespace fullmag::fem::transport

namespace fullmag::fem {
using transport::Tier2SpinTransportRuntimeState;
using transport::configure_tier2_spin_transport;
using transport::evaluate_tier2_spin_transport_stage;
using transport::add_tier2_spin_transport_rhs_aos;
using transport::query_tier2_spin_transport_state;
using transport::copy_tier2_spin_transport_fields;
} // namespace fullmag::fem
