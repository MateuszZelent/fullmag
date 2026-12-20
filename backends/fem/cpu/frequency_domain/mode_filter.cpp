#include "cpu/frequency_domain/mode_filter.hpp"

#include <algorithm>
#include <cmath>
#include <limits>

namespace fullmag::fem::frequency_domain {

std::vector<ModalCandidate> filter_modes_for_window(
    const std::vector<ModalCandidate> &candidates,
    double frequency_min_hz,
    double frequency_max_hz,
    double residual_tolerance)
{
    const double lower_ulp_guard =
        64.0 * std::numeric_limits<double>::epsilon() *
        std::max(1.0, std::abs(frequency_min_hz));
    const double upper_ulp_guard =
        64.0 * std::numeric_limits<double>::epsilon() *
        std::max(1.0, std::abs(frequency_max_hz));
    const double min_bound = std::max(0.0, frequency_min_hz - lower_ulp_guard);
    const double max_bound = frequency_max_hz + upper_ulp_guard;

    std::vector<ModalCandidate> filtered;
    for (const ModalCandidate &candidate : candidates) {
        if (!std::isfinite(candidate.frequency_hz) ||
            !std::isfinite(candidate.relative_residual)) {
            continue;
        }
        if (candidate.frequency_hz < min_bound ||
            candidate.frequency_hz > max_bound) {
            continue;
        }
        if (candidate.relative_residual > residual_tolerance) {
            continue;
        }
        filtered.push_back(candidate);
    }
    return filtered;
}

} // namespace fullmag::fem::frequency_domain
