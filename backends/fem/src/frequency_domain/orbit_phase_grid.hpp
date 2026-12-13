#pragma once

#include <algorithm>
#include <cstdint>
#include <limits>

namespace fullmag::fem {

// The v1 orbit certificates store M and V as uint32_t. Reject impossible
// defaults before constructing the field provider or allocating phase data.
inline bool valid_orbit_phase_grid(
    std::uint32_t harmonics, std::uint32_t phase_samples, std::uint32_t validation_samples) noexcept
{
    const std::uint64_t k = harmonics;
    const std::uint64_t m = phase_samples != 0u ? phase_samples :
        std::max<std::uint64_t>(8u * k + 1u, 64u);
    const std::uint64_t v = validation_samples != 0u ? validation_samples : 2u * m + 1u;
    return k > 0u && m >= 4u * k + 1u && v >= 2u * m + 1u &&
        v <= std::numeric_limits<std::uint32_t>::max();
}

// The dense Hill operator interpolates the saved grid to an odd dealiased
// grid for K+1. Reject invalid bands before reading any orbit samples.
inline bool valid_floquet_phase_grid(
    std::uint64_t phases, std::uint32_t harmonics, std::uint32_t exponents) noexcept
{
    return harmonics > 0u && harmonics <= 31u &&
        phases >= 2u * harmonics + 1u && phases <= 128u &&
        exponents > 0u && exponents <= 256u;
}

} // namespace fullmag::fem
