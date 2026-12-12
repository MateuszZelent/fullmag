#include "cpu/frequency_domain/nonlinear/autonomous_orbit.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstdint>
#include <initializer_list>
#include <limits>
#include <vector>

namespace {

using namespace fullmag::fem::fd;

constexpr double kTwoPi = 6.283185307179586476925286766559;
constexpr double kGamma = 221100.0;
constexpr double kMu0 = 1.2566370614359173e-6;
constexpr double kHbar = 1.054571817e-34;
constexpr double kElementaryCharge = 1.602176634e-19;
constexpr std::size_t kPhases = 64u;

enum class TorqueKind {
    cpp,
    sot,
    zero,
    nonconservative_test,
};

struct MacrospinModel {
    std::size_t spin_count = 1u;
    std::vector<double> alpha{0.02};
    TorqueKind torque_kind = TorqueKind::cpp;
    double h0_a_per_m = 90000.0;
    double h1_a_per_m = 0.0;
    double saturation_magnetization_a_per_m = 8.0e5;
    double thickness_m = 2.0e-9;
    double cpp_polarizer_z = 1.0;
    double polarization = 0.42;
    double lambda = 1.6;
    double cpp_epsilon_prime = 0.025;
    double cpp_degree = 1.0;
    double sot_xi_dl = -0.08;
    double sot_xi_fl = 0.025;
    double target_mz = 0.7;
    double target_omega = 0.0;
    double reference_current = 1.0e10;
    double azimuthal_field_a_per_m = 0.0;
    double radial_corruption = 0.0;
    double azimuthal_alias = 0.0;
    double polar_alias = 0.0;
    std::size_t corrupted_spin = std::numeric_limits<std::size_t>::max();
    bool fail_field = false;
    bool exchange_pair = false;
    double transverse_field_a_per_m = 0.0;
    std::size_t field_batches = 0u;
    bool saw_nonzero_phase = false;
};

struct CancelState {
    bool cancelled = false;
};

void write_error(char *out, std::size_t capacity, const char *message) noexcept
{
    if (out != nullptr && capacity != 0u) {
        std::snprintf(out, capacity, "%s", message != nullptr ? message : "");
    }
}

bool evaluate_field(
    void *user_context,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const double *magnetization_aos,
    double *effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    auto *model = static_cast<MacrospinModel *>(user_context);
    if (model == nullptr || model->fail_field || phase_rad == nullptr ||
        magnetization_aos == nullptr || effective_field_aos == nullptr ||
        spin_count != model->spin_count) {
        write_error(error_message, error_capacity, "invalid test field callback input");
        return false;
    }
    ++model->field_batches;
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        if (!std::isfinite(phase_rad[phase])) {
            write_error(error_message, error_capacity, "test callback phase is non-finite");
            return false;
        }
        if (phase_rad[phase] != 0.0) model->saw_nonzero_phase = true;
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const std::size_t offset = 3u * (phase * spin_count + spin);
            const double *m = magnetization_aos + offset;
            double *h = effective_field_aos + offset;
            const double hz = model->h0_a_per_m + model->h1_a_per_m * m[2];
            h[0] = model->transverse_field_a_per_m;
            h[1] = 0.0;
            h[2] = hz;
            if (model->exchange_pair && spin_count == 2u) {
                const double *other = magnetization_aos + 3u * (phase * 2u + 1u - spin);
                const double coupling = spin == 0u ? 3.0e4 : 1.0e4;
                for (std::size_t c = 0u; c < 3u; ++c) {
                    h[c] += coupling * (other[c] - m[c]);
                }
            }
            if (model->torque_kind == TorqueKind::nonconservative_test) {
                const double transverse = std::hypot(m[0], m[1]);
                if (transverse <= 0.0) {
                    write_error(error_message, error_capacity,
                        "test azimuthal field is undefined at a pole");
                    return false;
                }
                h[0] += model->azimuthal_field_a_per_m * (-m[1] / transverse);
                h[1] += model->azimuthal_field_a_per_m * (m[0] / transverse);
            }
        }
    }
    return true;
}

double cpp_efficiency(const MacrospinModel &model, double mz) noexcept
{
    const double lambda_sq = model.lambda * model.lambda;
    const double denominator =
        (lambda_sq + 1.0) +
        (lambda_sq - 1.0) * mz * model.cpp_polarizer_z;
    return model.cpp_degree * model.polarization * lambda_sq / denominator;
}

void evaluate_cpp(
    const MacrospinModel &model,
    double current,
    double alpha,
    const double *m,
    double *tau) noexcept
{
    const double coefficient =
        kHbar * kGamma /
        (kElementaryCharge * kMu0 * model.saturation_magnetization_a_per_m *
         model.thickness_m);
    const double efficiency = cpp_efficiency(model, m[2]);
    const double prefactor = current * coefficient;
    const double inv_gilbert = 1.0 / (1.0 + alpha * alpha);
    const double damping_like = prefactor *
        (efficiency + alpha * model.cpp_epsilon_prime) * inv_gilbert;
    const double field_like = prefactor *
        (model.cpp_epsilon_prime - alpha * efficiency) * inv_gilbert;
    const double p[3] = {0.0, 0.0, model.cpp_polarizer_z};
    const double cross_mp[3] = {
        m[1] * p[2] - m[2] * p[1],
        m[2] * p[0] - m[0] * p[2],
        m[0] * p[1] - m[1] * p[0],
    };
    const double double_cross[3] = {
        m[1] * cross_mp[2] - m[2] * cross_mp[1],
        m[2] * cross_mp[0] - m[0] * cross_mp[2],
        m[0] * cross_mp[1] - m[1] * cross_mp[0],
    };
    for (std::size_t c = 0u; c < 3u; ++c) {
        tau[c] = damping_like * double_cross[c] + field_like * cross_mp[c];
    }
}

