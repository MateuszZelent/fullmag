#pragma once

#include "cpu/frequency_domain/operators/bernstein_tangent_transfer.hpp"
#include "fullmag_fem.h"

#include <cstddef>
#include <cstdint>
#include <vector>

namespace fullmag::fem {

// Internal CPU operator contract. Both DG0 arrays are indexed by the
// unfiltered mesh cell ordinal. Keep geometric volumes in the existing
// callback. Publish the distinct moment vector in A m^2 on success only.
int assemble_bernstein_dg0_rf_rows(
    const fullmag_fem_mesh_desc &mesh, std::uint32_t order,
    const std::vector<double> &exchange_j_per_m,
    const std::vector<double> &ms_a_per_m,
    const std::vector<std::uint64_t> &compact_to_full,
    std::uint64_t full_count, fullmag_fem_rf_rows_sink_v1 sink, void *user_data,
    std::vector<double> &moments_am2, char *message, std::size_t message_size);

// Curved P2 setup. Supply DG0 data in original cell order (constant
// arrays on magnetic cells for uniform materials, zeros in air).
// Both the active edge map and the measures come from this assembly.
int assemble_bernstein_transfer_rf_rows(
    const fullmag_fem_mesh_desc &mesh,
    const std::vector<double> &exchange_j_per_m,
    const std::vector<double> &ms_a_per_m,
    const std::vector<std::uint64_t> &compact_to_full,
    std::uint64_t full_count,
    const std::vector<frequency_domain::TangentFrameNode> &frames,
    frequency_domain::BernsteinTangentTransfer &transfer,
    fullmag_fem_rf_rows_sink_v1 sink, void *user_data,
    char *message, std::size_t message_size);

} // namespace fullmag::fem
