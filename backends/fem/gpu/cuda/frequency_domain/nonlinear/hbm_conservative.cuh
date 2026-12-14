#pragma once

#include "gpu/cuda/frequency_domain/nonlinear/hbm_system.cuh"

#include <cstdio>

namespace fullmag::fem::nonlinear::gpu::hbm {

struct Conservative {
    double field_scale;
    double target;
    double speed;
    double scale;
};

// Phase, action and their derivatives can be computed without another grid:
// Parseval holds exactly for the resolved real Fourier polynomials.
static __global__ void seed_metrics(Shape shape, const Frame *frame, const double *x,
                                    double *out, unsigned long long *counter) {
    mark_kernel(counter);
    double action = 0.0, speed2 = 0.0;
    for (int i = threadIdx.x; i < shape.coefficients(); i += threads) {
        const double weight = shape.weight(frame, i);
        const double d = shape.derivative(x, i);
        speed2 += weight * d * d;
        action += (i & 1 ? -0.5 : 0.5) * weight * x[i] * shape.derivative(x, i ^ 1);
    }
    const double area = reduce(action);
    const double speed = sqrt(reduce(speed2));
    if (threadIdx.x == 0) {
        out[0] = area;
        out[1] = speed;
    }
}

static __global__ void scale_seed(Shape shape, double *x, double scale,
                                  unsigned long long *counter) {
    mark_kernel(counter);
    const int i = static_cast<int>(index());
    if (i >= shape.width() && i < shape.coefficients()) x[i] *= scale;
}

static __global__ void action_rows(Shape shape, Conservative parameters, const Frame *frame,
                                   const double *x, const double *seed, double *r, double *jac,
                                   unsigned long long *counter) {
    mark_kernel(counter);
    const int n = shape.coefficients();
    double phase = 0.0, action = 0.0;
    for (int i = threadIdx.x; i < n; i += threads) {
        const double w = shape.weight(frame, i);
        const double p = w * shape.derivative(seed, i) / parameters.speed / parameters.scale;
        const double a = (i & 1 ? -w : w) * shape.derivative(x, i ^ 1);
        phase += p * (x[i] - seed[i]);
        action += 0.5 * x[i] * a;
        if (jac) {
            auto *column = jac + static_cast<std::size_t>(n + 2)*i;
            column[n] = p;
            column[n+1] = a / parameters.target;
        }
    }
    const double gauge = reduce(phase);
    const double area = reduce(action);
    if (threadIdx.x == 0) {
        if (r) {
            r[n] = gauge;
            r[n+1] = (area - parameters.target) / parameters.target;
        }
        if (jac) {
            for (int i = n; i < n+2; ++i) {
                auto *column = jac + static_cast<std::size_t>(n + 2)*i;
                column[n] = column[n+1] = 0.0;
            }
        }
    }
}

static __global__ void conservative_residual(Grid g, Conservative parameters, const double *x,
                                             double *local, unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    if (i >= g.nodes()) return;
    const auto &s = g.samples[i];
    const Vec field = parameters.field_scale * read(g.field + 3*i);
    const double omega = x[g.shape.coefficients()], nu = x[g.shape.coefficients()+1];
    local[2*i]   = (-dot(s.j[0], field) - omega*s.rate[1] + nu*s.rate[0]) / parameters.scale;
    local[2*i+1] = (-dot(s.j[1], field) + omega*s.rate[0] + nu*s.rate[1]) / parameters.scale;
}

// For each phase this gives [direction][equation] pairs (dR/dq, dR/dq').
// Two more columns contain frequency and unfolding derivatives.
static __global__ void conservative_jacobian(Grid g, Conservative parameters, const double *x,
                                             const double *dh, double2 *local,
                                             unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    const int width = g.shape.width();
    if (i >= g.nodes() * (width + 2)) return;
    const auto p = i / (static_cast<std::size_t>(width + 2) * g.shape.spins);
    const int col = (i / g.shape.spins) % (width + 2), spin = i % g.shape.spins;
    const auto node = p*g.shape.spins + spin;
    const Sample &s = g.samples[node];
    const Vec h = parameters.field_scale * read(g.field + 3*node);
    const Vec variation = col < width ? parameters.field_scale *
        read(dh + 3*((p*width + col)*g.shape.spins + spin)) : Vec{};
    for (int row = 0; row < 2; ++row) {
        double a, b = 0.0;
        if (col == width) {
            a = row ? s.rate[0] : -s.rate[1];
        } else if (col == width + 1) {
            a = s.rate[row];
        } else {
            a = -dot(s.j[row], variation);
            if (spin == col / 2) {
                a -= dot(s.curvature(g.frame[spin], row, col & 1), h);
                b = row == (col & 1) ? x[g.shape.coefficients() + 1]
                                     : (row ? 1.0 : -1.0) * x[g.shape.coefficients()];
            }
        }
        local[2*i + row] = make_double2(a / parameters.scale, b / parameters.scale);
    }
}

// Certify the unprojected three-component LLG on the shifted validation grid.
// Divide both rates by omega before the norms to retain weak-field sensitivity.
static __global__ void conservative_certificate(Grid g, double gamma_over_omega, double *out,
                                                unsigned long long *counter) {
    mark_kernel(counter);
    double speed2 = 0.0, action = 0.0;
    for (std::size_t i = threadIdx.x; i < g.nodes(); i += threads) {
        const auto &s = g.samples[i];
        const double weight = g.frame[i % g.shape.spins].weight / g.phases;
        const Vec v = s.velocity();
        speed2 += weight * dot(v, v);
        action += 0.5 * weight * (s.q[0]*s.rate[1] - s.q[1]*s.rate[0]);
    }
    const double rms = sqrt(reduce(speed2));
    const double area = reduce(action);
    double peak = 0.0, defect2 = 0.0;
    for (std::size_t i = threadIdx.x; i < g.nodes(); i += threads) {
        const Vec m = read(g.m + 3*i);
        const Vec v = g.samples[i].velocity();
        const Vec rhs = -gamma_over_omega * cross(m, read(g.field + 3*i));
        const double defect = length(v - rhs);
        const double scale = fmax(rms, fmax(length(v), length(rhs)));
        if (!isfinite(defect) || !(scale > 0) || fabs(length(m) - 1.0) > 1.e-10) {
            peak = CUDART_INF;
        } else {
            peak = fmax(peak, defect / scale);
        }
        defect2 += g.frame[i % g.shape.spins].weight * defect * defect / g.phases;
    }
    const double local = reduce<true>(peak);
    const double global = sqrt(reduce(defect2));
    if (threadIdx.x == 0) {
        out[0] = rms > 0.0 && isfinite(rms) ? fmax(local, global / rms) : CUDART_INF;
        out[1] = area;
    }
}

struct ConservativeSystem final : Balance {
    Conservative parameters{};

