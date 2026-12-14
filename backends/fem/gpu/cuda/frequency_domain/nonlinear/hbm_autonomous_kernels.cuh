#pragma once

#include "gpu/cuda/frequency_domain/nonlinear/hbm_continuation.cuh"

namespace fullmag::fem::nonlinear::gpu::hbm {

constexpr double eps64 = 2.22044604925031308085e-16;

struct Gilbert {
    double precession, damping;

    __device__ Gilbert(double gamma, double alpha) {
        const double a = alpha <= 1.0 ? alpha : 1.0/alpha;
        const double scale = -gamma / (1.0 + a*a);
        precession = alpha <= 1.0 ? scale : scale * a * a;
        damping = scale * a;
    }

    __device__ Vec rhs(Vec m, Vec h, Vec tau) const {
        const Vec torque = cross(m, h);
        return precession * torque + damping * cross(m, torque) + tau;
    }

    __device__ Vec jvp(Vec m, Vec h, Vec dm, Vec dh, Vec dtau) const {
        const Vec delta = cross(dm, h) + cross(m, dh);
        return precession * delta + damping * (cross(dm, cross(m, h)) + cross(m, delta)) + dtau;
    }
};

// Invert the Gram matrix of the two Lambert columns. A failure at the
// chart boundary must invalidate the trial, including at a weak current.
__device__ inline double2 inverse_metric(const Sample &s, double b0, double b1) {
    const double g00 = dot(s.j[0], s.j[0]);
    const double g01 = dot(s.j[0], s.j[1]);
    const double g11 = dot(s.j[1], s.j[1]);
    const double det = g00*g11 - g01*g01;
    if (!(det > 0) || !isfinite(det)) return make_double2(CUDART_NAN, CUDART_NAN);
    return make_double2((g11*b0-g01*b1)/det, (g00*b1-g01*b0)/det);
}

__device__ inline double2 pullback(const Sample &s, Vec f) {
    return inverse_metric(s, dot(s.j[0], f), dot(s.j[1], f));
}

struct DcDrive {
    const double *alpha;
    const double *tau;
    double gamma;
    double frequency_scale;
};

static __global__ void autonomous_residual(Grid g, DcDrive dc, const double *x, double *local,
                                           unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    if (i >= g.nodes()) return;
    const Sample &s = g.samples[i];
    const Gilbert dynamics(dc.gamma, dc.alpha[i % g.shape.spins]);
    const Vec rhs = dynamics.rhs(read(g.m+3*i), read(g.field+3*i), read(dc.tau+3*i));
    const auto u = pullback(s, (1.0/dc.frequency_scale) * rhs);
    const double omega = x[g.shape.coefficients()];
    local[2*i]   = omega * s.rate[0] - u.x;
    local[2*i+1] = omega * s.rate[1] - u.y;
}

static __global__ void autonomous_jacobian(Grid g, DcDrive dc, const double *x,
                                           const double *dh, const double *dtau, bool arc,
                                           double2 *local, unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    const int width = g.shape.width(), directions = width + 1 + static_cast<int>(arc);
    if (i >= g.nodes()*directions) return;
    const auto phase = i / (static_cast<std::size_t>(g.shape.spins)*directions);
    const int spin = i % g.shape.spins, col = (i / g.shape.spins) % directions;
    const auto node = phase*g.shape.spins + spin;
    const Sample &s = g.samples[node];
    const int nc = g.shape.coefficients();
    const double inv = 1.0/dc.frequency_scale;
    const Vec tau = read(dc.tau + 3*node);
    if (col == width) {
        local[2*i]   = make_double2(s.rate[0], 0);
        local[2*i+1] = make_double2(s.rate[1], 0);
        return;
    }
    if (col == width+1) {
        // Torque is linear in signed J at fixed m. x[nc+1] is J/J0.
        const auto slope = pullback(s, (-inv/x[nc+1]) * tau);
        local[2*i]   = make_double2(slope.x, 0);
        local[2*i+1] = make_double2(slope.y, 0);
        return;
    }
    const auto jvp = (phase*width + col)*g.shape.spins + spin;
    const int axis = col & 1;
    const bool own = spin == col/2;
    const Gilbert dynamics(dc.gamma, dc.alpha[spin]);
    const Vec m = read(g.m + 3*node), h = read(g.field + 3*node);
    const Vec dm = own ? s.j[axis] : Vec{};
    Vec delta = inv * dynamics.jvp(m, h, dm, read(dh+3*jvp), read(dtau+3*jvp));
    double b0 = 0.0, b1 = 0.0;
    if (own) {
        // Differentiate (D^T D) u = D^T F including both derivatives of D.
        // This is the exact off-solution derivative used by Newton.
        const Vec f = inv * dynamics.rhs(m, h, tau);
        const auto u = pullback(s, f);
        const Vec normal = f - u.x*s.j[0] - u.y*s.j[1];
        const Vec d0 = s.curvature(g.frame[spin], 0, axis);
        const Vec d1 = s.curvature(g.frame[spin], 1, axis);
        delta = delta - u.x*d0 - u.y*d1;
        b0 = dot(d0, normal);
        b1 = dot(d1, normal);
    }
    const auto du = inverse_metric(s, b0+dot(s.j[0], delta), b1+dot(s.j[1], delta));
    local[2*i]   = make_double2(-du.x, own && axis == 0 ? x[nc] : 0.0);
    local[2*i+1] = make_double2(-du.y, own && axis == 1 ? x[nc] : 0.0);
}

static __global__ void autonomous_phase(Grid g, const double *reference, const double *x, int n,
                                        double *r, double *jac, unsigned long long *counter) {
    mark_kernel(counter);
    const int nc = g.shape.coefficients();
    double norm2 = 0.0, difference = 0.0, scale = 1.0;
    for (int i = threadIdx.x; i < nc; i += threads) {
        const double tangent = g.shape.derivative(reference, i);
        const double w = g.shape.weight(g.frame, i);
        difference += w * (x[i] - reference[i]) * tangent;
        norm2 += w * tangent * tangent;
        scale = fmax(scale, fabs(reference[i]));
    }
    const double value = reduce(difference);
    const double norm = sqrt(reduce(norm2));
    const double floor = 64.0 * eps64 * reduce<true>(scale);
    if (jac) {
        for (int i = threadIdx.x; i < n; i += threads) {
            jac[static_cast<std::size_t>(i)*n + nc] = i < nc
                ? g.shape.weight(g.frame, i) * g.shape.derivative(reference, i) / norm : 0.0;
        }
    } else if (!threadIdx.x) {
        r[nc] = norm > floor && isfinite(norm) ? value/norm : CUDART_INF;
    }
}

// Use the instantaneous speed for acceptance, leaving the residual and its
// Jacobian in the same fixed units throughout a Newton step.
static __global__ void autonomous_measure(Grid g, const double *x, int n, const double *r,
                                          double *out, unsigned long long *counter) {
    mark_kernel(counter);
    const int nc = g.shape.coefficients();
    double scale = 1.0, maximum = 0.0, speed2 = 0.0;
    for (int i = threadIdx.x; i <= nc; i += threads) {
        maximum = isfinite(r[i]) ? fmax(maximum, fabs(r[i])) : CUDART_INF;
        if (i < nc) scale = fmax(scale, fabs(x[i]));
    }
    for (std::size_t i = threadIdx.x; i < g.nodes(); i += threads) {
        const Vec v = g.samples[i].velocity();
        speed2 += g.frame[i % g.shape.spins].weight * dot(v, v) / g.phases;
    }
    const double motion = x[nc] * sqrt(reduce(speed2));
    const double floor = 64.0 * eps64 * reduce<true>(scale) * x[nc];
    const double defect = reduce<true>(maximum);
    if (!threadIdx.x) {
        const double plane = n == nc+2 ? fabs(r[nc+1]) : 0.0;
        *out = motion > floor && isfinite(motion) && isfinite(plane)
            ? fmax(defect/motion, plane) : CUDART_INF;
    }
}

static __global__ void seed_frequency(Grid g, double *x, const double *r, unsigned long long *counter) {
    mark_kernel(counter);
    const int nc = g.shape.coefficients();
    double projection = 0.0, norm2 = 0.0;
    for (int i = threadIdx.x; i < nc; i += threads) {
        const double tangent = g.shape.derivative(x, i);
        const double w = g.shape.weight(g.frame, i);
        projection += w * tangent * r[i];
        norm2 += w * tangent * tangent;
    }
    const double numerator = reduce(projection);
    const double denominator = reduce(norm2);
    if (!threadIdx.x && denominator > 0 && isfinite(denominator)) {
        const double estimate = x[nc] - numerator/denominator;
        if (estimate > 0 && isfinite(estimate)) x[nc] = estimate;
    }
}

} // namespace fullmag::fem::nonlinear::gpu::hbm