void evaluate_sot(
    const MacrospinModel &model,
    double current,
    double alpha,
    const double *m,
    double *tau) noexcept
{
    const double prefactor =
        kGamma * kHbar * current /
        (2.0 * kMu0 * kElementaryCharge *
         model.saturation_magnetization_a_per_m * model.thickness_m);
    const double omega_dl = prefactor * model.sot_xi_dl;
    const double omega_fl = prefactor * model.sot_xi_fl;
    const double inverse = 1.0 / (1.0 + alpha * alpha);
    const double damping_like = (omega_dl - alpha * omega_fl) * inverse;
    const double field_like = (omega_fl + alpha * omega_dl) * inverse;
    const double sigma[3] = {0.0, 0.0, 1.0};
    const double cross_ms[3] = {
        m[1] * sigma[2] - m[2] * sigma[1],
        m[2] * sigma[0] - m[0] * sigma[2],
        m[0] * sigma[1] - m[1] * sigma[0],
    };
    const double double_cross[3] = {
        m[1] * cross_ms[2] - m[2] * cross_ms[1],
        m[2] * cross_ms[0] - m[0] * cross_ms[2],
        m[0] * cross_ms[1] - m[1] * cross_ms[0],
    };
    for (std::size_t c = 0u; c < 3u; ++c) {
        tau[c] = -damping_like * double_cross[c] + field_like * cross_ms[c];
    }
}

void evaluate_nonconservative_test_torque(
    const MacrospinModel &model,
    double current,
    const double *m,
    double *tau) noexcept
{
    const double transverse = std::hypot(m[0], m[1]);
    const double u = m[2];
    const double ephi[3] = {-m[1] / transverse, m[0] / transverse, 0.0};
    const double etheta[3] = {
        u * m[0] / transverse, u * m[1] / transverse, -transverse};
    const double alpha = model.alpha[0];
    const double inverse = 1.0 / (1.0 + alpha * alpha);
    const double s0 = std::sqrt(1.0 - model.target_mz * model.target_mz);
    const double theta_coefficient = kGamma * inverse *
        (alpha * model.h0_a_per_m * s0 - model.azimuthal_field_a_per_m);
    const double phi_field = kGamma * inverse *
        (model.h0_a_per_m * s0 +
         alpha * model.azimuthal_field_a_per_m);
    const double phi_coefficient = model.target_omega * s0 - phi_field;
    const double scale = current / model.reference_current;
    for (std::size_t c = 0u; c < 3u; ++c) {
        tau[c] = scale *
            (theta_coefficient * etheta[c] + phi_coefficient * ephi[c]);
    }
}

bool evaluate_torque(
    void *user_context,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const double *magnetization_aos,
    double current_density_a_per_m2,
    double *direct_torque_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    auto *model = static_cast<MacrospinModel *>(user_context);
    if (model == nullptr || phase_rad == nullptr ||
        magnetization_aos == nullptr || direct_torque_aos == nullptr ||
        spin_count != model->spin_count ||
        model->alpha.size() != spin_count ||
        !std::isfinite(current_density_a_per_m2)) {
        write_error(error_message, error_capacity, "invalid test torque callback input");
        return false;
    }
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        if (!std::isfinite(phase_rad[phase])) {
            write_error(error_message, error_capacity, "test callback phase is non-finite");
            return false;
        }
        if (phase_rad[phase] != 0.0) model->saw_nonzero_phase = true;
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const std::size_t offset = 3u * (phase * spin_count + spin);
            const double *m = magnetization_aos + offset;
            double *tau = direct_torque_aos + offset;
            if (model->torque_kind == TorqueKind::cpp) {
                evaluate_cpp(*model, current_density_a_per_m2,
                             model->alpha[spin], m, tau);
            } else if (model->torque_kind == TorqueKind::sot) {
                evaluate_sot(*model, current_density_a_per_m2,
                             model->alpha[spin], m, tau);
            } else if (model->torque_kind == TorqueKind::nonconservative_test) {
                evaluate_nonconservative_test_torque(
                    *model, current_density_a_per_m2, m, tau);
            } else {
                tau[0] = tau[1] = tau[2] = 0.0;
            }
            // Static, current-linear and tangent. Both terms vanish on the
            // projection grid of the exact cone. Only the polar term does
            // work against a conservative axial field between those nodes.
            if (spin == model->corrupted_spin &&
                (model->azimuthal_alias != 0.0 || model->polar_alias != 0.0)) {
                const double angle = static_cast<double>(kPhases) * std::atan2(m[1], m[0]);
                const double rate = model->target_omega *
                    (current_density_a_per_m2 / model->reference_current);
                const double az = rate * model->azimuthal_alias * std::sin(angle);
                const double polar = rate * model->polar_alias * (1.0 - std::cos(angle));
                tau[0] += -az * m[1] + polar * m[2] * m[0];
                tau[1] += az * m[0] + polar * m[2] * m[1];
                tau[2] -= polar * (m[0] * m[0] + m[1] * m[1]);
            }
            if (spin == model->corrupted_spin && model->radial_corruption != 0.0) {
                const double magnitude = std::hypot(tau[0], tau[1], tau[2]);
                const double radial = model->radial_corruption * magnitude;
                tau[0] += radial * m[0];
                tau[1] += radial * m[1];
                tau[2] += radial * m[2];
            }
        }
    }
    return true;
}

bool should_cancel(void *user_context) noexcept
{
    const auto *state = static_cast<const CancelState *>(user_context);
    return state != nullptr && state->cancelled;
}

std::vector<double> cone_seed(
    std::size_t phases,
    std::size_t spins,
    double mz,
    double phase_shift = 0.0,
    unsigned int harmonic = 1u)
{
    std::vector<double> seed(phases * spins * 3u, 0.0);
    const double transverse = std::sqrt(std::max(0.0, 1.0 - mz * mz));
    for (std::size_t phase = 0u; phase < phases; ++phase) {
        const double angle = kTwoPi * static_cast<double>(phase) /
            static_cast<double>(phases) + phase_shift;
        for (std::size_t spin = 0u; spin < spins; ++spin) {
            const std::size_t offset = 3u * (phase * spins + spin);
            seed[offset] = transverse * std::cos(harmonic * angle);
            seed[offset + 1u] = transverse * std::sin(harmonic * angle);
            seed[offset + 2u] = mz;
        }
    }
    return seed;
}

