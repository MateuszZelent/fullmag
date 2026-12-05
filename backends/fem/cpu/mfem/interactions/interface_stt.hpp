#pragma once

#include "fullmag_fem_mtj_transport.h"

#include <array>
#include <cstdint>
#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;

/*
 * Persistent FEM CPU interfacial spin-transfer torque operator state (`interface_stt`).
 *
 * Uses 6-point Dunavant quadrature on paired MgO Tri3 facets with DG0
 * Ms-weighted nodal mass W_i = sum_e Ms_e * int_e N_i dV, accumulating raw
 * Gilbert-source spin torque T_G [s^-1] and applying a single (1 + alpha_i^2)
 * Gilbert conversion onto the explicit LLG RHS.
 */
struct InterfaceSttRuntimeState {
    bool enabled = false;
    bool reaction_on_reference = true;
    double dl_a1 = 0.0;
    double dl_a2 = 0.0;
    double fl_b0 = 0.0;
    double fl_b1 = 0.0;
    double fl_b2 = 0.0;
    std::vector<std::array<uint32_t, 3>> minus_facets;
    std::vector<std::array<uint32_t, 3>> plus_facets;
    std::vector<double> facet_areas_m2;
    std::vector<double> ms_weighted_node_volumes;
    std::vector<double> nodal_q_plus_j;
    std::vector<double> nodal_p_plus_j;
    std::vector<double> nodal_q_minus_j;
    std::vector<double> nodal_p_minus_j;
    std::vector<double> torque_g_xyz_per_s;
    double max_torque_per_s = 0.0;
};

bool configure_interface_stt(
    const Context &ctx,
    InterfaceSttRuntimeState &stt,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    const std::vector<std::array<uint32_t, 3>> &minus_facets,
    const std::vector<std::array<uint32_t, 3>> &plus_facets,
    const std::vector<double> &facet_areas_m2,
    std::string &error);

bool assemble_interface_stt_gilbert_source(
    const Context &ctx,
    InterfaceSttRuntimeState &stt,
    const std::vector<double> &m_xyz,
    const std::vector<double> &delta_phi_per_facet,
    std::string &error);

void add_interface_stt_rhs_aos(
    const Context &ctx,
    const InterfaceSttRuntimeState &stt,
    const std::vector<double> &m_xyz,
    std::vector<double> &out_k,
    double &max_rhs);

} // namespace fullmag::fem
