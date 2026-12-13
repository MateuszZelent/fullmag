#pragma once

#include "gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_kernels.cuh"

namespace fullmag::fem::nonlinear::gpu::hbm {

__device__ inline double radial_fraction(Vec m, Vec tau) {
    if (!isfinite(tau.x) || !isfinite(tau.y) || !isfinite(tau.z)) return CUDART_INF;
    const double scale = fmax(fabs(tau.x), fmax(fabs(tau.y), fabs(tau.z)));
    if (!scale) return 0;
    const Vec u{tau.x/scale, tau.y/scale, tau.z/scale};
    const double floor = 8.0 * eps64 * dot(abs_vec(m), abs_vec(u));
    const double radial = fabs(dot(m, u));
    return radial <= floor ? 0.0 : radial/length(u);
}

// Independent of the projected residual. All terms below are Cartesian,
// including the radial component of the supplied current-induced torque.
static __global__ void autonomous_certificate(Grid g, DcDrive dc, double omega, double total_action,
                                              double *out, unsigned long long *counter) {
    mark_kernel(counter);
    double motion = 0.0;
    for (std::size_t i = threadIdx.x; i < g.nodes(); i += threads) {
        const double weight = g.frame[i % g.shape.spins].weight / g.phases;
        const Vec velocity = omega * g.samples[i].velocity();
        motion += weight * dot(velocity, velocity);
    }
    const double rms = sqrt(reduce(motion));
    double peak = 0.0, radial = 0.0, defect2 = 0.0, rhs2 = 0.0, bound2 = 0.0;
    double gilbert = 0.0, current = 0.0;
    for (std::size_t i = threadIdx.x; i < g.nodes(); i += threads) {
        const int spin = i % g.shape.spins;
        const double weight = g.frame[spin].weight / g.phases;
        const Gilbert dynamics(dc.gamma, dc.alpha[spin]);
        const Vec m = read(g.m + 3*i), h = read(g.field + 3*i), tau = read(dc.tau + 3*i);
        const Vec velocity = omega * g.samples[i].velocity();
        const Vec torque = cross(m, h);
        const Vec precession = dynamics.precession * torque;
        const Vec damping = dynamics.damping * cross(m, torque);
        const Vec rhs = precession + damping + tau;
        const Vec defect = velocity - rhs;
        const Vec bound = (64.0 * eps64) *
            (abs_vec(velocity) + abs_vec(precession) + abs_vec(damping) + abs_vec(tau));
        if (!(fabs(length(m) - 1.0) <= 1.e-10)) peak = CUDART_INF;
        peak = fmax(peak, pointwise_defect(length(defect), fmax(length(velocity), length(rhs)),
                                           rms, length(bound)));
        // No mass average may hide an invalid torque on a low-weight node.
        radial = fmax(radial, radial_fraction(m, tau));
        defect2 += weight * dot(defect, defect);
        rhs2 += weight * dot(rhs, rhs);
        bound2 += weight * dot(bound, bound);
        const double factor = dc.gamma * total_action * weight;
        gilbert += factor * dynamics.damping * dot(torque, torque);
        current -= factor * dot(h, tau);
    }
    const double numerator = sqrt(reduce(defect2));
    const double rate = sqrt(reduce(rhs2));
    const double floor = sqrt(reduce(bound2));
    const double local = reduce<true>(peak);
    const double tangency = reduce<true>(radial);
    const double pg = reduce(gilbert);
    const double pj = reduce(current);
    if (!threadIdx.x) {
        out[0] = fmax(local, pointwise_defect(numerator, rate, rms, floor));
        out[1] = tangency;
        out[2] = pg;
        out[3] = pj;
    }
}

static __global__ void anchor_correlations(Shape shape, const Frame *frames, const double *reference,
                                            const double *x, double2 *sums,
                                            unsigned long long *counter) {
    mark_kernel(counter);
    const int width = shape.width(), first = (2*blockIdx.x+1)*width;
    double cosine = 0.0, sine = 0.0;
    for (int j = threadIdx.x; j < width; j += threads) {
        const int i = first + j;
        const double w = frames[j/2].weight;
        cosine += w * (reference[i]*x[i] + reference[i+width]*x[i+width]);
        sine   += w * (reference[i]*x[i+width] - reference[i+width]*x[i]);
    }
    const double c = reduce(cosine);
    const double s = reduce(sine);
    if (!threadIdx.x) sums[blockIdx.x] = make_double2(c, s);
}

static __global__ void rotate_anchor(Shape shape, double *x, double shift,
                                      unsigned long long *counter) {
    mark_kernel(counter);
    const int i = static_cast<int>(index());
    const int width = shape.width();
    if (i >= width * (shape.modes/2)) return;
    const int harmonic = 1 + i/width, j = (2*harmonic-1)*width + i%width;
    double s, c;
    sincos(harmonic*shift, &s, &c);
    const double a = x[j], b = x[j+width];
    x[j] = a*c + b*s;
    x[j+width] = b*c - a*s;
}

static __global__ void anchor_distance(Shape shape, const Frame *frames, const double *a,
                                        const double *b, double *out, unsigned long long *counter) {
    mark_kernel(counter);
    const int n = shape.coefficients()+2;
    double sum = 0.0;
    for (int i = threadIdx.x; i < n; i += threads) {
        const double delta = b[i] - a[i];
        sum += continuation_weight(shape, frames, n, i) * delta * delta;
    }
    const double distance = sqrt(reduce(sum));
    if (!threadIdx.x) *out = distance;
}

} // namespace fullmag::fem::nonlinear::gpu::hbm
