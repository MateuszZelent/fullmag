#pragma once

#include "cpu/lagrange_p2/lagrange_p2.hpp"
#include "cpu/frequency_domain/operators/bernstein_mixed_cycle.hpp"

#include <cmath>
#include <limits>
#include <stdexcept>

namespace fullmag::fem::lagrange_p2::detail {

using Status = frequency_domain::FrequencyDomainStatus;
using Matrix = frequency_domain::MixedRowMatrix;
using Index = std::uint32_t;
using Size = std::uint64_t;
using Complex = std::complex<double>;
using Field = std::vector<Complex>;
using Vec = std::array<double,3>;
using Frame = std::array<Vec,2>;
constexpr Index none = std::numeric_limits<Index>::max();
constexpr double pi = 3.14159265358979323846;
constexpr double mu0 = 4.e-7*pi;

struct Failure : std::runtime_error {
    Status status;
    Failure(Status s, const char *why) : std::runtime_error(why), status(s) {}
};
inline void require(bool valid, const char *why)
{
    if (!valid) throw Failure(Status::validation_error, why);
}
inline void poll(const Input &a)
{
    if (a.cancel && a.cancel(a.user)) throw Failure(Status::interrupted, "Lagrange P2 cancelled");
}
inline double dot(const Vec &a, const Vec &b)
{
    return a[0]*b[0]+a[1]*b[1]+a[2]*b[2];
}
inline Vec cross(const Vec &a, const Vec &b)
{
    return {a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]};
}
inline Vec operator*(double s, const Vec &v) { return {s*v[0], s*v[1], s*v[2]}; }
inline Vec &operator+=(Vec &a, const Vec &v)
{
    for (int i = 0; i < 3; ++i) a[i] += v[i];
    return a;
}
inline Vec operator-(const Vec &a, const Vec &b) { return {a[0]-b[0], a[1]-b[1], a[2]-b[2]}; }
inline bool finite(const Vec &v) { return std::isfinite(dot(v,v)); }

// Global numbering is supplied by the mesh contract. Local row numbers are
// monotone restrictions, and consequently preserve column order.
struct Graph {
    std::vector<Index> row, node, column;
    std::vector<Size> offset;
    Size index(Index i, Index j) const;
};

struct MagneticEntry {
    double exchange = 0.;    // exchange length squared times stiffness
    double mass = 0.;
    Vec coupling{};          // G_ij = integral grad(N_i) N_j
    double multiplier = 0.;
    Vec gyro{};              // integral N_i N_j m
    Size transpose = 0;
};

// Internal spatial operators in nm. Scalar potential is reduced by Ms
// and expressed in nm. Energies, volumes and fields leave in SI.
struct Space {
    const Input &input;
    Graph mag, potential;
    std::vector<Index> ni_cells;
    std::vector<MagneticEntry> entries;
    std::vector<double> stiffness, weights, diagonal;
    std::vector<Vec> state;
    std::vector<Frame> frame;
    Vec bias, drive;
    double length2, volume = 0.;
    Size fixed = 0, nnz = 0;
    Index k = 0, p = 0, n = 0;

    explicit Space(const Input &a);
    void project();
    Field poisson_rhs() const;
    // The optional point samples are used only for the small quadrature test.
    void update(const Field &phi, std::vector<double> *samples = nullptr);
    std::vector<double> residual(const Field &phi, Output &report) const;
    void mass(const std::vector<double> &x, std::vector<double> &y) const;
    Matrix matrix(bool poisson, double omega) const;
    void apply(bool poisson, double omega, const Field &x, Field &y) const;
    Size csr_bytes(bool poisson) const;
};

} // namespace fullmag::fem::lagrange_p2::detail
