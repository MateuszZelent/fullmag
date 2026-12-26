#pragma once

#include "src/relaxation_numerics.hpp"

#include <string>

namespace fullmag::fem::relaxation {

// Explain only a rejected trial. This is not a second acceptance test.
inline std::string armijo_failure_summary(
    const char *device,
    std::uint64_t accepted_step,
    bool unchanged,
    const EnergyDifference &difference,
    double increment_rhs_j)
{
    const std::string prefix = std::string("armijo_device=") + device +
        " accepted_step=" + std::to_string(accepted_step) + " armijo_reason=";
    if (unchanged) {
        return prefix + "unchanged The final trial left all active magnetic vectors unchanged.";
    }
    const double delta = difference.delta_joules;
    const double bound = difference.roundoff_bound_joules;
    if (!std::isfinite(increment_rhs_j) || !std::isfinite(delta + bound) ||
        !std::isfinite(delta - bound) || bound < 0.0 ||
        !std::isfinite(difference.absolute_term_sum_joules) ||
        difference.absolute_term_sum_joules < 0.0) {
        return prefix + "nonfinite The final energy check contained invalid numerical values.";
    }
    if (increment_rhs_j == 0.0) {
        return prefix + "zero_threshold The scaled energy threshold was zero at working precision.";
    }
    if (increment_rhs_j > 0.0) {
        return prefix + "non_descent The normalized trial did not predict an energy decrease.";
    }
    if (strict_armijo_difference_decision(difference, increment_rhs_j) ==
        ArmijoDifferenceDecision::Refine) {
        return prefix + "uncertain The initial energy interval overlaps the required decrease.";
    }
    return prefix + "insufficient The solver could not verify a sufficient energy decrease.";
}

} // namespace fullmag::fem::relaxation
