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

// Gaussian rules for the probability density 1-|t| on [-1,1]. The even
// moments are 2/((k+1)(k+2)), the odd moments vanish. Nodes and weights
// integrate polynomials through degree 2N-1 on each axis.
using RulePoint = std::array<double,2>;
static constexpr std::array<RulePoint,5> film_rule5{{
    {-0.82144059973838152787,0.051658257765490621791},
    {-0.44992035245984196335,0.23947324070545739044},
    {0.0,0.41773700305810397554},
    {0.44992035245984196335,0.23947324070545739044},
    {0.82144059973838152787,0.051658257765490621791}
}};
static constexpr std::array<RulePoint,4> film_rule8_positive{{
    {0.15462908084026114053,0.26861373161104040719},
    {0.46470084488963897540,0.15758423371338040053},
    {0.73012611044888620082,0.062272586069543355014},
    {0.91649860178182340764,0.011529448606035851144}
}};
static constexpr std::array<RulePoint,6> film_rule12_positive{{
    {0.11010526338164065840,0.20011296179212584301},
    {0.33328835210720436644,0.14562660979866054456},
    {0.54195995388295437056,0.090099132467309189787},
    {0.72266295473710251418,0.045170184209920916096},
    {0.86444630525001653343,0.016168988811444282017},
    {0.95885674971633416686,0.0028221229205392041502}
}};

template<std::size_t N>
static constexpr std::array<RulePoint,2*N> symmetric_rule(const std::array<RulePoint,N>& positive) {
    std::array<RulePoint,2*N> rule{};
    for (std::size_t i=0; i<N; ++i) {
        rule[N-1-i]={-positive[i][0],positive[i][1]};
        rule[N+i]=positive[i];
    }
    return rule;
}

template<std::size_t N>
static Tensor film_average(const Vec3& h, const Vec3& x,
                           const std::array<std::ptrdiff_t,3>& delta,
                           const std::array<RulePoint,N>& rule) {
    // Differences of two uniform cell coordinates have triangular density.
    // Evaluate at |x| and restore parity to make axis zeros and reflections exact.
    const Vec3 ax{std::abs(x[0]),std::abs(x[1]),std::abs(x[2])};
    const double volume=h[0]*h[1]*h[2]/(4.0*pi);
    std::array<double,6> sum{}, correction{};
    for (const auto& a : rule) for (const auto& b : rule) for (const auto& c : rule) {
        const Vec3 q{ax[0]+h[0]*a[0],ax[1]+h[1]*b[0],ax[2]+h[2]*c[0]};
        const double inv=1.0/std::sqrt(q[0]*q[0]+q[1]*q[1]+q[2]*q[2]);
        const double factor=volume*a[1]*b[1]*c[1]*inv*inv*inv;
        const Vec3 n{q[0]*inv,q[1]*inv,q[2]*inv};
        const std::array<double,6> term{
            factor*(1-3*n[0]*n[0]),factor*(1-3*n[1]*n[1]),factor*(1-3*n[2]*n[2]),
            -3*factor*n[0]*n[1],-3*factor*n[0]*n[2],-3*factor*n[1]*n[2]};
        for (int i=0; i<6; ++i) {
            const double next=sum[i]+term[i];
            correction[i] += std::abs(sum[i]) >= std::abs(term[i])
                ? (sum[i]-next)+term[i] : (term[i]-next)+sum[i];
            sum[i]=next;
        }
    }
    for (int i=0; i<6; ++i) sum[i]+=correction[i];
    auto mixed = [&](int k, int i, int j) {
        if (delta[i]==0 || delta[j]==0) return 0.0;
        return (delta[i]<0) != (delta[j]<0) ? -sum[k] : sum[k];
    };
    const double xy=mixed(3,0,1), xz=mixed(4,0,2), yz=mixed(5,1,2);
    return {{{sum[0],xy,xz},{xy,sum[1],yz},{xz,yz,sum[2]}}};
}

Tensor newell_tensor(const Vec3& spacing, const std::array<std::ptrdiff_t,3>& delta, bool allow_dipole) {
    const double scale = std::max({spacing[0], spacing[1], spacing[2]});
    const Vec3 h{spacing[0]/scale, spacing[1]/scale, spacing[2]/scale};
    Vec3 x{};
    for (int d=0; d<3; ++d) x[d]=static_cast<double>(delta[d])*h[d];
    // Coordinates are normalized by the largest cell width. The corner sum
    // loses precision at large lags, especially for thin cells.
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
    if (!allow_dipole && r >= 2.0) {
        static constexpr auto rule8=symmetric_rule(film_rule8_positive);
        static constexpr auto rule12=symmetric_rule(film_rule12_positive);
        if (r >= 16.0) return film_average(h,x,delta,film_rule5);
        if (r >= 4.0) return film_average(h,x,delta,rule8);
        return film_average(h,x,delta,rule12);
    }
    // Evaluate the near-film stencil in one octant, then restore parity.
    if (!allow_dipole) for (double& coordinate : x) coordinate=std::abs(coordinate);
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
    if (!allow_dipole) {
        auto parity = [&](int k, int i, int j) {
            if (delta[i]==0 || delta[j]==0) return 0.0;
            return (delta[i]<0) != (delta[j]<0) ? -sum[k] : sum[k];
        };
        sum[3]=parity(3,0,1);
        sum[4]=parity(4,0,2);
        sum[5]=parity(5,1,2);
    }
    return {{{sum[0],sum[3],sum[4]}, {sum[3],sum[1],sum[5]}, {sum[4],sum[5],sum[2]}}};
}


} // namespace fullmag::fdm::distributed::detail
