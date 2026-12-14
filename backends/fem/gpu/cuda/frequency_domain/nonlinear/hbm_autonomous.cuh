#pragma once

#include "gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_certificate.cuh"
#include "cpu/frequency_domain/nonlinear/autonomous_orbit.hpp"
#include "shared/frequency_domain/nonlinear/orbit_phase_shift.hpp"

#include <cstdio>

namespace fullmag::fem::nonlinear::gpu::hbm {

class CertificateFailure final : public std::runtime_error {
public:
    using std::runtime_error::runtime_error;
};

struct AutonomousSystem final : Continuation {
    using Result = fd::AutonomousOrbitResult;
    const fd::AutonomousOrbitProblem &problem;
    const double target;
    Buffer<double> alpha, tau, dtau;
    Buffer<double2> correlations;
    DcDrive dc;
    double current_scale = 0.0, fixed_current = 0.0;
    bool arc = false;

    AutonomousSystem(OrbitField &field, const fd::AutonomousOrbitProblem &p)
        : Continuation(field, Layout::make(p.spin_count, p.harmonics, p.phase_samples,
              p.validation_samples, p.output_phase_count, p.seed_phase_count, 2),
              p.reference_m_aos, p.spin_action_j_s, 2),
          problem(p), target(std::min({p.newton_rtol, 0.01*p.llg_residual_rtol,
                                       0.01*p.power_balance_rtol})),
          alpha(ws, shape.spins), tau(ws, m.size()), dtau(ws, dm.size()),
          correlations(ws, p.harmonics),
          dc{alpha.data(), tau.data(), p.gamma0_m_per_a_s, 0.0} {
        if (p.spin_count != field.spin_count() || field.has_periodic_cell() ||
            !p.alpha_by_spin || !positive(p.gamma0_m_per_a_s) ||
            !tolerance(p.newton_rtol) || !tolerance(p.llg_residual_rtol) ||
            !tolerance(p.power_balance_rtol) || !positive(target) ||
            !p.max_iterations || p.max_iterations > 200 ||
            std::none_of(p.physics_fingerprint.begin(), p.physics_fingerprint.end(),
                         [](auto byte) { return byte != 0; })) {
            throw std::invalid_argument("invalid autonomous FEM GPU problem, limits or fingerprint");
        }
        for (std::size_t i = 0; i < p.spin_count; ++i) {
            if (!positive(p.alpha_by_spin[i])) {
                throw std::invalid_argument("autonomous FEM GPU requires damping on every active spin");
            }
        }
        alpha.upload(p.alpha_by_spin, p.spin_count);
    }

    int size() const { return shape.coefficients() + 1 + static_cast<int>(arc); }

    void phase(Grid g, const Buffer<double> &point, bool derivative) {
        autonomous_phase<<<1, threads, 0, ws.stream()>>>(
            g, seed_state.data(), point.data(), size(), residual.data(),
            derivative ? jacobian.data() : nullptr, ws.counter());
        ws.launched("HBM autonomous phase section");
    }

    double applied_current(const std::array<double, 2> &values) const {
        return arc ? values[1] * current_scale : fixed_current;
    }

    bool evaluate(const Buffer<double> &point) {
        const auto g = grid(projection_basis);
        const auto values = scalars(point);
        const double j = applied_current(values);
        if (!positive(values[0]*dc.frequency_scale) || !std::isfinite(j) || j == 0.0 ||
            std::signbit(j) != std::signbit(fixed_current) || !reconstruct(g, point)) return false;
        provider.evaluate_batch(g.m, g.phases, g.field, tau.data(), j);
        autonomous_residual<<<blocks(g.nodes()), threads, 0, ws.stream()>>>(
            g, dc, point.data(), local_residual.data(), ws.counter());
        ws.launched("HBM autonomous LLGS residual");
        project(g);
        phase(g, point, false);
        if (arc) plane(point, false);
        return true;
    }

    double measure(const Buffer<double> &point, int n) {
        autonomous_measure<<<1, threads, 0, ws.stream()>>>(
            grid(projection_basis), point.data(), n, residual.data(), scratch.data(), ws.counter());
        ws.launched("HBM autonomous relative defect");
        double value = 0;
        scratch.download(&value, 1);
        return value;
    }

