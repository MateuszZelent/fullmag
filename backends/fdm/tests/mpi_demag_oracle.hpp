#pragma once

// Small-grid test oracle only. The O(N^2) cell-pair evaluation is deliberately
// independent of an FFT implementation and is never linked into the solver.
#include "../cpu/distributed/exchange.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdlib>
#include <vector>

namespace demag_oracle {
using fullmag::fdm::distributed::Vec3;
using fullmag::fdm::distributed::GridPlan;
using fullmag::fdm::distributed::GridPartition;
using Tensor = std::array<Vec3, 3>;
constexpr double pi = 3.14159265358979323846;

// Newell, Williams & Dunlop (1993), as in fullmag-fdm-demag/newell.rs.
// Coordinates are scaled to cell dimensions before evaluating the stencil.
inline double f(double x, double y, double z) {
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

inline double g(double x, double y, double z) {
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

inline Tensor newell_tensor(const Vec3& spacing, const std::array<std::ptrdiff_t,3>& delta) {
    const double scale = std::max({spacing[0], spacing[1], spacing[2]});
    const Vec3 h{spacing[0]/scale, spacing[1]/scale, spacing[2]/scale};
    Vec3 x{};
    for (int d=0; d<3; ++d) x[d]=static_cast<double>(delta[d])*h[d];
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

// Independent volume-average oracle for separated film cells. Split the
// triangular difference density at zero and use ordinary Gauss-Legendre on
// each half. This avoids cancellation in the corner sum at large lags.
inline Tensor film_tensor(const Vec3& spacing, const std::array<std::ptrdiff_t,3>& delta) {
    const double scale = std::max({spacing[0], spacing[1], spacing[2]});
    const Vec3 h{spacing[0]/scale, spacing[1]/scale, spacing[2]/scale};
    Vec3 x{};
    for (int d=0; d<3; ++d) x[d]=static_cast<double>(delta[d])*h[d];
    if (std::hypot(x[0],x[1],x[2]) < 2.0) return newell_tensor(spacing,delta);
    static const auto rule = [] {
        constexpr double nodes[] = {0.18343464249564980494, 0.52553240991632898582,
                                    0.79666647741362673959, 0.96028985649753623168};
        constexpr double weights[] = {0.36268378337836198297, 0.31370664587788728734,
                                      0.22238103445337447054, 0.10122853629037625915};
        std::array<std::array<double,2>,16> points{};
        int n=0;
        for (int i=0; i<4; ++i) for (double side : {-1.0,1.0})
            for (double sign : {-1.0,1.0}) {
                const double t=(1.0+side*nodes[i])/2.0;
                points[n++]={sign*t, weights[i]*(1.0-t)/2.0};
            }
        return points;
    }();
    const double volume = h[0]*h[1]*h[2]/(4.0*pi);
    Tensor result{};
    for (const auto& a : rule) for (const auto& b : rule) for (const auto& c : rule) {
        const Vec3 q{x[0]+h[0]*a[0], x[1]+h[1]*b[0], x[2]+h[2]*c[0]};
        const double r=std::hypot(q[0],q[1],q[2]);
        const double factor=volume*a[1]*b[1]*c[1]/(r*r*r);
        for (int i=0; i<3; ++i) for (int j=i; j<3; ++j)
            result[i][j] += factor*((i==j ? 1.0 : 0.0)-3.0*(q[i]/r)*(q[j]/r));
    }
    for (int i=0; i<3; ++i) for (int j=i+1; j<3; ++j) {
        if (delta[i]==0 || delta[j]==0) result[i][j]=0.0;
        result[j][i]=result[i][j];
    }
    return result;
}

inline std::array<std::ptrdiff_t,3> delta(const GridPlan& p, std::size_t i, std::size_t j) {
    const auto nx=p.shape[0], ny=p.shape[1];
    return {static_cast<std::ptrdiff_t>(i%nx)-static_cast<std::ptrdiff_t>(j%nx),
            static_cast<std::ptrdiff_t>((i/nx)%ny)-static_cast<std::ptrdiff_t>((j/nx)%ny),
            static_cast<std::ptrdiff_t>(i/(nx*ny))-static_cast<std::ptrdiff_t>(j/(nx*ny))};
}

inline bool ring_field(const GridPlan& plan, const GridPartition& part,
                       const std::vector<Vec3>& local_m, MPI_Comm comm, std::vector<Vec3>& field) {
    // All fixtures are small and have valid, non-empty partitions. Each rank
    // receives one source block at a time; it never stores the global field.
    static_assert(sizeof(Vec3) == 3*sizeof(double), "packed MPI vector required");
    if (local_m.size() != part.local_count()) return false;
    field.assign(part.local_count(), Vec3{});
    std::vector<Vec3> block=local_m;
    const int next=(part.rank+1)%part.size, prev=(part.rank+part.size-1)%part.size;
    for (int step=0; step<part.size; ++step) {
        const int owner=(part.rank-step+part.size)%part.size;
        const auto src=fullmag::fdm::distributed::build_grid_partition(plan, owner, part.size);
        for (std::size_t i=0; i<field.size(); ++i) for (std::size_t j=0; j<block.size(); ++j) {
            const auto n=newell_tensor(plan.spacing, delta(plan,part.global_id(i),src.global_id(j)));
            for (int c=0; c<3; ++c) for (int d=0; d<3; ++d)
                field[i][c] -= n[c][d]*block[j][d];
        }
        if (step+1 == part.size) break;
        const int incoming_owner=(owner+part.size-1)%part.size;
        const auto incoming_part=fullmag::fdm::distributed::build_grid_partition(plan, incoming_owner, part.size);
        std::vector<Vec3> incoming(incoming_part.local_count());
        const int rc=MPI_Sendrecv(block[0].data(), static_cast<int>(3*block.size()), MPI_DOUBLE, next, 1337,
            incoming[0].data(), static_cast<int>(3*incoming.size()), MPI_DOUBLE, prev, 1337,
            comm, MPI_STATUS_IGNORE);
        if (rc != MPI_SUCCESS) {
            MPI_Abort(comm, rc);
            std::abort();
        }
        block.swap(incoming);
    }
    return true;
}
} // namespace demag_oracle
