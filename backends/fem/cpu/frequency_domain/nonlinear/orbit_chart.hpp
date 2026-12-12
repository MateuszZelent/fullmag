#pragma once

#include <array>
#include <cmath>
#include <cstddef>
#include <vector>

namespace fullmag::fem::fd::orbit_chart {

// Only used after checking that the incoming spins are unit to the input
// tolerance. Radial noise must not change the area of a spherical loop.
inline double norm(const double *m) noexcept
{
    return std::sqrt(m[0] * m[0] + m[1] * m[1] + m[2] * m[2]);
}

inline double dot(const double *a, const double *b) noexcept
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

inline bool reaches_antipode(const double *m, const double *m0) noexcept
{
    return dot(m, m0) <= (-1.0 + 1.0e-12) * norm(m) * norm(m0);
}

inline void normalize_reference(std::vector<double> &reference) noexcept
{
    for (std::size_t i = 0u; i < reference.size(); i += 3u) {
        const double length = norm(reference.data() + i);
        for (std::size_t j = 0u; j < 3u; ++j) {
            reference[i + j] /= length;
        }
    }
}

// m0 and its frame are orthonormal. Near the antipode, recover the radius
// from 2(1-cos(theta)) and the direction from the transverse spin. Dividing
// by sqrt(1+cos(theta)) there amplifies even roundoff in the input norm.
inline void inverse_lambert(
    const double *m, const double *m0, const double *frame, double *q) noexcept
{
    const double length = norm(m);
    const double projection = dot(m, m0) / length;
    const double x = dot(m, frame);
    const double y = dot(m, frame + 3u);
    const double scale = projection < 0.0
        ? std::sqrt(2.0 * (1.0 - projection)) / std::hypot(x, y)
        : std::sqrt(2.0 / (1.0 + projection)) / length;
    q[0] = scale * x;
    q[1] = scale * y;
}

inline bool make_tangent_frames(
    const double *reference,
    std::size_t spin_count,
    std::vector<double> &frames)
{
    frames.assign(6u * spin_count, 0.0);
    for (std::size_t spin = 0u; spin < spin_count; ++spin) {
        const double *m0 = reference + 3u * spin;
        std::size_t axis = 0u;
        if (std::abs(m0[1]) < std::abs(m0[axis])) {
            axis = 1u;
        }
        if (std::abs(m0[2]) < std::abs(m0[axis])) {
            axis = 2u;
        }
        std::array<double, 3> e1{};
        e1[axis] = 1.0;
        const double projection = m0[axis];
        double norm_sq = 0.0;
        for (std::size_t component = 0u; component < 3u; ++component) {
            e1[component] -= projection * m0[component];
            norm_sq += e1[component] * e1[component];
        }
        if (!std::isfinite(norm_sq) || norm_sq <= 0.0) {
            return false;
        }
        const double inverse_norm = 1.0 / std::sqrt(norm_sq);
        for (double &component : e1) {
            component *= inverse_norm;
        }
        const std::array<double, 3> e2{
            m0[1] * e1[2] - m0[2] * e1[1],
            m0[2] * e1[0] - m0[0] * e1[2],
            m0[0] * e1[1] - m0[1] * e1[0],
        };
        double *frame = frames.data() + 6u * spin;
        for (std::size_t component = 0u; component < 3u; ++component) {
            frame[component] = e1[component];
            frame[3u + component] = e2[component];
        }
    }
    return true;
}

} // namespace fullmag::fem::fd::orbit_chart