    ConservativeSystem(OrbitField &field, const fd::ConservativeOrbitProblem &problem)
        : Balance(field, Layout::make(problem.spin_count, problem.harmonics, problem.phase_samples,
                  problem.validation_samples, problem.seed_phase_count, problem.seed_phase_count),
                  problem.reference_m_aos, problem.spin_action_j_s) {
        initialize(problem.seed_m_aos);
        set_scalars(1.0, 0.0);
        const auto measure_seed = [&]() {
            seed_metrics<<<1, threads, 0, ws.stream()>>>(
                shape, frames.data(), x.data(), scratch.data(), ws.counter());
            ws.launched("HBM action and phase speed");
            std::array<double, 2> metrics{};
            scratch.download(metrics.data(), metrics.size());
            return metrics;
        };
        auto metrics = measure_seed();
        const double target = problem.target_action_j_s == 0.0
            ? metrics[0] : problem.target_action_j_s / chart.total_action;
        if (positive(metrics[0]) && positive(target) && target != metrics[0]) {
            // Action is quadratic in the nonzero modes. Start on its level set
            // if possible, otherwise leave the seed to the bordered corrector.
            seed_state.copy_from(x.data(), x.size());
            scale_seed<<<blocks(shape.coefficients()), threads, 0, ws.stream()>>>(
                shape, x.data(), std::sqrt(target)/std::sqrt(metrics[0]), ws.counter());
            ws.launched("HBM initial action scaling");
            if (reconstruct(grid(projection_basis), x)) {
                metrics = measure_seed();
            } else {
                x.swap(seed_state);
            }
        }
        if (!positive(target) || !positive(metrics[1]) || metrics[1] <= 1.e-12) {
            throw std::invalid_argument("HBM must start with a nonstationary seed and positive action");
        }
        seed_state.copy_from(x.data(), x.size());
        parameters = {problem.gamma0_m_per_a_s / problem.frequency_seed_rad_s,
                      target, metrics[1], std::min(metrics[1], 1.0)};
    }