    void assemble() {
        const auto g = grid(projection_basis);
        tangent_batch(g, dtau.data(), applied_current(scalars(x)));
        const auto columns = shape.width() + 1 + static_cast<int>(arc);
        autonomous_jacobian<<<blocks(g.nodes()*columns), threads, 0, ws.stream()>>>(
            g, dc, x.data(), dh.data(), dtau.data(), arc, local_jacobian.data(), ws.counter());
        ws.launched("HBM autonomous LLGS linearization");
        assemble_coefficients(g, size());
        phase(g, x, true);
        if (arc) plane(x, true);
    }

    // Do not publish intermediate fixed-current anchors, even if each was
    // valid before the change of phase section and arclength units.
    Result certify(double projected, bool output) {
        ws.check_interrupt();
        const auto values = scalars(x);
        const double omega = values[0]*dc.frequency_scale, j = applied_current(values);
        const auto g = grid(validation_basis);
        if (!(projected <= target) || !positive(omega) || !std::isfinite(j) || j == 0 ||
            std::signbit(j) != std::signbit(fixed_current) || !reconstruct(g, x)) {
            throw CertificateFailure("invalid projected LLGS residual, signed current, frequency or chart");
        }
        verify_period(false);
        provider.evaluate_batch(g.m, g.phases, g.field, tau.data(), j);
        autonomous_certificate<<<1, threads, 0, ws.stream()>>>(
            g, dc, omega, chart.total_action, scratch.data(), ws.counter());
        ws.launched("HBM independent Cartesian LLGS and work");
        double metrics[4]{};
        scratch.download(metrics, 4);
        const double pg = metrics[2], pj = metrics[3];
        const double imbalance = std::abs(pg + pj) / std::max(std::abs(pg), std::abs(pj));
        const double limit = std::max(128.0*eps64, std::min(1.e-10, problem.llg_residual_rtol));
        if (!(metrics[0] <= problem.llg_residual_rtol && metrics[1] <= limit &&
              pg < 0 && pj > 0 && imbalance <= problem.power_balance_rtol)) {
            char diagnostic[384]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "independent GPU LLGS %.6e, radial torque %.6e, work %.6e/%.6e W, imbalance %.6e",
                metrics[0], metrics[1], pg, pj, imbalance);
            throw CertificateFailure(diagnostic);
        }

        Result result{};
        result.angular_frequency_rad_s = omega;
        result.frequency_scale_rad_s = dc.frequency_scale;
        result.current_density_a_per_m2 = j;
        result.current_scale_a_per_m2 = current_scale;
        result.maximum_relative_tangency_tau = metrics[1];
        result.relative_llgs_residual = metrics[0];
        result.projected_residual = projected;
        result.gilbert_work_power_w = pg;
        result.current_work_power_w = pj;
        result.relative_power_imbalance = imbalance;
        result.fundamental_period_verified = true;
        result.physics_fingerprint = problem.physics_fingerprint;
        if (output) {
            result.spin_count = shape.spins;
            result.seed_phase_count = layout.seed;
            result.output_phase_count = layout.output;
            result.harmonics = shape.modes / 2;
            result.phase_samples = layout.phases;
            result.validation_samples = layout.validation;
            publish_orbit(result.sampled_m_aos);
        }
        result.certified = true;
        return result;
    }

    Result fixed(const double *seed, double j, double omega, bool output) {
        if (!positive(std::abs(j)) || !positive(omega)) {
            throw std::invalid_argument("2C requires nonzero signed current and a positive frequency seed");
        }
        arc = false;
        dc.frequency_scale = omega;
        current_scale = std::abs(j);
        fixed_current = j;
        initialize(seed);
        set_scalars(1.0, j/current_scale);
        seed_state.copy_from(x.data(), x.size());
        if (!evaluate(x) || !std::isfinite(measure(x, size()))) {
            throw std::invalid_argument("2C requires a resolvable nonstationary phase anchor");
        }
        seed_frequency<<<1, threads, 0, ws.stream()>>>(
            grid(projection_basis), x.data(), residual.data(), ws.counter());
        ws.launched("HBM autonomous initial velocity projection");
        auto result = certify(newton(*this, size(), target, problem.max_iterations), output);
        result.frequency_scale_rad_s = result.angular_frequency_rad_s;
        return result;
    }

