#pragma once

#include "cpu/frequency_domain/bernstein_two_level.hpp"
#include "cpu/frequency_domain/operators/bernstein_poisson_blocks.hpp"
#include "cpu/frequency_domain/operators/bernstein_poisson_ras.hpp"

namespace fullmag::fem::frequency_domain {

// Right-precondition a single calibrated P2/Q2 point. The physical operator,
// stopping criterion and production Poisson callback stay in the outer solve.
FrequencyDomainStatus solve_bernstein_poisson_cpu(
    const ProductionCpuDrivenResponseProblem &problem,
    const DrivenFrequencyResponseSolveRequest &request,
    const std::vector<double> &diagonal,
    const BernsteinTangentTransfer &transfer,
    const BernsteinPoissonBlocks &poisson,
    std::uint64_t &workspace_bytes,
    ProductionCpuDrivenResponseResult *out_result,
    BernsteinRasStats *ras_stats = nullptr) noexcept;

} // namespace fullmag::fem::frequency_domain