std::vector<double> static_seed(std::size_t phases, std::size_t spins)
{
    std::vector<double> seed(phases * spins * 3u, 0.0);
    for (std::size_t phase = 0u; phase < phases; ++phase) {
        for (std::size_t spin = 0u; spin < spins; ++spin) {
            seed[3u * (phase * spins + spin) + 2u] = 1.0;
        }
    }
    return seed;
}

ConservativeOrbitPhysicsFingerprint fingerprint()
{
    ConservativeOrbitPhysicsFingerprint value{};
    for (std::size_t i = 0u; i < value.size(); ++i) {
        value[i] = static_cast<std::uint8_t>(i + 1u);
    }
    return value;
}

AutonomousOrbitProblem make_problem(
    const std::vector<double> &seed,
    std::size_t spins,
    std::size_t harmonics,
    const double *reference,
    const double *action,
    const double *alpha,
    MacrospinModel *model)
{
    model->spin_count = spins;
    model->alpha.assign(alpha, alpha + spins);
    AutonomousOrbitProblem problem{};
    problem.spin_count = spins;
    problem.seed_phase_count = seed.size() / (3u * spins);
    problem.harmonics = harmonics;
    problem.phase_samples = kPhases;
    problem.validation_samples = 2u * kPhases + 1u;
    problem.output_phase_count = kPhases;
    problem.max_iterations = 100u;
    problem.reference_m_aos = reference;
    problem.spin_action_j_s = action;
    problem.alpha_by_spin = alpha;
    problem.gamma0_m_per_a_s = kGamma;
    problem.newton_rtol = 1.0e-10;
    problem.llg_residual_rtol = 1.0e-8;
    problem.power_balance_rtol = 1.0e-6;
    problem.physics_fingerprint = fingerprint();
    problem.field = ConservativeOrbitFieldCallback{model, evaluate_field};
    problem.torque = AutonomousOrbitTorqueCallback{model, evaluate_torque};
    return problem;
}

double cpp_current_for_cone(
    const MacrospinModel &model, double mz, double alpha) noexcept
{
    const double hz = model.h0_a_per_m + model.h1_a_per_m * mz;
    const double coefficient =
        kHbar * kGamma /
        (kElementaryCharge * kMu0 * model.saturation_magnetization_a_per_m *
         model.thickness_m);
    const double efficiency = cpp_efficiency(model, mz);
    return model.cpp_polarizer_z * kGamma * alpha * hz /
        (coefficient * (efficiency + alpha * model.cpp_epsilon_prime));
}

double cpp_frequency_for_current(
    const MacrospinModel &model, double mz, double current, double alpha) noexcept
{
    const double hz = model.h0_a_per_m + model.h1_a_per_m * mz;
    const double coefficient =
        kHbar * kGamma /
        (kElementaryCharge * kMu0 * model.saturation_magnetization_a_per_m *
         model.thickness_m);
    const double efficiency = cpp_efficiency(model, mz);
    const double field_like = current * coefficient *
        (model.cpp_epsilon_prime - alpha * efficiency) /
        (1.0 + alpha * alpha);
    return kGamma * hz / (1.0 + alpha * alpha) -
        model.cpp_polarizer_z * field_like;
}

double sot_current_for_cone(
    const MacrospinModel &model, double mz, double alpha) noexcept
{
    const double hz = model.h0_a_per_m + model.h1_a_per_m * mz;
    const double coefficient =
        kGamma * kHbar /
        (2.0 * kMu0 * kElementaryCharge *
         model.saturation_magnetization_a_per_m * model.thickness_m);
    return -kGamma * alpha * hz /
        (coefficient * (model.sot_xi_dl - alpha * model.sot_xi_fl));
}

double sot_frequency_for_current(
    const MacrospinModel &model, double mz, double current, double alpha) noexcept
{
    const double hz = model.h0_a_per_m + model.h1_a_per_m * mz;
    const double prefactor =
        kGamma * kHbar * current /
        (2.0 * kMu0 * kElementaryCharge *
         model.saturation_magnetization_a_per_m * model.thickness_m);
    const double omega_dl = prefactor * model.sot_xi_dl;
    const double omega_fl = prefactor * model.sot_xi_fl;
    return kGamma * hz / (1.0 + alpha * alpha) -
        (omega_fl + alpha * omega_dl) / (1.0 + alpha * alpha);
}

bool check(bool condition, const char *message)
{
    if (!condition) std::fprintf(stderr, "autonomous_orbit_contract: %s\n", message);
    return condition;
}

bool close_relative(double value, double expected, double tolerance)
{
    return std::isfinite(value) && std::isfinite(expected) &&
        std::abs(value - expected) <= tolerance *
            std::max(std::abs(value), std::abs(expected));
}

