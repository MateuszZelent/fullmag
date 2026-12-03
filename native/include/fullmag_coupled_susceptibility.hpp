#pragma once

#include <array>
#include <cmath>
#include <complex>
#include <cstddef>
#include <vector>

namespace fullmag::spectral {

// Real Cartesian unit RF envelopes on physical magnetic tangent coordinates.
// Each weak load equals the adjoint of the associated integrated moment.
struct CartesianMagneticProbes {
    using Complex = std::complex<double>;
    std::array<std::vector<Complex>, 3> loads;
    double magnetic_volume_m3 = 0.0;

    void resize(std::size_t n_q) {
        for (auto &load : loads) load.assign(n_q, 0.0);
    }

    bool record_column(std::size_t drive, const Complex *q, double residual, double mu0,
                       double *record) const {
        if (!(magnetic_volume_m3 > 0.0) || !std::isfinite(magnetic_volume_m3) ||
            !std::isfinite(residual)) return false;
        for (std::size_t axis = 0; axis < loads.size(); ++axis) {
            Complex moment{};
            for (std::size_t i = 0; i < loads[axis].size(); ++i)
                moment += std::conj(loads[axis][i]) * q[i];
            moment /= mu0 * magnetic_volume_m3;
            if (!std::isfinite(moment.real()) || !std::isfinite(moment.imag())) return false;
            const auto offset = 2 * (3 * axis + drive);
            record[offset] = moment.real();
            record[offset + 1] = moment.imag();
        }
        record[18 + drive] = residual;
        record[21] = magnetic_volume_m3;
        return true;
    }
};

} // namespace fullmag::spectral