    void align() {
        anchor_correlations<<<static_cast<unsigned>(correlations.size()), threads, 0, ws.stream()>>>(
            shape, frames.data(), seed_state.data(), x.data(), correlations.data(), ws.counter());
        ws.launched("HBM autonomous anchor correlations");
        std::vector<double2> terms(correlations.size());
        correlations.download(terms.data(), terms.size());
        std::vector<double> cosine(terms.size()+1), sine(terms.size()+1);
        for (std::size_t i = 0; i < terms.size(); ++i) {
            cosine[i+1] = terms[i].x;
            sine[i+1] = terms[i].y;
        }
        double shift = 0.0;
        if (!fd::orbit_chart::find_orbit_phase_shift(cosine, sine, shift)) {
            throw CertificateFailure("cannot align the fixed-current anchors");
        }
        rotate_anchor<<<blocks(correlations.size()*shape.width()), threads, 0, ws.stream()>>>(
            shape, x.data(), shift, ws.counter());
        ws.launched("HBM autonomous anchor rotation");
    }

    void refresh(Result &point, Buffer<double> &stored, bool second) {
        fixed_current = point.current_density_a_per_m2;
        x.copy_from(stored.data(), x.size());
        set_scalars(point.angular_frequency_rad_s / dc.frequency_scale, fixed_current / current_scale);
        if (second) align();
        else seed_state.copy_from(x.data(), x.size());
        if (!evaluate(x)) throw CertificateFailure("aligned anchor left the autonomous chart");
        point = certify(measure(x, size()), true);
        stored.copy_from(x.data(), x.size());
    }

    double initialize_pair(const double *a, double ja, double wa, const double *b, double jb, double wb,
                           Result &first, Result &second) {
        current_scale = std::max(std::abs(ja), std::abs(jb));
        if (!positive(std::abs(ja)) || !positive(std::abs(jb)) || ja == jb ||
            std::signbit(ja) != std::signbit(jb) || !positive(wa) || !positive(wb) ||
            ja/current_scale == 0 || jb/current_scale == 0) {
            throw std::invalid_argument("invalid 2C anchor pair, scales, frequency seeds or current signs");
        }
        first = fixed(a, ja, wa, false);
        previous.copy_from(x.data(), x.size());
        second = fixed(b, jb, wb, false);
        current.copy_from(x.data(), x.size());
        dc.frequency_scale = std::max(first.angular_frequency_rad_s, second.angular_frequency_rad_s);
        current_scale = std::max(std::abs(ja), std::abs(jb));
        refresh(first, previous, false);
        refresh(second, current, true);
        anchor_distance<<<1, threads, 0, ws.stream()>>>(
            shape, frames.data(), previous.data(), current.data(), scratch.data(), ws.counter());
        ws.launched("HBM autonomous anchor distance");
        double distance = 0.0;
        scratch.download(&distance, 1);
        if (!positive(distance)) throw CertificateFailure("unresolved 2C anchor secant");
        anchors = 2;
        return distance;
    }

    Result correct(double distance, double omega, double j) {
        arc = true;
        seed_state.copy_from(current.data(), current.size());
        predict(distance);
        const double projected = newton(*this, size(), target, problem.max_iterations);
        const auto values = scalars(x);
        const double displacement = published_plane(
            (values[0]*dc.frequency_scale - omega)/dc.frequency_scale,
            (values[1]*current_scale - j)/current_scale);
        if (!(displacement <= target)) {
            throw CertificateFailure("2C arclength step is unresolved in the published SI coordinates");
        }
        Result result = certify(std::max(projected, displacement), true);
        remember();
        return result;
    }
};

} // namespace fullmag::fem::nonlinear::gpu::hbm