bool test_cpp_signed_current_and_field_like()
{
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action[1] = {2.0e-30};
    const double alpha[1] = {0.021};
    for (double polarizer_sign : {1.0, -1.0}) {
        MacrospinModel model{};
        model.cpp_polarizer_z = polarizer_sign;
        model.cpp_epsilon_prime = 0.03;
        model.h0_a_per_m = 85000.0;
        model.h1_a_per_m = 12000.0;
        const double mz = 0.73;
        const double current = cpp_current_for_cone(model, mz, alpha[0]);
        const double expected_omega =
            cpp_frequency_for_current(model, mz, current, alpha[0]);
        // Detune the shape as well as the frequency on one polarity.
        // Adjusting only omega cannot certify that orbit.
        std::vector<double> seed = cone_seed(kPhases, 1u, mz + (polarizer_sign > 0.0 ? 0.02 : 0.0));
        AutonomousOrbitProblem problem = make_problem(
            seed, 1u, 1u, reference, action, alpha, &model);
        AutonomousOrbitResult orbit{};
        char error[512]{};
        const auto status = solve_autonomous_orbit_at_current(
            problem, seed.data(), current, 0.69 * expected_omega,
            &orbit, error, sizeof(error));
        if (!check(status == AutonomousOrbitStatus::success && orbit.certified,
                   "CPP v2 signed-current orbit did not certify")) {
            std::fprintf(stderr, "  solver: %s\n", error);
            return false;
        }
        if (!check(polarizer_sign * current > 0.0,
                   "CPP current sign did not follow polarization orientation") ||
            !check(close_relative(
                       orbit.angular_frequency_rad_s, expected_omega, 2.0e-7),
                   "CPP field-like contribution has the wrong precession-frequency sign") ||
            !check(std::abs(orbit.sampled_m_aos[2] - mz) < 2.0e-7,
                   "the CPP corrector did not solve for the cone angle") ||
            !check(orbit.maximum_relative_tangency_tau <= 1.0e-10 &&
                       orbit.relative_llgs_residual <= 1.0e-8 &&
                       orbit.relative_power_imbalance <= 1.0e-6,
                   "CPP orbit certificate metrics exceed their gates") ||
            !check(!model.saw_nonzero_phase,
                   "autonomous field or torque callback received a time phase")) {
            return false;
        }
    }
    return true;
}

bool test_phase_local_jacobian()
{
    // Coupled spins and a transverse bias excite nonzero Fourier columns.
    // The full residual finite difference remains an independent control.
    MacrospinModel model{};
    model.exchange_pair = true;
    model.h0_a_per_m = 85000.0;
    model.h1_a_per_m = 12000.0;
    model.transverse_field_a_per_m = 1300.0;
    model.cpp_epsilon_prime = 0.03;
    const double reference[6] = {0., 0., 1., 0., 0., 1.};
    const double action[2] = {1.e-30, 3.e-30};
    const double alpha[2] = {0.021, 0.021};
    const double current = cpp_current_for_cone(model, 0.73, alpha[0]);
    const double omega = cpp_frequency_for_current(model, 0.73, current, alpha[0]);
    const auto seed = cone_seed(kPhases, 2u, 0.75);
    auto problem = make_problem(seed, 2u, 5u, reference, action, alpha, &model);
    AutonomousOrbitResult control{};
    AutonomousOrbitResult fast{};
    char error[512]{};
    const auto run = [&](AutonomousOrbitResult &out) {
        model.field_batches = 0u;
        const auto status = solve_autonomous_orbit_at_current(
            problem, seed.data(), current, 0.85 * omega, &out, error, sizeof(error));
        if (status != AutonomousOrbitStatus::success || !out.certified) {
            std::fprintf(stderr, "  phase-local comparison: %s\n", error);
            return false;
        }
        return true;
    };
    if (!run(control)) return false;
    const auto original_calls = model.field_batches;
    problem.field_and_torque_are_phase_local = true;
    if (!run(fast)) return false;
    std::printf("2C K=5 field batches: generic=%zu phase-local=%zu\n",
                original_calls, model.field_batches);
    if (!check(original_calls > 4u * model.field_batches &&
                   close_relative(fast.angular_frequency_rad_s,
                                  control.angular_frequency_rad_s, 1.e-9) &&
                   control.sampled_m_aos.size() == fast.sampled_m_aos.size(),
               "phase-local tangent did not preserve the 2C period and reduce field calls")) {
        return false;
    }
    for (std::size_t i = 0u; i < control.sampled_m_aos.size(); ++i) {
        if (!check(std::abs(fast.sampled_m_aos[i] - control.sampled_m_aos[i]) < 2.e-8,
                   "phase-local and full residual solves gave different LLGS orbits")) {
            return false;
        }
    }
    return true;
}

bool test_weak_resolvable_cpp_frequency_correction()
{
    MacrospinModel model{};
    model.h0_a_per_m = 88000.0;
    model.h1_a_per_m = 9000.0;
    model.cpp_epsilon_prime = 0.01;
    const double theta = 1.0e-11;
    const double transverse = std::sin(theta);
    const double mz = std::cos(theta);
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action[1] = {2.0e-30};
    const double alpha[1] = {0.019};
    const double current = cpp_current_for_cone(model, mz, alpha[0]);
    const double expected_omega =
        cpp_frequency_for_current(model, mz, current, alpha[0]);
    // cos(theta) rounds to exactly one at this scale. Keep the representable
    // transverse component explicitly so the seed is weak but not stationary.
    std::vector<double> seed(kPhases * 3u, 0.0);
    for (std::size_t phase = 0u; phase < kPhases; ++phase) {
        const double angle = kTwoPi * static_cast<double>(phase) /
            static_cast<double>(kPhases);
        const std::size_t offset = 3u * phase;
        seed[offset] = transverse * std::cos(angle);
        seed[offset + 1u] = transverse * std::sin(angle);
        seed[offset + 2u] = mz;
    }
    AutonomousOrbitProblem problem = make_problem(
        seed, 1u, 1u, reference, action, alpha, &model);
    AutonomousOrbitResult orbit{};
    char error[512]{};
    const auto status = solve_autonomous_orbit_at_current(
        problem, seed.data(), current, 0.25 * expected_omega,
        &orbit, error, sizeof(error));
    if (!check(status == AutonomousOrbitStatus::success && orbit.certified,
               "weak but resolvable CPP orbit was not genuinely frequency-corrected")) {
        std::fprintf(stderr, "  solver: %s\n", error);
        return false;
    }
    return check(close_relative(
                     orbit.angular_frequency_rad_s, expected_omega, 2.0e-6),
                 "weak orbit retained its incorrect frequency seed") &&
        check(orbit.projected_residual <= problem.newton_rtol,
              "weak orbit did not meet the movement-scaled projected residual") &&
        check(orbit.relative_llgs_residual <= 1.0e-8,
              "weak orbit did not pass independent full LLGS validation");
}

