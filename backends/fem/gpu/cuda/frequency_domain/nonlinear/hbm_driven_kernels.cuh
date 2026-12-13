#pragma once

#include "gpu/cuda/frequency_domain/nonlinear/hbm_continuation.cuh"
#include "cpu/frequency_domain/nonlinear/driven_orbit.hpp"

namespace fullmag::fem::nonlinear::gpu::hbm {

struct Pump {
    const double *alpha;
    Vec cosine, sine;
    double gamma_over_reference;
    double amplitude;

    __device__ Vec field(Grid g, std::size_t node, double frequency) const {
        constexpr double inv_root_two = 0.70710678118654752440;
        const double2 *b = g.basis + (node / g.shape.spins) * g.shape.modes;
        const Vec rf = (amplitude * inv_root_two) * (b[1].x * cosine + b[2].x * sine);
        return (gamma_over_reference / frequency) * (read(g.field + 3*node) + rf);
    }
};

// The pump fixes the phase. The only possible border is the PALC plane.
static __global__ void driven_residual(Grid g, Pump pump, const double *x, double *local,
                                       unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    if (i >= g.nodes()) return;
    const double frequency = x[g.shape.coefficients()];
    if (!(frequency > 0) || !isfinite(frequency)) {
        local[2*i] = local[2*i+1] = CUDART_INF;
        return;
    }
    const auto &s = g.samples[i];
    const Vec m = read(g.m + 3*i), rate = s.velocity();
    const double alpha = pump.alpha[i % g.shape.spins];
    const Vec defect = rate - alpha * cross(m, rate) + cross(m, pump.field(g, i, frequency));
    local[2*i]   = dot(s.j[0], defect);
    local[2*i+1] = dot(s.j[1], defect);
}

static __global__ void driven_jacobian(Grid g, Pump pump, const double *x, const double *dh,
                                       bool arc, double2 *local, unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    const int width = g.shape.width(), directions = width + static_cast<int>(arc);
    if (i >= g.nodes()*directions) return;
    const auto phase = i / (static_cast<std::size_t>(g.shape.spins)*directions);
    const int spin = i % g.shape.spins, col = (i / g.shape.spins) % directions;
    const auto node = phase*g.shape.spins + spin;
    const Sample &s = g.samples[node];
    const auto &f = g.frame[spin];
    const double alpha = pump.alpha[spin], frequency = x[g.shape.coefficients()];
    const Vec m = read(g.m + 3*node), v = s.velocity();
    const Vec h = pump.field(g, node, frequency);
    const Vec torque = cross(m, h);
    const Vec defect = v - alpha * cross(m, v) + torque;
    Vec delta{}, by_rate{};
    const bool own_spin = col < width && spin == col / 2;
    if (col == width) {
        // The RF quadratures do not vary with frequency at fixed pump phase.
        delta = (-1.0 / frequency) * torque;
    } else {
        const auto jvp = (phase*width + col)*g.shape.spins + spin;
        const Vec field_delta = (pump.gamma_over_reference / frequency) * read(dh + 3*jvp);
        delta = cross(m, field_delta);
        if (own_spin) {
            const Vec dm = s.j[col & 1];
            const Vec dv = s.rate[0] * s.curvature(f, 0, col & 1)
                         + s.rate[1] * s.curvature(f, 1, col & 1);
            delta = delta + dv - alpha * (cross(dm, v) + cross(m, dv)) + cross(dm, h);
            by_rate = dm - alpha * cross(m, dm);
        }
    }
    for (int row = 0; row < 2; ++row) {
        const double moving_projection = own_spin ? dot(s.curvature(f, row, col & 1), defect) : 0.0;
        local[2*i+row] = make_double2(dot(s.j[row], delta) + moving_projection, dot(s.j[row], by_rate));
    }
}

__device__ inline double pointwise_defect(double defect, double rate, double rms, double floor) {
    if (!isfinite(defect) || !isfinite(rate) || !isfinite(rms) || !isfinite(floor)) return CUDART_INF;
    if (defect <= floor) return 0.0;
    const double scale = fmax(rate, rms);
    return scale > 0.0 ? defect / scale : CUDART_INF;
}

__device__ inline Vec abs_vec(Vec v) { return {fabs(v.x), fabs(v.y), fabs(v.z)}; }

__device__ inline Vec absolute_cross_terms(Vec a, Vec b) {
    return {fabs(a.y*b.z) + fabs(a.z*b.y), fabs(a.z*b.x) + fabs(a.x*b.z),
            fabs(a.x*b.y) + fabs(a.y*b.x)};
}

// Compute both local and RMS defects in the full Cartesian space on a
// shifted, independently synthesized grid. All rates are divided by omega.
// The bias is a valid reference rate only at zero RF, never at weak drive.
static __global__ void driven_certificate(Grid g, Pump pump, double frequency, double *out,
                                          unsigned long long *counter) {
    mark_kernel(counter);
    double speed2 = 0.0, field2 = 0.0;
    const bool equilibrium = pump.amplitude == 0.0;
    for (std::size_t i = threadIdx.x; i < g.nodes(); i += threads) {
        const double weight = g.frame[i % g.shape.spins].weight / g.phases;
        const Vec v = g.samples[i].velocity();
        speed2 += weight * dot(v, v);
        if (equilibrium) {
            const Vec h = pump.field(g, i, frequency);
            field2 += weight * dot(h, h);
        }
    }
    const double rms = sqrt(reduce(speed2));
    const double static_rms = sqrt(reduce(field2));
    double peak = 0.0, defect2 = 0.0, rates2 = 0.0, error2 = 0.0;
    constexpr double eps4 = 4.0 * 2.22044604925031308085e-16;
    for (std::size_t i = threadIdx.x; i < g.nodes(); i += threads) {
        const int spin = i % g.shape.spins;
        const double weight = g.frame[spin].weight / g.phases;
        const Vec m = read(g.m + 3*i), v = g.samples[i].velocity();
        const Vec h = pump.field(g, i, frequency);
        const Vec damping = pump.alpha[spin] * cross(m, v);
        const Vec torque = cross(m, h);
        const Vec residual = v - damping + torque;
        const Vec bound = eps4 * (absolute_cross_terms(m, h)
                          + abs_vec(v) + abs_vec(damping) + abs_vec(torque));
        const double defect = length(residual);
        const double rates = norm3d(length(v), length(damping), length(torque));
        if (!(fabs(length(m)-1.0) <= 1.e-10) || !isfinite(defect) || !isfinite(rates)) {
            peak = CUDART_INF;
        } else if (equilibrium) {
            peak = fmax(peak, fmax(length(v),
                pointwise_defect(fmax(defect, rates), length(h), static_rms, 0.0)));
        } else {
            peak = fmax(peak, pointwise_defect(defect, rates, rms, length(bound)));
        }
        defect2 += weight * defect * defect;
        rates2 += weight * rates * rates;
        error2 += weight * dot(bound, bound);
    }
    const double numerator = sqrt(reduce(defect2));
    const double denominator = sqrt(reduce(rates2));
    const double floor = sqrt(reduce(error2));
    const double local = reduce<true>(peak);
    if (!threadIdx.x) {
        double global = CUDART_INF;
        if (isfinite(numerator) && isfinite(denominator) && isfinite(floor)) {
            if (equilibrium) {
                global = pointwise_defect(fmax(numerator, denominator), static_rms, 0.0, 0.0);
            } else if (denominator <= floor && numerator <= floor) {
                global = 0.0;
            } else if (denominator > 0.0) {
                global = numerator / denominator;
            }
        }
        out[0] = fmax(local, global);
    }
}

} // namespace fullmag::fem::nonlinear::gpu::hbm
