#pragma once

#include "gpu/cuda/frequency_domain/nonlinear/hbm_driven_kernels.cuh"

#include <cstdio>

namespace fullmag::fem::nonlinear::gpu::hbm {

struct DrivenSystem final : Continuation {
    const double frequency_scale;
    Buffer<double> alpha;
    Pump pump;
    bool arc = false;
    double accepted_frequency = 0.0;

    static Vec vector(const std::array<double, 3> &v) { return {v[0], v[1], v[2]}; }

    DrivenSystem(OrbitField &field, const fd::DrivenOrbitProblem &p, double scale)
        : Continuation(field, Layout::make(p.spin_count, p.harmonics, p.phase_samples,
              p.validation_samples, p.output_phase_count, p.seed_phase_count, 1),
              p.reference_m_aos, p.spin_action_j_s, 1),
          frequency_scale(scale), alpha(ws, shape.spins),
          pump{alpha.data(), vector(p.drive_cos_a_per_m_xyz), vector(p.drive_sin_a_per_m_xyz),
               p.gamma0_m_per_a_s / scale, 0.0} {
        if (p.spin_count != field.spin_count() || p.periodic_cell != field.has_periodic_cell() ||
            !p.alpha_by_spin || !positive(pump.gamma_over_reference) ||
            !tolerance(p.newton_rtol) || !tolerance(p.llg_residual_rtol) ||
            !p.max_iterations || p.max_iterations > 200 ||
            std::none_of(p.physics_fingerprint.begin(), p.physics_fingerprint.end(),
                         [](auto byte) { return byte != 0; })) {
            throw std::invalid_argument("invalid FEM GPU driven HBM problem, iteration limits or fingerprint");
        }
        bool damped = false, driven = false;
        for (std::size_t i = 0; i < p.spin_count; ++i) {
            const double value = p.alpha_by_spin[i];
            if (value < 0 || !std::isfinite(value)) {
                throw std::invalid_argument("invalid Gilbert damping in FEM GPU driven HBM");
            }
            damped |= value > 0;
        }
        for (const auto &v : {p.drive_cos_a_per_m_xyz, p.drive_sin_a_per_m_xyz}) {
            for (double value : v) {
                if (!std::isfinite(value)) throw std::invalid_argument("nonfinite RF quadrature");
                driven |= value != 0;
            }
        }
        if (!damped || !driven) {
            throw std::invalid_argument("driven FEM GPU orbit requires damping and a nonzero RF field");
        }
        alpha.upload(p.alpha_by_spin, p.spin_count);
        initialize(p.seed_m_aos);
    }

    bool evaluate(const Buffer<double> &point) {
        const auto g = grid(projection_basis);
        if (!reconstruct(g, point)) return false;
        provider.evaluate_batch(g.m, g.phases, g.field, nullptr, 0.0);
        driven_residual<<<blocks(g.nodes()), threads, 0, ws.stream()>>>(
            g, pump, point.data(), local_residual.data(), ws.counter());
        ws.launched("HBM driven Gilbert residual");
        project(g);
        if (arc) plane(point, false);
        return true;
    }

    void assemble() {
        const auto g = grid(projection_basis);
        tangent_batch(g);
        const int border = static_cast<int>(arc);
        driven_jacobian<<<blocks(g.nodes()*(shape.width()+border)), threads, 0, ws.stream()>>>(
            g, pump, x.data(), dh.data(), arc, local_jacobian.data(), ws.counter());
        ws.launched("HBM driven Gilbert linearization");
        assemble_coefficients(g, shape.coefficients()+border);
        if (arc) plane(x, true);
    }