bool test_sot_signed_current_and_field_like()
{
    MacrospinModel model{};
    model.torque_kind = TorqueKind::sot;
    model.h0_a_per_m = 96000.0;
    model.h1_a_per_m = 4500.0;
    model.sot_xi_dl = -0.075;
    model.sot_xi_fl = 0.028;
    const double mz = 0.68;
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action[1] = {2.0e-30};
    const double alpha[1] = {0.023};
    const double current = sot_current_for_cone(model, mz, alpha[0]);
    const double expected_omega =
        sot_frequency_for_current(model, mz, current, alpha[0]);
    std::vector<double> seed = cone_seed(kPhases, 1u, mz);
    AutonomousOrbitProblem problem = make_problem(
        seed, 1u, 1u, reference, action, alpha, &model);
    AutonomousOrbitResult orbit{};
    char error[512]{};
    const auto status = solve_autonomous_orbit_at_current(
        problem, seed.data(), current, 1.31 * expected_omega,
        &orbit, error, sizeof(error));
    if (!check(status == AutonomousOrbitStatus::success && orbit.certified,
               "signed damping-like/field-like SOT orbit did not certify")) {
        std::fprintf(stderr, "  solver: %s\n", error);
        return false;
    }
    return check(current > 0.0, "test SOT current did not exercise the requested sign") &&
        check(close_relative(
                  orbit.angular_frequency_rad_s, expected_omega, 2.0e-7),
              "SOT field-like Gilbert conversion has the wrong frequency sign") &&
        check(orbit.current_work_power_w > 0.0 &&
                  orbit.gilbert_work_power_w < 0.0,
              "SOT signed work-power signs are incorrect");
}

struct BranchCapture {
    std::size_t expected_spins = 1u;
    std::size_t expected_phases = kPhases;
    std::vector<double> current;
    std::vector<double> mean_mz;
    std::vector<double> arc;
    std::size_t fold_count = 0u;
    std::vector<std::size_t> fold_indices;
};

AutonomousOrbitBranchDecision capture_rotated_branch_point(
    void *user_context,
    const AutonomousOrbitBranchPoint &point,
    const AutonomousOrbitResult &orbit,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    auto *capture = static_cast<BranchCapture *>(user_context);
    if (capture == nullptr || !orbit.certified || orbit.spin_count == 0u ||
        point.point_index != capture->current.size() ||
        orbit.spin_count != capture->expected_spins ||
        orbit.output_phase_count != capture->expected_phases ||
        point.accepted_palc_step != (point.kind == AutonomousOrbitPointKind::palc_corrector
            ? point.point_index - 1u : 0u) ||
        point.attempt_count == 0u || point.retry_count != point.attempt_count - 1u ||
        orbit.sampled_m_aos.size() != orbit.output_phase_count * orbit.spin_count * 3u) {
        write_error(error_message, error_capacity, "2C rotated-anchor callback layout is invalid");
        return AutonomousOrbitBranchDecision::callback_error;
    }
    double mean = 0.0;
    for (std::size_t phase = 0u; phase < orbit.output_phase_count; ++phase) {
        const std::size_t offset = phase * orbit.spin_count * 3u;
        const double mz = orbit.sampled_m_aos[offset + 2u];
        for (std::size_t spin = 1u; spin < orbit.spin_count; ++spin) {
            for (std::size_t c = 0u; c < 3u; ++c) {
                if (std::abs(orbit.sampled_m_aos[offset + c] -
                             orbit.sampled_m_aos[offset + 3u * spin + c]) > 1.e-8) {
                    write_error(error_message, error_capacity, "split spins lost the uniform orbit");
                    return AutonomousOrbitBranchDecision::callback_error;
                }
            }
        }
        mean += mz;
    }
    mean /= static_cast<double>(orbit.output_phase_count);
    capture->current.push_back(orbit.current_density_a_per_m2);
    capture->mean_mz.push_back(mean);
    capture->arc.push_back(point.cumulative_arclength);
    if (point.has_current_fold_bracket) {
        ++capture->fold_count;
        capture->fold_indices.push_back(point.point_index);
    }
    return AutonomousOrbitBranchDecision::continue_branch;
}

struct OrientationCapture {
    BranchCapture branch;
    std::array<double, 2> first_phase0{};
    bool phase0_saved = false;
    bool aligned = true;
};

AutonomousOrbitBranchDecision capture_orientation_point(
    void *user_context,
    const AutonomousOrbitBranchPoint &point,
    const AutonomousOrbitResult &orbit,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    auto *capture = static_cast<OrientationCapture *>(user_context);
    if (capture == nullptr || !orbit.certified || orbit.spin_count != 1u ||
        point.point_index != capture->branch.current.size() ||
        orbit.sampled_m_aos.size() != orbit.output_phase_count * 3u) {
        write_error(error_message, error_capacity, "2C oriented callback has an invalid point");
        return AutonomousOrbitBranchDecision::callback_error;
    }
    if (point.kind == AutonomousOrbitPointKind::first_fixed_current_anchor) {
        capture->first_phase0 = {orbit.sampled_m_aos[0], orbit.sampled_m_aos[1]};
        capture->phase0_saved = true;
    } else if (point.kind == AutonomousOrbitPointKind::second_fixed_current_anchor) {
        if (!capture->phase0_saved) {
            capture->aligned = false;
        } else {
            const double correlation =
                capture->first_phase0[0] * orbit.sampled_m_aos[0] +
                capture->first_phase0[1] * orbit.sampled_m_aos[1];
            capture->aligned = correlation > 0.0;
        }
    }
    return capture_rotated_branch_point(
        &capture->branch, point, orbit, error_message, error_capacity);
}

