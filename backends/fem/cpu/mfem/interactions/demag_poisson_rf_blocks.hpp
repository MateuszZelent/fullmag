#pragma once

#include "cpu/frequency_domain/operators/bernstein_poisson_blocks.hpp"
#include "cpu/frequency_domain/operators/bernstein_tangent_transfer.hpp"

#include <string>

namespace fullmag::fem {

struct Context;

#if FULLMAG_HAS_MFEM_STACK
inline constexpr std::size_t default_rf_poisson_block_budget =
    std::size_t{1536} * 1024 * 1024;

// The compact map length is in scalar magnetic DOFs. Pass exactly the
// endpoint pairs, frames and transfer.fine() used by this RF request.
// Only RAS requests the extra spatial and incidence tables. They share the
// extraction budget. No borrowed pointers survive extraction. Failure clears out.
bool extract_demag_poisson_rf_blocks(
    Context &ctx,
    const std::uint64_t *compact_to_full, std::uint64_t count,
    const std::vector<frequency_domain::TangentFrameNode> &frames,
    const std::vector<frequency_domain::BernsteinTangentTransfer::Endpoints> &edge_vertices,
    const frequency_domain::BernsteinTangentTransfer::Measures &fine,
    frequency_domain::BernsteinPoissonBlocks &out, std::string &error,
    std::size_t budget_bytes = default_rf_poisson_block_budget, bool ras = false);
#endif

} // namespace fullmag::fem
