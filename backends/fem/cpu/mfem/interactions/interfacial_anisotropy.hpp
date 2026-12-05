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

/*
 * Read-only M2.1 <-> M2.2 tunnel-barrier voltage hook.
 *
 * M2.2's TunnelTransportRuntimeState may publish per-facet ΔΦ [V] via
 * host_delta_phi and/or device_delta_phi without duplicating solver ownership.
 * When m_dependent_nonvariational is true, VCMA voltage depends on m and
 * E_iPMA is excluded from conservative total energy.
 */
struct BarrierVoltageView {
    const double *host_delta_phi = nullptr;
    const double *device_delta_phi = nullptr;
    uint64_t facet_count = 0;
    uint64_t revision = 0;
    bool m_dependent_nonvariational = false;
};

struct InterfacialAnisotropyFacet {
    std::array<uint32_t, 3> nodes{};
    std::array<double, 3> normal_unit{0.0, 0.0, 1.0};
    double ks0_j_per_m2 = 0.0;
    double xi_over_t_j_per_vm2 = 0.0;
    double static_delta_phi_v = 0.0;
    double area_m2 = 0.0;
    int32_t dynamic_voltage_index = -1;
};

/*
 * Opaque runtime state handle for interfacial PMA + VCMA
 * (K_{s,eff} = K_{s,0} + xi_VCMA * ΔΦ / t_barrier).
 */
struct InterfacialAnisotropyRuntimeState {
    bool enabled = false;
    bool m_dependent_nonvariational = false;
    std::vector<InterfacialAnisotropyFacet> facets;
    uint64_t vcma_facet_count = 0;
    std::vector<double> ms_weighted_node_volumes;
    BarrierVoltageView barrier_voltage_view{};
    std::vector<double> h_xyz;
    double energy_joules = 0.0;
    double max_field_apm = 0.0;
    uint64_t config_revision = 0;

    std::shared_ptr<MtjSharedGpuResources> gpu;
};

bool configure_interfacial_anisotropy(
    Context &ctx,
    const fullmag_fem_mtj_interfacial_anisotropy_desc_v1 *terms,
    uint64_t term_count,
    const std::vector<double> &ms_weighted_node_volumes,
    const fullmag_fem_mtj_barrier_voltage_view_v1 *voltage_view,
    std::string &error);

bool set_interfacial_anisotropy_barrier_voltage_view(
    Context &ctx,
    const fullmag_fem_mtj_barrier_voltage_view_v1 *view,
    std::string &error);

bool compute_interfacial_anisotropy_field(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_ipma_xyz,
    double &energy_joules,
    std::string &error);

MtjDirectEnergyDifference interfacial_anisotropy_energy_difference(
    const Context &ctx,
    const std::vector<double> &current_m_xyz,
    const std::vector<double> &trial_m_xyz);

} // namespace fullmag::fem