    double certify(double frequency) {
        ws.check_interrupt();
        const auto g = grid(validation_basis);
        if (!positive(frequency) || !reconstruct(g, x)) {
            throw Nonconvergence("invalid RF frequency or antipodal orbit on validation grid");
        }
        provider.evaluate_batch(g.m, g.phases, g.field, nullptr, 0.0);
        driven_certificate<<<1, threads, 0, ws.stream()>>>(
            g, pump, frequency / frequency_scale, scratch.data(), ws.counter());
        ws.launched("HBM full Cartesian Gilbert certificate");
        double defect = 0.0;
        scratch.download(&defect, 1);
        return defect;
    }

    fd::DrivenOrbitStatus solve(const fd::DrivenOrbitProblem &p, double omega, double amplitude,
                                double distance, fd::DrivenOrbitResult &result,
                                char *error, std::size_t capacity) {
        using Status = fd::DrivenOrbitStatus;
        arc = distance > 0;
        pump.amplitude = amplitude;
        // Preserve the last accepted device Fourier state during fixed-frequency
        // startup ramp steps so adaptive step-halving retries cleanly after a
        // Newton or residual failure (`normal` is unused when `arc == false`).
        struct FixedStateRollback {
            Buffer<double> &state;
            const Buffer<double> &backup;
            bool active = false;
            ~FixedStateRollback() {
                if (active) {
                    try {
                        state.copy_from(backup.data(), state.size());
                    } catch (...) {
                    }
                }
            }
        } rollback{x, normal, false};
        if (arc) {
            predict(distance);
        } else {
            normal.copy_from(x.data(), x.size());
            rollback.active = true;
            set_scalars(omega / frequency_scale, 0.0);
        }

        double target = std::min(p.newton_rtol, 0.01 * p.llg_residual_rtol);
        int remaining = static_cast<int>(p.max_iterations);
        const int n = shape.coefficients() + static_cast<int>(arc);
        while (true) {
            result.projected_residual = newton(*this, n, target, remaining);
            remaining -= iterations;
            if (arc) omega = scalars(x)[0] * frequency_scale;
            result.relative_gilbert_residual = certify(omega);
            if (result.relative_gilbert_residual <= p.llg_residual_rtol) break;

            // A small absolute projected norm may still be inaccurate relative
            // to a weak RF response. Continue Newton within its original budget.
            const double next = 0.25 * result.projected_residual *
                (p.llg_residual_rtol / result.relative_gilbert_residual);
            if (remaining <= 0 || !(next > 0.0) || next >= target ||
                result.projected_residual <= 4*std::numeric_limits<double>::epsilon()) {
                std::snprintf(error, capacity,
                    "independent full-vector GPU Gilbert defect %.6e exceeds %.6e (projected %.6e)",
                    result.relative_gilbert_residual, p.llg_residual_rtol, result.projected_residual);
                return Status::residual_rejected;
            }
            target = next;
        }
        if (arc && !(published_plane((omega-accepted_frequency)/frequency_scale) <= p.newton_rtol)) {
            std::snprintf(error, capacity, "RF PALC displacement is unresolved at the published frequency");
            return Status::residual_rejected;
        }
        ws.check_interrupt();
        result.spin_count = shape.spins;
        result.seed_phase_count = layout.seed;
        result.output_phase_count = layout.output;
        result.harmonics = shape.modes / 2;
        result.phase_samples = layout.phases;
        result.validation_samples = layout.validation;
        result.angular_frequency_rad_s = omega;
        result.frequency_scale_rad_s = frequency_scale;
        result.drive_scale = amplitude;
        result.physics_fingerprint = p.physics_fingerprint;
        if (amplitude == 1.0) {
            publish_orbit(result.sampled_m_aos);
            // The common branch policy computes the initial secant length
            // from the two fixed solutions. Later secants stay on the GPU.
            if (!arc) {
                result.q_coefficients_aos.resize(shape.coefficients());
                x.download(result.q_coefficients_aos.data(), result.q_coefficients_aos.size());
            }
            remember();
            accepted_frequency = omega;
        }
        rollback.active = false;
        result.certified = true;
        return Status::success;
    }
};

} // namespace fullmag::fem::nonlinear::gpu::hbm
