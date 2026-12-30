#include "newell.hpp"
#include <algorithm>
#include <cmath>

namespace fullmag::fdm::distributed::detail {
constexpr double pi = 3.14159265358979323846;
// Newell, Williams & Dunlop (1993), as in fullmag-fdm-demag/newell.rs.
// Coordinates are scaled to cell dimensions before evaluating the stencil.
static double f(double x, double y, double z) {
    const double x2=x*x, y2=y*y, z2=z*z, r2=x2+y2+z2;
    if (r2 < 1e-300) return 0;
    const double r=std::sqrt(r2);
    double v=(2*x2-y2-z2)*r/6;
    if (x2+z2 > 1e-300) {
        const double a=2*y*(y+r)/(x2+z2);
        if (a > -1) v += y*(z2-x2)/4 * std::log1p(a);
    }
    if (x2+y2 > 1e-300) {
        const double a=2*z*(z+r)/(x2+y2);
        if (a > -1) v += z*(y2-x2)/4 * std::log1p(a);
    }
    if (std::abs(x) > 1e-300) v -= x*y*z*std::atan(y*z/(x*r));
    return v;
}

static double g(double x, double y, double z) {
    const double x2=x*x, y2=y*y, z2=z*z, r2=x2+y2+z2;
    if (r2 < 1e-300) return 0;
    const double r=std::sqrt(r2);
    double v=-x*y*r/3;
    if (x2+y2 > 1e-300) {
        const double a=2*z*(z+r)/(x2+y2);
        if (a > -1) v += x*y*z*std::log1p(a)/2;
    }
    if (y2+z2 > 1e-300) {
        const double a=2*x*(x+r)/(y2+z2);
        if (a > -1) v += y*(3*z2-y2)*std::log1p(a)/12;
    }
    if (x2+z2 > 1e-300) {
        const double a=2*y*(y+r)/(x2+z2);
        if (a > -1) v += x*(3*z2-x2)*std::log1p(a)/12;
    }
    if (std::abs(z) > 1e-300) v -= z2*z/6*std::atan(x*y/(z*r));
    if (std::abs(y) > 1e-300) v -= y2*z/2*std::atan(x*z/(y*r));
    if (std::abs(x) > 1e-300) v -= x2*z/2*std::atan(y*z/(x*r));
    return v;
}

Tensor newell_tensor(const Vec3& spacing, const std::array<std::ptrdiff_t,3>& delta, bool allow_dipole) {
    const double scale = std::max({spacing[0], spacing[1], spacing[2]});
    const Vec3 h{spacing[0]/scale, spacing[1]/scale, spacing[2]/scale};
    Vec3 x{};
    for (int d=0; d<3; ++d) x[d]=static_cast<double>(delta[d])*h[d];
    // The corner sum subtracts large, nearly equal terms at large lags.
    // The 3D CPU reference switches at 40 maximum cell widths. Single-layer
    // films retain the exact corner integral. Coordinates are normalized.
    const double r = std::hypot(x[0], x[1], x[2]);
    if (allow_dipole && r >= 40.0) {
        const double factor = (h[0]*h[1]*h[2]) / (4.0*pi*r*r*r);
        Tensor t{};
        for (int i=0; i<3; ++i) for (int j=i; j<3; ++j) {
            // Mirror the same rounded value to preserve bitwise symmetry.
            const double v = factor * ((i == j ? 1.0 : 0.0) - 3.0*((x[i]/r)*(x[j]/r)));
            t[i][j] = v;
            t[j][i] = v;
        }
        return t;
    }
    std::array<double,6> sum{}, correction{};
    constexpr double w[3] = {-1,2,-1};
    for (int k=-1; k<=1; ++k) for (int j=-1; j<=1; ++j) for (int i=-1; i<=1; ++i) {
        const double a=x[0]+i*h[0], b=x[1]+j*h[1], c=x[2]+k*h[2];
        const double weight=w[i+1]*w[j+1]*w[k+1];
        const std::array<double,6> terms{f(a,b,c), f(b,a,c), f(c,b,a),
                                         g(a,b,c), g(a,c,b), g(b,c,a)};
        for (int t=0; t<6; ++t) {
            const double term=weight*terms[t], next=sum[t]+term;
            correction[t] += std::abs(sum[t]) >= std::abs(term)
                ? (sum[t]-next)+term : (term-next)+sum[t];
            sum[t]=next;
        }
    }
    const double denominator=4*pi*h[0]*h[1]*h[2];
    for (int t=0; t<6; ++t) sum[t]=(sum[t]+correction[t])/denominator;
    return {{{sum[0],sum[3],sum[4]}, {sum[3],sum[1],sum[5]}, {sum[4],sum[5],sum[2]}}};
}


} // namespace fullmag::fdm::distributed::detail
