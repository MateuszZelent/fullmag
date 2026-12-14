#pragma once

#include "shared/frequency_domain/nonlinear/orbit_phase_shift.hpp"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <limits>
#include <vector>

namespace fullmag::fem::fd::orbit_chart {

inline std::size_t coefficient_index(std::size_t mode, std::size_t spin,
                              std::size_t component,
                              std::size_t spin_count) noexcept
{
    return (mode * spin_count + spin) * 2u + component;
}

// Align time-translation gauges before constructing the signed PALC secant.
// Both inputs use [constant, cos1, sin1, ...][spin][coordinate]. Spin
// weights are normalized Ms*V (equivalently action at a common gamma).
inline bool align_orbit_phase(
    const std::vector<double> &reference,
    const std::vector<double> &input,
    std::size_t harmonics,
    std::size_t spin_count,
    const std::vector<double> &normalized_weights,
    std::vector<double> &aligned)
{
    if (reference.size() != input.size() || harmonics == 0u || spin_count == 0u ||
        harmonics > std::numeric_limits<std::size_t>::max() / 32u ||
        normalized_weights.size() != spin_count ||
        spin_count > std::numeric_limits<std::size_t>::max() / (4u * harmonics + 2u) ||
        reference.size() != (4u * harmonics + 2u) * spin_count ||
        &aligned == &input || &aligned == &reference) {
        return false;
    }
    std::vector<double> cosine_terms(harmonics + 1u, 0.0);
    std::vector<double> sine_terms(harmonics + 1u, 0.0);
    for (std::size_t spin = 0u; spin < spin_count; ++spin) {
        for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
            const std::size_t cosine_mode = 2u * harmonic - 1u;
            const std::size_t sine_mode = 2u * harmonic;
            for (std::size_t component = 0u; component < 2u; ++component) {
                const double reference_cosine = reference[coefficient_index(
                    cosine_mode, spin, component, spin_count)];
                const double reference_sine = reference[coefficient_index(
                    sine_mode, spin, component, spin_count)];
                const double input_cosine = input[coefficient_index(
                    cosine_mode, spin, component, spin_count)];
                const double input_sine = input[coefficient_index(
                    sine_mode, spin, component, spin_count)];
                cosine_terms[harmonic] += normalized_weights[spin] *
                    (reference_cosine * input_cosine + reference_sine * input_sine);
                sine_terms[harmonic] += normalized_weights[spin] *
                    (reference_cosine * input_sine - reference_sine * input_cosine);
            }
        }
    }
    double phase_shift = 0.0;
    if (!find_orbit_phase_shift(cosine_terms, sine_terms, phase_shift)) return false;
    aligned = input;
    for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
        const std::size_t cosine_mode = 2u * harmonic - 1u;
        const std::size_t sine_mode = 2u * harmonic;
        const double angle = static_cast<double>(harmonic) * phase_shift;
        const double cosine = std::cos(angle);
        const double sine = std::sin(angle);
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            for (std::size_t component = 0u; component < 2u; ++component) {
                const std::size_t cosine_index = coefficient_index(
                    cosine_mode, spin, component, spin_count);
                const std::size_t sine_index = coefficient_index(
                    sine_mode, spin, component, spin_count);
                const double old_cosine = input[cosine_index];
                const double old_sine = input[sine_index];
                aligned[cosine_index] = old_cosine * cosine + old_sine * sine;
                aligned[sine_index] = -old_cosine * sine + old_sine * cosine;
            }
        }
    }
    return std::all_of(aligned.begin(), aligned.end(), [](double value) { return std::isfinite(value); });
}

} // namespace fullmag::fem::fd::orbit_chart
