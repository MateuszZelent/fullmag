#pragma once

#include <cmath>

namespace fullmag::fem::magnon_polaron::dispersive_nep {

struct AngularFrequencyWindow {
    double min_rad_s;
    double max_rad_s;

    static AngularFrequencyWindow from_hz(double min_hz, double max_hz) noexcept {
        constexpr double tau = 6.283185307179586476925286766559;
        return {tau * min_hz, tau * max_hz};
    }

    bool valid() const noexcept {
        // Adjacent, distinct FP64 endpoints in Hz can round to the same omega.
        return 0.0 < min_rad_s && min_rad_s < max_rad_s && std::isfinite(max_rad_s);
    }

    double midpoint_rad_s() const noexcept {
        return min_rad_s + 0.5 * (max_rad_s - min_rad_s);
    }
};

} // namespace fullmag::fem::magnon_polaron::dispersive_nep
