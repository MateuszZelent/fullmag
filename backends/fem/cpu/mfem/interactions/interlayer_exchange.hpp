#pragma once

#include "fullmag_fem_mtj_interfaces.h"

#include <array>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;

/*
 * Shared 6-point degree-4 symmetric Dunavant triangle Gauss quadrature
 * on reference barycentric coordinates (all weights strictly positive, sum = 1.0).
 */
inline constexpr double kMtjDunavant6A1 = 0.8168475729804585;
inline constexpr double kMtjDunavant6B1 = 0.5 * (1.0 - kMtjDunavant6A1);
inline constexpr double kMtjDunavant6W1 = 0.10995174365532187;
inline constexpr double kMtjDunavant6A2 = 0.10810301816807023;
inline constexpr double kMtjDunavant6B2 = 0.5 * (1.0 - kMtjDunavant6A2);
inline constexpr double kMtjDunavant6W2 = (1.0 / 3.0) - kMtjDunavant6W1;

inline constexpr std::array<std::array<double, 3>, 6> kMtjTri3Dunavant6Bary = {{
    {kMtjDunavant6A1, kMtjDunavant6B1, kMtjDunavant6B1},
    {kMtjDunavant6B1, kMtjDunavant6A1, kMtjDunavant6B1},
    {kMtjDunavant6B1, kMtjDunavant6B1, kMtjDunavant6A1},
    {kMtjDunavant6A2, kMtjDunavant6B2, kMtjDunavant6B2},
    {kMtjDunavant6B2, kMtjDunavant6A2, kMtjDunavant6B2},
    {kMtjDunavant6B2, kMtjDunavant6B2, kMtjDunavant6A2},
}};
inline constexpr std::array<double, 6> kMtjTri3Dunavant6Weights = {
    kMtjDunavant6W1,
    kMtjDunavant6W1,
    kMtjDunavant6W1,
    kMtjDunavant6W2,
    kMtjDunavant6W2,
    kMtjDunavant6W2,
};

inline bool validate_mtj_abi_prefix_v1(
    const fullmag_abi_prefix_v1 &prefix,
    uint32_t min_size,
    uint64_t supported_features,
    const char *record_name,
    std::string &error)
{
    if (prefix.abi_version != FULLMAG_MTJ_ABI_V1 ||
        prefix.struct_version != FULLMAG_MTJ_STRUCT_VERSION_V1) {
        error = std::string(record_name) + " ABI/struct version mismatch";
        return false;
    }
    if (prefix.struct_size < min_size) {
        error = std::string(record_name) + " struct_size is smaller than MIN_SIZE_V1";
        return false;
    }
    if (prefix.reserved_flags != 0u || prefix.reserved0 != 0u) {
        error = std::string(record_name) + " reserved prefix fields must be zero";
        return false;
    }
    if ((prefix.required_features & ~supported_features) != 0u) {
        error = std::string(record_name) + " requests unsupported MTJ feature bits";
        return false;
    }
    return true;
}

struct InterlayerExchangeFacetPair {
    std::array<uint32_t, 3> minus_nodes{};
    std::array<uint32_t, 3> plus_nodes{};
    std::array<double, 6> j1_j_per_m2{};
    std::array<double, 6> j2_j_per_m2{};
    double area_m2 = 0.0;
};

struct MtjSharedGpuResources;

/*
 * Opaque runtime state handle for RKKY interlayer exchange coupling (J1, J2).
 *
 * Precomputes geometric facet areas, M_s-weighted nodal mass w_{Ms,i},
 * deterministic node-to-facet gather CSR topology, and device residency
 * buffers once at configuration/setup time. Zero warm transfers and zero
 * atomicAdd non-determinism.
 */
struct InterlayerExchangeRuntimeState {
    bool enabled = false;
    std::vector<InterlayerExchangeFacetPair> facet_pairs;
    std::vector<double> ms_weighted_node_volumes;
    std::vector<double> h_xyz;
    double energy_joules = 0.0;
    double max_field_apm = 0.0;
    uint64_t config_revision = 0;
    uint64_t coefficient_fingerprint = 0;

    std::shared_ptr<MtjSharedGpuResources> gpu;
};

struct MtjDirectEnergyDifference {
    double delta_joules = 0.0;
    double absolute_term_sum_joules = 0.0;
    std::size_t scalar_term_count = 0;
};

double mtj_triangle_area_from_nodes(
    const std::vector<double> &nodes_xyz,
    const std::array<uint32_t, 3> &tri);

bool mtj_validate_active_facet_nodes(
    const Context &ctx,
    const std::array<uint32_t, 3> &tri,
    const std::vector<double> &ms_weighted_node_volumes,
    const char *label,
    std::string &error);

bool configure_interlayer_exchange(
    Context &ctx,
    const fullmag_fem_mtj_interlayer_coupling_desc_v1 *terms,
    uint64_t term_count,
    const std::vector<double> &ms_weighted_node_volumes,
    std::string &error,
    uint64_t quadrature_count = 0u,
    const double *quadrature_j1 = nullptr,
    const double *quadrature_j2 = nullptr);

bool compute_interlayer_exchange_field(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_iec_xyz,
    double &energy_joules,
    std::string &error);

MtjDirectEnergyDifference interlayer_exchange_energy_difference(
    const Context &ctx,
    const std::vector<double> &current_m_xyz,
    const std::vector<double> &trial_m_xyz);

} // namespace fullmag::fem
