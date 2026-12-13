#pragma once

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <limits>
#include <vector>

namespace fullmag::fem::fd::orbit_chart {

// Maximize the non-constant part of the weighted correlation. The backend
// provides the two real coefficients per harmonic, with index zero unused.
inline bool find_orbit_phase_shift(const std::vector<double> &cosine_terms,
                                   const std::vector<double> &sine_terms,
                                   double &phase_shift)
{
    constexpr double kTwoPi = 6.283185307179586476925286766559;
    if (cosine_terms.size() < 2 || cosine_terms.size() != sine_terms.size()) return false;
    const auto harmonics = cosine_terms.size() - 1;
    if (harmonics > std::numeric_limits<std::size_t>::max() / 32u) return false;
    const std::size_t sample_count = std::max<std::size_t>(128u, 32u * harmonics);
    const double phase_step = kTwoPi / static_cast<double>(sample_count);
    std::size_t best_index = 0u;
    double best_value = -std::numeric_limits<double>::infinity();
    for (std::size_t index = 0u; index < sample_count; ++index) {
        // A DC offset cannot locate the maximum and can bury the oscillatory part.
        double value = 0.0;
        for (std::size_t h = 1u; h <= harmonics; ++h) {
            const double angle = static_cast<double>(h) * (phase_step * static_cast<double>(index));
            value += cosine_terms[h] * std::cos(angle) + sine_terms[h] * std::sin(angle);
        }
        if (value > best_value) {
            best_value = value;
            best_index = index;
        }
    }
    if (!std::isfinite(best_value)) {
        return false;
    }

    // Compare the correlation at mid +/- offset using the sine addition
    // identities. Subtracting the two near-maximal values loses the last
    // sqrt(epsilon) radians and creates a spurious secant for equal orbits.
    const double center = best_index <= sample_count / 2u
        ? phase_step * static_cast<double>(best_index)
        : -phase_step * static_cast<double>(sample_count - best_index);
    double left = center - phase_step;
    double right = center + phase_step;
    constexpr double golden_ratio_conjugate = 0.6180339887498948482;
    for (std::size_t iteration = 0u; iteration < 100u; ++iteration) {
        const double mid = 0.5 * (left + right);
        if (mid == left || mid == right) break;
        const double offset = (golden_ratio_conjugate - 0.5) * (right - left);
        double gain = 0.0;
        for (std::size_t h = 1u; h <= harmonics; ++h) {
            const double k = static_cast<double>(h);
            gain += std::sin(k * offset) *
                (sine_terms[h] * std::cos(k * mid) - cosine_terms[h] * std::sin(k * mid));
        }
        if (!std::isfinite(gain)) return false;
        if (gain >= 0.0) left = mid - offset;
        if (gain <= 0.0) right = mid + offset;
    }
    phase_shift = 0.5 * (left + right);
    return true;
}

} // namespace fullmag::fem::fd::orbit_chart