bool test_cpp_fold_and_rotated_seed_orientation()
{
    MacrospinModel model{};
    model.h0_a_per_m = 100000.0;
    model.h1_a_per_m = -45000.0;
    model.cpp_polarizer_z = 1.0;
    model.cpp_epsilon_prime = 0.0;
    model.lambda = 2.0;
    model.polarization = 0.4;
    const double alpha[1] = {0.02};
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action[1] = {3.0e-30};
    constexpr double mz0 = 0.10;
    constexpr double mz1 = 0.20;
    std::vector<double> first_seed = cone_seed(kPhases, 1u, mz0, 0.0);
    std::vector<double> second_seed = cone_seed(kPhases, 1u, mz1, 2.2);
    AutonomousOrbitProblem problem = make_problem(
        first_seed, 1u, 1u, reference, action, alpha, &model);
    const double current0 = cpp_current_for_cone(model, mz0, alpha[0]);
    const double current1 = cpp_current_for_cone(model, mz1, alpha[0]);
    const double omega0 = cpp_frequency_for_current(
        model, mz0, current0, alpha[0]);
    const double omega1 = cpp_frequency_for_current(
        model, mz1, current1, alpha[0]);

    OrientationCapture capture{};
    AutonomousOrbitBranchCallbacks callbacks{};
    callbacks.user_context = &capture;
    callbacks.on_certified_point = capture_orientation_point;
    AutonomousOrbitBranchPolicy policy{};
    policy.initial_arc_step = 0.04;
    policy.min_arc_step = 0.002;
    policy.max_arc_step = 0.07;
    policy.max_steps = 12u;
    const auto unscaled = continue_autonomous_current_branch(
        problem, first_seed.data(), std::numeric_limits<double>::min(), omega0,
        second_seed.data(), std::numeric_limits<double>::max(), omega1, policy, callbacks);
    if (!check(unscaled.status == AutonomousOrbitBranchStatus::invalid_input &&
                   !unscaled.has_certified_point && capture.branch.current.empty() &&
                   model.field_batches == 0u,
               "unrepresentable current ratio was not rejected before solving the anchors")) {
        return false;
    }
    const AutonomousOrbitBranchResult branch =
        continue_autonomous_current_branch(
            problem, first_seed.data(), current0, omega0,
            second_seed.data(), current1, omega1, policy, callbacks);
    if (!check(branch.status == AutonomousOrbitBranchStatus::completed,
               "CPP current PALC did not complete its exact requested step count")) {
        std::fprintf(stderr, "  branch: %s\n", branch.message.data());
        return false;
    }
    if (!check(branch.accepted_palc_step_count == policy.max_steps &&
                   branch.accepted_point_count == policy.max_steps + 2u,
               "CPP PALC returned early or miscounted accepted points") ||
        !check(capture.branch.current.size() == policy.max_steps + 2u,
               "CPP PALC callback did not receive every accepted point") ||
        !check(capture.aligned,
               "phase-rotated second anchor was not aligned before publication") ||
        !check(capture.branch.fold_count > 0u && !branch.current_fold_brackets.empty(),
               "CPP PALC failed to bracket the analytic current fold")) {
        return false;
    }
    for (std::size_t i = 1u; i < capture.branch.arc.size(); ++i) {
        if (!check(capture.branch.arc[i] > capture.branch.arc[i - 1u],
                   "CPP PALC cumulative arclength did not preserve point orientation")) {
            return false;
        }
    }
    // On the circular invariant subspace with K=1 the PALC coordinates
    // are (sqrt(2*(1-mz)/3), omega/omega_scale, J/J_scale). Intersecting
    // the analytic CPP curve with the first secant plane gives this root.
    if (!check(close_relative(capture.branch.mean_mz[2], 0.260503396326473, 2.e-8),
               "the first corrector left the analytic weighted secant plane")) {
        return false;
    }

    // Split the volume 1:3. Symmetric exchange locks the two angles and
    // vanishes exactly on the uniform orbit. Neither the orbit nor the
    // metric or the signed current may change with the number of copies.
    const double two_reference[6] = {0., 0., 1., 0., 0., 1.};
    const double two_action[2] = {0.25 * action[0], 0.75 * action[0]};
    const double two_alpha[2] = {alpha[0], alpha[0]};
    auto pair = model;
    pair.exchange_pair = true;
    const auto pair0 = cone_seed(kPhases, 2u, mz0);
    const auto pair1 = cone_seed(kPhases, 2u, mz1, 2.2);
    auto split = make_problem(
        pair0, 2u, 1u, two_reference, two_action, two_alpha, &pair);
    split.output_phase_count = 17u;
    split.field_and_torque_are_phase_local = true;
    BranchCapture divided;
    divided.expected_spins = 2u;
    divided.expected_phases = 17u;
    callbacks.user_context = &divided;
    callbacks.on_certified_point = capture_rotated_branch_point;
    const auto split_branch = continue_autonomous_current_branch(
        split, pair0.data(), current0, omega0, pair1.data(), current1, omega1,
        policy, callbacks);
    if (!check(split_branch.status == AutonomousOrbitBranchStatus::completed &&
                   divided.current.size() == capture.branch.current.size() &&
                   divided.fold_indices == capture.branch.fold_indices,
               "a 1:3 split of the spin changed the branch length or fold")) {
        std::fprintf(stderr, "  split: %s\n", split_branch.message.data());
        return false;
    }
    for (std::size_t i = 0u; i < divided.current.size(); ++i) {
        if (!check(std::abs(divided.mean_mz[i] - capture.branch.mean_mz[i]) < 2.e-8 &&
                       close_relative(divided.current[i], capture.branch.current[i], 2.e-8) &&
                       std::abs(divided.arc[i] - capture.branch.arc[i]) < 1.e-10,
                   "PALC depends on the number of equivalent spins or output phases")) {
            return false;
        }
    }
    return true;
}