    bool evaluate(const Buffer<double> &point) {
        const auto g = grid(projection_basis);
        if (!reconstruct(g, point)) return false;
        provider.evaluate_batch(g.m, g.phases, g.field, nullptr, 0.0);
        conservative_residual<<<blocks(g.nodes()), threads, 0, ws.stream()>>>(
            g, parameters, point.data(), local_residual.data(), ws.counter());
        ws.launched("HBM conservative equations");
        project(g);
        action_rows<<<1, threads, 0, ws.stream()>>>(
            shape, parameters, frames.data(), point.data(), seed_state.data(),
            residual.data(), nullptr, ws.counter());
        ws.launched("HBM action and phase constraints");
        return true;
    }

    void assemble() {
        const auto g = grid(projection_basis);
        tangent_batch(g);
        conservative_jacobian<<<blocks(g.nodes()*(shape.width()+2)), threads, 0, ws.stream()>>>(
            g, parameters, x.data(), dh.data(), local_jacobian.data(), ws.counter());
        ws.launched("HBM conservative tangent");
        assemble_coefficients(g, shape.coefficients()+2);
        action_rows<<<1, threads, 0, ws.stream()>>>(
            shape, parameters, frames.data(), x.data(), seed_state.data(),
            nullptr, jacobian.data(), ws.counter());
        ws.launched("HBM constraint derivatives");
    }

    void certify(const fd::ConservativeOrbitProblem &problem, fd::ConservativeOrbitResult &result) {
        const auto values = scalars(x);
        result.frequency_reference_rad_s = problem.frequency_seed_rad_s;
        result.angular_frequency_rad_s = problem.frequency_seed_rad_s * values[0];
        result.unfolding_parameter = values[1];
        if (!positive(result.angular_frequency_rad_s) || !std::isfinite(values[1])) {
            throw Nonconvergence("HBM returned invalid frequency or unfolding");
        }
        const auto g = grid(validation_basis);
        if (!reconstruct(g, x)) throw Nonconvergence("HBM validation reached the Lambert antipode");
        provider.evaluate_batch(g.m, g.phases, g.field, nullptr, 0.0);
        conservative_certificate<<<1, threads, 0, ws.stream()>>>(
            g, problem.gamma0_m_per_a_s / result.angular_frequency_rad_s, scratch.data(), ws.counter());
        ws.launched("HBM independent LLG and action certificate");
        double measures[2]{};
        scratch.download(measures, 2);
        result.relative_llg_residual = measures[0];
        result.action_j_s = measures[1] * chart.total_action;
        if (!positive(result.action_j_s) ||
            !(std::abs(measures[1]/parameters.target-1.0) <= problem.residual_rtol)) {
            throw Nonconvergence("independent GPU action certificate rejected the HBM orbit");
        }
        if (!(result.relative_llg_residual <= problem.residual_rtol)) {
            char message[192]{};
            std::snprintf(message, sizeof(message),
                          "unprojected GPU LLG defect %.8e exceeds %.8e; refine the harmonic band or quadrature",
                          result.relative_llg_residual, problem.residual_rtol);
            throw Nonconvergence(message);
        }
        verify_period();
        publish_samples(result);
        result.physics_fingerprint = problem.physics_fingerprint;
        result.certified = true;
    }
};

} // namespace fullmag::fem::nonlinear::gpu::hbm
