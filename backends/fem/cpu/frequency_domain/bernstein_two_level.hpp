#pragma once

#include "cpu/frequency_domain/operators/bernstein_tangent_transfer.hpp"
#include "frequency_domain/driven_response_solver.hpp"

#include <vector>

namespace fullmag::fem::frequency_domain {

// Common admission for both explicit open Bernstein RF variants.
FrequencyDomainStatus validate_bernstein_rf_space(
    const ProductionCpuDrivenResponseProblem &problem,
    const DrivenFrequencyResponseSolveRequest &request,
    const std::vector<double> &diagonal,
    const BernsteinTangentTransfer &transfer,
    double &omega, char error[128]) noexcept;

// Explicit one-point open magnetic CPU solve. The problem must already
// carry its physical LinearizedDynamicPencil. Pass the diagonal of the
// native effective-field model (including local longitudinal and exchange
// restoring terms) from this very same assembly and equilibrium.
FrequencyDomainStatus solve_bernstein_two_level_cpu(
    const ProductionCpuDrivenResponseProblem &problem,
    const DrivenFrequencyResponseSolveRequest &request,
    const std::vector<double> &block_jacobi_effective_field_blocks,
    const BernsteinTangentTransfer &transfer,
    ProductionCpuDrivenResponseResult *out_result) noexcept;

} // namespace fullmag::fem::frequency_domain