bool test_low_weight_radial_torque_rejection()
{
    MacrospinModel model{};
    model.corrupted_spin = 0u;
    model.radial_corruption = 0.05;
    model.h0_a_per_m = 90000.0;
    const double reference[6] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    const double action[2] = {1.0e-42, 1.0e-30};
    const double alpha[2] = {0.02, 0.02};
    constexpr double mz = 0.7;
    std::vector<double> seed = cone_seed(kPhases, 2u, mz);
    AutonomousOrbitProblem problem = make_problem(
        seed, 2u, 1u, reference, action, alpha, &model);
    const double current = cpp_current_for_cone(model, mz, alpha[0]);
    const double omega = cpp_frequency_for_current(model, mz, current, alpha[0]);
    AutonomousOrbitResult orbit{};
    char error[512]{};
    const auto status = solve_autonomous_orbit_at_current(
        problem, seed.data(), current, omega, &orbit, error, sizeof(error));
    return check(status == AutonomousOrbitStatus::residual_rejected,
                 "radial torque on a low-weight active spin was not rejected") &&
        check(orbit.maximum_relative_tangency_tau > 1.0e-3,
              "pointwise tangency maximum was diluted by the global action weights");
}

bool test_local_off_grid_llgs_and_conservative_power()
{
    const double reference[6] = {0., 0., 1., 0., 0., 1.};
    const double alpha[2] = {0.02, 0.02};
    const double action[2] = {1.e-54, 1.e-30};
    constexpr double mz = 0.7;
    const auto seed = cone_seed(kPhases, 2u, mz);
    MacrospinModel model{};
    model.cpp_epsilon_prime = 0.0;
    model.reference_current = cpp_current_for_cone(model, mz, alpha[0]);
    model.target_omega = cpp_frequency_for_current(
        model, mz, model.reference_current, alpha[0]);
    auto problem = make_problem(seed, 2u, 1u, reference, action, alpha, &model);
    problem.power_balance_rtol = 1.e-10;
    char error[512]{};
    const auto solve = [&](AutonomousOrbitResult &out) {
        return solve_autonomous_orbit_at_current(
            problem, seed.data(), model.reference_current, model.target_omega,
            &out, error, sizeof(error));
    };
    AutonomousOrbitResult local{};
    model.corrupted_spin = 0u;
    model.azimuthal_alias = 0.1;
    if (!check(solve(local) == AutonomousOrbitStatus::residual_rejected &&
                   local.relative_llgs_residual > 0.09 &&
                   local.maximum_relative_tangency_tau <= 1.e-10 &&
                   local.relative_power_imbalance <= problem.power_balance_rtol,
               "a tiny magnetic volume hid a 10% local velocity defect")) {
        return false;
    }
    AutonomousOrbitResult power{};
    model.corrupted_spin = 1u;
    model.azimuthal_alias = 0.0;
    model.polar_alias = 1.e-9;
    return check(solve(power) == AutonomousOrbitStatus::residual_rejected &&
                     power.relative_llgs_residual <= problem.llg_residual_rtol &&
                     power.maximum_relative_tangency_tau <= 1.e-10 &&
                     power.relative_power_imbalance > 1.e-8,
                 "the independent power gate missed an unbalanced conservative field");
}

bool test_bad_power_and_nonfundamental_period_rejection()
{
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action[1] = {3.0e-30};
    const double alpha[1] = {0.02};

    MacrospinModel bad_power{};
    bad_power.torque_kind = TorqueKind::nonconservative_test;
    bad_power.h0_a_per_m = 100000.0;
    bad_power.target_mz = 0.7;
    const double transverse = std::sqrt(1.0 - bad_power.target_mz * bad_power.target_mz);
    bad_power.azimuthal_field_a_per_m = 0.2 * alpha[0] *
        bad_power.h0_a_per_m * transverse;
    bad_power.target_omega = kGamma * bad_power.h0_a_per_m;
    const auto seed = cone_seed(kPhases, 1u, bad_power.target_mz);
    AutonomousOrbitProblem bad_power_problem = make_problem(
        seed, 1u, 1u, reference, action, alpha, &bad_power);
    AutonomousOrbitResult bad_power_orbit{};
    char error[512]{};
    const auto bad_power_status = solve_autonomous_orbit_at_current(
        bad_power_problem, seed.data(), bad_power.reference_current,
        bad_power.target_omega, &bad_power_orbit, error, sizeof(error));
    if (!check(bad_power_status == AutonomousOrbitStatus::residual_rejected,
               "exact full-LLGS orbit with incorrect nonconservative power balance was accepted")) {
        std::fprintf(stderr, "  power: %s\n", error);
        return false;
    }
    if (!check(bad_power_orbit.relative_llgs_residual <= 1.0e-8 &&
                   bad_power_orbit.relative_power_imbalance > 1.0e-3,
               "power regression did not isolate the independent power-balance gate")) {
        return false;
    }

    MacrospinModel cpp{};
    cpp.cpp_epsilon_prime = 0.0;
    const double mz = 0.7;
    std::vector<double> double_winding = cone_seed(kPhases, 1u, mz, 0.0, 2u);
    AutonomousOrbitProblem fundamental_problem = make_problem(
        double_winding, 1u, 2u, reference, action, alpha, &cpp);
    const double current = cpp_current_for_cone(cpp, mz, alpha[0]);
    const double fundamental_omega =
        cpp_frequency_for_current(cpp, mz, current, alpha[0]);
    AutonomousOrbitResult double_period_orbit{};
    error[0] = '\0';
    const auto period_status = solve_autonomous_orbit_at_current(
        fundamental_problem, double_winding.data(), current,
        0.5 * fundamental_omega, &double_period_orbit, error, sizeof(error));
    return check(period_status == AutonomousOrbitStatus::residual_rejected,
                 "period-doubled representation was accepted as the fundamental orbit") &&
        check(!double_period_orbit.fundamental_period_verified,
              "harmonic gcd did not reject a period-doubled representation");
}

