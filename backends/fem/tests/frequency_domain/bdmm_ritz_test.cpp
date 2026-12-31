#include "cpu/frequency_domain/modal/bdmm_ritz.hpp"

#include <cassert>
#include <cmath>
#include <complex>
#include <vector>

using fullmag::fem::frequency_domain::detail::solve_bdmm_ritz_pencil;
using Matrix = std::vector<std::complex<double>>;

int main()
{
    // Two gyrotropic pairs with opposite temporal partners. The negative
    // branch must never be folded onto the positive one with abs(omega).
    const double two_pi = 2. * std::acos(-1.);
    const Matrix initial_gyro = {0., 0., 0., 0.,
                                 {0., 1.}, 0., 0., 0.,
                                 0., 0., 0., 0.,
                                 0., 0., {0., 1.}, 0.};
    Matrix initial_h(16);
    initial_h[0] = two_pi;
    initial_h[5] = 4. * two_pi;
    initial_h[10] = initial_h[15] = 5. * two_pi;
    auto gyro = initial_gyro, h = initial_h;
    const auto omega = solve_bdmm_ritz_pencil(gyro, h, 4, 2, 0.1, 6.);
    assert(omega.size() == 2);
    for (int r = 0; r < 2; ++r) {
        assert(std::abs(omega[r] / two_pi - (r ? 5. : 2.)) < 1.e-12);
        const auto *v = gyro.data() + (3 - r) * 4;
        double norm = 0.;
        for (int i = 0; i < 4; ++i) {
            const auto g = std::complex<double>(0., i % 2 ? -1. : 1.) * v[i ^ 1];
            assert(std::abs(initial_h[i*5] * v[i] - omega[r] * g) < 1.e-12);
            norm += std::norm(v[i]) * initial_h[i*5].real();
        }
        assert(std::abs(norm - 1.) < 1.e-12);
    }

    auto solve = [&](int count, double lo, double hi) {
        gyro = initial_gyro;
        h = initial_h;
        return solve_bdmm_ritz_pencil(gyro, h, 4, count, lo, hi);
    };
    assert(solve(1, 0.1, 3.).size() == 1);
    assert(solve(2, 0.1, 3.).empty());
    assert(solve(3, 0.1, 6.).empty());
    assert(solve(2, 2. - 1.e-9, 6.).empty());
    assert(solve(2, 0.1, 5. + 1.e-9).empty());
    initial_h[10] = initial_h[15] = 2. * two_pi;
    assert(solve(2, 0.1, 3.).size() == 2);
    initial_h[0] = -1.;
    assert(solve(1, 0.1, 6.).empty());
    return 0;
}
