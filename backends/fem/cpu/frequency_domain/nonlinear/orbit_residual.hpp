#pragma once

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <limits>
#include <vector>

namespace fullmag::fem::fd::orbit_residual {

// Accumulate a norm without squaring dimensional rates before scaling.
// A non-finite entry must invalidate the result even if the norm was zero.
struct ScaledEuclideanNorm {
    double scale = 0.0;
    double sum_squares = 1.0;

    void add(double value) noexcept
    {
        const double magnitude = std::abs(value);
        if (!std::isfinite(magnitude)) {
            scale = std::numeric_limits<double>::infinity();
            return;
        }
        if (magnitude == 0.0) return;
        if (scale < magnitude) {
            const double ratio = scale / magnitude;
            sum_squares = 1.0 + sum_squares * ratio * ratio;
            scale = magnitude;
        } else {
            const double ratio = magnitude / scale;
            sum_squares += ratio * ratio;
        }
    }

    double value() const noexcept
    {
        return scale == 0.0 ? 0.0 : scale * std::sqrt(sum_squares);
    }
};

inline double sample_weight(double spin_weight, std::size_t phases) noexcept
{
    return std::sqrt(spin_weight) / std::sqrt(static_cast<double>(phases));
}

inline double magnitude(const double *v) noexcept
{
    return std::hypot(v[0], v[1], v[2]);
}

// Use omega * dm/dphase as the floor for moving orbits, or gamma * H
// for the unpublished zero-RF ramp equilibrium. The former regularizes an
// instantaneous turning point without an absolute cutoff on weak orbits.
inline double rms_rate(
    const std::vector<double> &samples,
    double rate_scale,
    const std::vector<double> &weights,
    std::size_t phases) noexcept
{
    ScaledEuclideanNorm speed;
    for (std::size_t spin = 0u; spin < weights.size(); ++spin) {
        const double weight = sample_weight(weights[spin], phases);
        for (std::size_t phase = 0u; phase < phases; ++phase) {
            const auto o = 3u * (phase * weights.size() + spin);
            for (std::size_t c = 0u; c < 3u; ++c) {
                speed.add(weight * (rate_scale * samples[o + c]));
            }
        }
    }
    return speed.value();
}

// A global weighted RMS can hide an arbitrarily large full-vector error
// on a small magnetic cell. This second check never weights the numerator.
inline double local_relative_defect(
    double defect, double rate, double rms_velocity, double roundoff = 0.0) noexcept
{
    if (!std::isfinite(defect) || !std::isfinite(rate) ||
        !std::isfinite(rms_velocity) || !std::isfinite(roundoff)) {
        return std::numeric_limits<double>::infinity();
    }
    if (defect <= roundoff) return 0.0;
    const double scale = std::max(rate, rms_velocity);
    return scale > 0.0 ? defect / scale : std::numeric_limits<double>::infinity();
}

// Test the *direction* of a DC torque even at a nearly stationary site.
// Scale before both dot product and norm, without forming 1/scale.
inline double relative_radial_torque(const double *m, const double *tau) noexcept
{
    const double scale = std::max({std::abs(tau[0]), std::abs(tau[1]), std::abs(tau[2])});
    if (scale == 0.0) return 0.0;
    const double t[3] = {tau[0] / scale, tau[1] / scale, tau[2] / scale};
    const double a = m[0] * t[0], b = m[1] * t[1], c = m[2] * t[2];
    const double dot = a + b + c;
    const double bound = 8.0 * std::numeric_limits<double>::epsilon() *
        (std::abs(a) + std::abs(b) + std::abs(c));
    return std::abs(dot) <= bound ? 0.0 : std::abs(dot) / magnitude(t);
}

} // namespace fullmag::fem::fd::orbit_residual