bool test_stationary_zero_torque_and_cancellation()
{
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action[1] = {2.0e-30};
    const double alpha[1] = {0.02};
    MacrospinModel model{};
    auto stationary = static_seed(kPhases, 1u);
    AutonomousOrbitProblem stationary_problem = make_problem(
        stationary, 1u, 1u, reference, action, alpha, &model);
    AutonomousOrbitResult orbit{};
    char error[512]{};
    auto status = solve_autonomous_orbit_at_current(
        stationary_problem, stationary.data(), 1.0e10, 1.0e10,
        &orbit, error, sizeof(error));
    if (!check(status == AutonomousOrbitStatus::invalid_input,
               "stationary seed was allowed to define an autonomous phase gauge")) {
        return false;
    }

    const auto undersampled = cone_seed(kPhases, 1u, 0.7);
    auto insufficient = make_problem(
        undersampled, 1u, 1u, reference, action, alpha, &model);
    insufficient.validation_samples = 2u * insufficient.phase_samples;
    status = solve_autonomous_orbit_at_current(
        insufficient, undersampled.data(), 1.e10, 1.e10, &orbit, error, sizeof(error));
    if (!check(status == AutonomousOrbitStatus::invalid_input,
               "the core accepted fewer than 2M+1 off-grid validation samples")) {
        return false;
    }

    model.torque_kind = TorqueKind::zero;
    auto cone = cone_seed(kPhases, 1u, 0.7);
    AutonomousOrbitProblem zero_torque_problem = make_problem(
        cone, 1u, 1u, reference, action, alpha, &model);
    status = solve_autonomous_orbit_at_current(
        zero_torque_problem, cone.data(), 1.0e10, kGamma * model.h0_a_per_m,
        &orbit, error, sizeof(error));
    if (!check(status != AutonomousOrbitStatus::success,
               "zero-torque damped macrospin was accepted as a limit cycle")) {
        return false;
    }

    CancelState cancel{true};
    zero_torque_problem.interrupt_user_context = &cancel;
    zero_torque_problem.should_interrupt = should_cancel;
    status = solve_autonomous_orbit_at_current(
        zero_torque_problem, cone.data(), 1.0e10,
        kGamma * model.h0_a_per_m, &orbit, error, sizeof(error));
    return check(status == AutonomousOrbitStatus::cancelled,
                 "autonomous solve ignored cancellation before initialization");
}

struct CancelAfterFirstPoint {
    BranchCapture capture;
    bool cancelled = false;
};

bool cancel_requested(void *user_context) noexcept
{
    const auto *state = static_cast<const CancelAfterFirstPoint *>(user_context);
    return state != nullptr && state->cancelled;
}

AutonomousOrbitBranchDecision capture_then_cancel(
    void *user_context,
    const AutonomousOrbitBranchPoint &point,
    const AutonomousOrbitResult &orbit,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    auto *state = static_cast<CancelAfterFirstPoint *>(user_context);
    if (state == nullptr || !orbit.certified ||
        point.point_index != state->capture.current.size()) {
        write_error(error_message, error_capacity, "cancel regression received an invalid point");
        return AutonomousOrbitBranchDecision::callback_error;
    }
    state->capture.current.push_back(orbit.current_density_a_per_m2);
    if (point.point_index == 0u) state->cancelled = true;
    return AutonomousOrbitBranchDecision::continue_branch;
}

bool test_branch_cancellation_after_first_publication()
{
    MacrospinModel model{};
    model.h0_a_per_m = 85000.0;
    model.h1_a_per_m = 10000.0;
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action[1] = {2.0e-30};
    const double alpha[1] = {0.02};
    constexpr double mz0 = 0.55;
    constexpr double mz1 = 0.62;
    const auto seed0 = cone_seed(kPhases, 1u, mz0);
    const auto seed1 = cone_seed(kPhases, 1u, mz1, 1.7);
    AutonomousOrbitProblem problem = make_problem(
        seed0, 1u, 1u, reference, action, alpha, &model);
    const double j0 = cpp_current_for_cone(model, mz0, alpha[0]);
    const double j1 = cpp_current_for_cone(model, mz1, alpha[0]);
    const double w0 = cpp_frequency_for_current(model, mz0, j0, alpha[0]);
    const double w1 = cpp_frequency_for_current(model, mz1, j1, alpha[0]);
    CancelAfterFirstPoint state{};
    AutonomousOrbitBranchCallbacks callbacks{};
    callbacks.user_context = &state;
    callbacks.cancel_requested = cancel_requested;
    callbacks.on_certified_point = capture_then_cancel;
    AutonomousOrbitBranchPolicy policy{};
    policy.initial_arc_step = 0.02;
    policy.min_arc_step = 0.001;
    policy.max_arc_step = 0.03;
    policy.max_steps = 3u;
    const auto branch = continue_autonomous_current_branch(
        problem, seed0.data(), j0, w0, seed1.data(), j1, w1,
        policy, callbacks);
    return check(branch.status == AutonomousOrbitBranchStatus::cancelled,
                 "PALC callback cancellation was not reported") &&
        check(branch.accepted_point_count == 1u && state.capture.current.size() == 1u,
              "PALC published the second anchor after cancellation");
}

} // namespace

int main()
{
    bool ok = true;
    ok = test_cpp_signed_current_and_field_like() && ok;
    ok = test_weak_resolvable_cpp_frequency_correction() && ok;
    ok = test_sot_signed_current_and_field_like() && ok;
    ok = test_phase_local_jacobian() && ok;
    ok = test_cpp_fold_and_rotated_seed_orientation() && ok;
    ok = test_low_weight_radial_torque_rejection() && ok;
    ok = test_local_off_grid_llgs_and_conservative_power() && ok;
    ok = test_bad_power_and_nonfundamental_period_rejection() && ok;
    ok = test_stationary_zero_torque_and_cancellation() && ok;
    ok = test_branch_cancellation_after_first_publication() && ok;
    if (!ok) return 1;
    std::puts("PASS: fem_autonomous_llgs_orbit_and_continuation");
    return 0;
}
