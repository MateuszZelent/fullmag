#pragma once

#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "fullmag_fem_mtj_interfaces.h"

#include <array>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;

struct ExchangeBiasFacet {
    std::array<uint32_t, 3> nodes{};
    std::array<double, 3> direction_unit{1.0, 0.0, 0.0};
    double j_eb_j_per_m2 = 0.0;
    double k_rot_j_per_m2 = 0.0;
    double area_m2 = 0.0;
};

/*
 * Opaque runtime state handle for exchange bias (J_eb, K_rot, u_eb).
 *
 * M2 supports af_model = static_unidirectional; M3 dynamic/granular AF
 * models (mauri_domain_wall, granular_thermal_af) fail closed.
 */
struct ExchangeBiasRuntimeState {
    bool enabled = false;
    uint32_t af_model = FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL;
    std::vector<ExchangeBiasFacet> facets;
    std::vector<double> ms_weighted_node_volumes;
    std::vector<double> h_xyz;
    double energy_joules = 0.0;
    double max_field_apm = 0.0;
    uint64_t config_revision = 0;

    std::shared_ptr<MtjSharedGpuResources> gpu;
};

bool configure_exchange_bias(
    Context &ctx,
    const fullmag_fem_mtj_exchange_bias_desc_v1 *terms,
    uint64_t term_count,
    const std::vector<double> &ms_weighted_node_volumes,
    std::string &error);

bool compute_exchange_bias_field(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_eb_xyz,
    double &energy_joules,
    std::string &error);

MtjDirectEnergyDifference exchange_bias_energy_difference(
    const Context &ctx,
    const std::vector<double> &current_m_xyz,
    const std::vector<double> &trial_m_xyz);

} // namespace fullmag::fem
