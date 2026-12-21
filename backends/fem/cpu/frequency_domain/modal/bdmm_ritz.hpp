#pragma once

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstddef>
#include <vector>

// Same LAPACK ABI as the coupled magnon-polaron Ritz solver.
extern "C" void zhegv_(const int *, const char *, const char *, const int *,
    std::complex<double> *, const int *, std::complex<double> *, const int *,
    double *, std::complex<double> *, const int *, double *, int *);

namespace fullmag::fem::frequency_domain::detail {

constexpr std::size_t bdmm_max_basis = 64;

// The upper triangles hold V* iB V and V* H V in column-major order.
// Inverting the eigenvalue places the positive metric on the right, even
// for signed modes. LAPACK returns the largest 1/omega last, so column
// n-1-r in gyro corresponds to positive angular frequency result[r].
// An empty result rejects the entire projection, including partial spectra.
inline std::vector<double> solve_bdmm_ritz_pencil(
    std::vector<std::complex<double>> &gyro,
    std::vector<std::complex<double>> &stiffness,
    int n, std::size_t count, double lower_hz, double upper_hz)
{
    if (n <= 0 || n > static_cast<int>(bdmm_max_basis) ||
        count == 0 || count > static_cast<std::size_t>(n) ||
        gyro.size() != static_cast<std::size_t>(n*n) || stiffness.size() != gyro.size() ||
        !std::isfinite(lower_hz) || !std::isfinite(upper_hz) ||
        lower_hz < 0. || upper_hz <= lower_hz) {
        return {};
    }
    const int type = 1, lwork = 32 * n;
    const char vectors = 'V', upper = 'U';
    int info = 0;
    std::vector<std::complex<double>> work(lwork);
    std::vector<double> eigenvalues(n), rwork(3*n);
    zhegv_(&type, &vectors, &upper, &n, gyro.data(), &n, stiffness.data(), &n,
           eigenvalues.data(), work.data(), &lwork, rwork.data(), &info);
    if (info != 0) return {};

    constexpr double two_pi = 6.283185307179586476925286766559;
    const double guard = 1.e-7 * std::max(upper_hz, 1.);
    std::vector<double> result;
    result.reserve(count);
    for (std::size_t r = 0; r < count; ++r) {
        const double inverse = eigenvalues[n - 1 - r];
        if (!(inverse > 0.)) return {};
        const double omega = 1. / inverse;
        const double frequency = omega / two_pi;
        if (!(frequency > lower_hz + guard && frequency < upper_hz - guard)) return {};
        result.push_back(omega);
    }
    return result;
}

} // namespace fullmag::fem::frequency_domain::detail
