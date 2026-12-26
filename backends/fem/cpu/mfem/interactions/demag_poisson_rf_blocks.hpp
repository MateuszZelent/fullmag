#pragma once

#include "cpu/frequency_domain/operators/bernstein_poisson_blocks.hpp"
#include "cpu/frequency_domain/operators/bernstein_tangent_transfer.hpp"

#include <string>

namespace fullmag::fem {

struct Context;

#if FULLMAG_HAS_MFEM_STACK
// The compact map length is in scalar magnetic DOFs. Pass exactly the
// endpoint pairs, frames and transfer.fine() used by this RF request.
// No borrowed pointers survive extraction. Failure clears out.
bool extract_demag_poisson_rf_blocks(
    Context &ctx,
    const std::uint64_t *compact_to_full, std::uint64_t count,
    const std::vector<frequency_domain::TangentFrameNode> &frames,
    const std::vector<frequency_domain::BernsteinTangentTransfer::Endpoints> &edge_vertices,
    const frequency_domain::BernsteinTangentTransfer::Measures &fine,
    frequency_domain::BernsteinPoissonBlocks &out, std::string &error,
    std::size_t budget_bytes = std::size_t{1536} * 1024 * 1024);
#endif

} // namespace fullmag::fem
