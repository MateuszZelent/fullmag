#include "cpu/frequency_domain/nonlinear/floquet_hill.hpp"

#ifndef FULLMAG_FEM_WITH_SLEPC
#define FULLMAG_FEM_WITH_SLEPC 0
#endif

#if FULLMAG_FEM_WITH_SLEPC
#include <slepceps.h>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <exception>
#include <cstdio>
#include <cstring>
#include <limits>
#include <vector>

namespace {

constexpr double kTwoPi = 6.283185307179586476925286766559;
constexpr double kGamma0 = 2.211e5;
constexpr std::size_t kPhaseCount = 24u;

struct StaticField {
    std::array<double, 3> h_a_per_m{};
    double transverse_exchange_a_per_m = 0.0;
    double phase_dependent_field = 0.0;
    bool omit_transverse = false;
    double phase_lock_a_per_m = 0.0;
};

bool evaluate_static_field(
    void *user_context,
    double,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const double *magnetization_aos,
    double *effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    const auto *field = static_cast<const StaticField *>(user_context);
    if (field == nullptr || effective_field_aos == nullptr) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity, "test field received null input");
        }
        return false;
    }
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const std::size_t offset = 3u * (phase * spin_count + spin);
            if (field->omit_transverse) {
                effective_field_aos[offset + 2u] = field->h_a_per_m[2];
                continue;
            }
            std::copy(field->h_a_per_m.begin(), field->h_a_per_m.end(),
                      effective_field_aos + offset);
            for (std::size_t component = 0u; component < 2u; ++component) {
                effective_field_aos[offset + component] -= field->transverse_exchange_a_per_m *
                    magnetization_aos[offset + component];
            }
            if (field->phase_lock_a_per_m != 0.0) {
                effective_field_aos[offset + 2u] += field->phase_lock_a_per_m *
                    (magnetization_aos[offset] * std::sin(phase_rad[phase]) -
                     magnetization_aos[offset + 1u] * std::cos(phase_rad[phase]));
            }
            if (field->phase_dependent_field != 0.0) {
                const double a = field->phase_dependent_field;
                effective_field_aos[offset] += a * (std::cos(phase_rad[phase]) -
                                                     magnetization_aos[offset]);
                effective_field_aos[offset + 1u] += a * (std::sin(phase_rad[phase]) -
                                                        magnetization_aos[offset + 1u]);
            }
        }
    }
    return true;
}

struct FixedQExchange {
    double carrier_k0_rad_per_m = 0.0;
    double stiffness_a_m = 0.0;
    std::size_t calls = 0u;
};

bool evaluate_fixed_q_exchange(
    void *user_context,
    double modulation_q_rad_per_m,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const std::complex<double> *magnetization_aos,
    std::complex<double> *effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    const auto fail = [&](const char *message) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity, "%s", message);
        }
        return false;
    };
    auto *exchange = static_cast<FixedQExchange *>(user_context);
    if (exchange == nullptr || phase_rad == nullptr || magnetization_aos == nullptr ||
        effective_field_aos == nullptr || spin_count != 1u || phase_count < 3u ||
        phase_count % 2u == 0u || !std::isfinite(modulation_q_rad_per_m)) {
        return fail("fixed-Q test exchange received an invalid batch");
    }
    ++exchange->calls;
    try {
        std::fill_n(effective_field_aos, phase_count * spin_count * 3u,
                    std::complex<double>{});
        const int half = static_cast<int>(phase_count / 2u);
        const double inverse_count = 1.0 / static_cast<double>(phase_count);
        for (int harmonic = -half; harmonic <= half; ++harmonic) {
            std::array<std::complex<double>, 3> coefficient{};
            for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                const auto twiddle = std::exp(std::complex<double>(
                    0.0, -static_cast<double>(harmonic) * phase_rad[phase]));
                for (std::size_t component = 0u; component < 3u; ++component) {
                    coefficient[component] += inverse_count * twiddle *
                        magnetization_aos[3u * phase + component];
                }
            }
            const double kappa = modulation_q_rad_per_m +
                static_cast<double>(harmonic) * exchange->carrier_k0_rad_per_m;
            const double multiplier = -exchange->stiffness_a_m * kappa * kappa;
            for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                const auto reconstruction = std::exp(std::complex<double>(
                    0.0, static_cast<double>(harmonic) * phase_rad[phase]));
                for (std::size_t component = 0u; component < 3u; ++component) {
                    effective_field_aos[3u * phase + component] +=
                        multiplier * coefficient[component] * reconstruction;
                }
            }
        }
        return true;
    } catch (const std::exception &) {
        return fail("fixed-Q test exchange allocation failed");
    } catch (...) {
        return fail("fixed-Q test exchange failed");
    }
}

std::vector<double> circular_orbit(double cone_angle_rad)
{
    std::vector<double> orbit(3u * kPhaseCount);
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        const double theta = kTwoPi * static_cast<double>(phase) /
            static_cast<double>(kPhaseCount);
        orbit[3u * phase] = std::sin(cone_angle_rad) * std::cos(theta);
        orbit[3u * phase + 1u] = std::sin(cone_angle_rad) * std::sin(theta);
        orbit[3u * phase + 2u] = std::cos(cone_angle_rad);
    }
    return orbit;
}

bool check(bool condition, const char *reason)
{
    if (!condition) {
        std::fprintf(stderr, "floquet_hill_contract: %s\n", reason);
    }
    return condition;
}

void report_diagnostics(
    const char *case_name,
    fullmag::fem::nonlinear::FloquetHillStatus status,
    const fullmag::fem::nonlinear::FloquetHillResult &result,
    const char *error)
{
    std::fprintf(stderr,
        "floquet_hill_contract: %s diagnostics: status=%d error=\"%s\" "
        "gilbert=%.6e hill=%.6e refinement=%.6e replica=%.6e edge=%.6e "
        "goldstone=%.6e phases=%zu K=%zu K+1=%zu exponents=%zu\n",
        case_name, static_cast<int>(status), error == nullptr ? "" : error,
        result.relative_gilbert_residual, result.maximum_hill_relative_residual,
        result.spectrum_refinement_relative_error, result.replica_shift_relative_error,
        result.maximum_outer_harmonic_fraction, result.goldstone_multiplier_distance,
        result.operator_phase_count, result.hill_harmonics,
        result.refinement_hill_harmonics, result.exponent_count);
}

bool degenerate_eigenspace_matching_is_basis_invariant()
{
    using fullmag::fem::nonlinear::detail::floquet_hill_subspace_mismatch;
    const double inverse_sqrt_two = 1.0 / std::sqrt(2.0);
    const std::vector<std::vector<std::complex<double>>> coarse{
        {{1.0, 0.0}, {0.0, 0.0}, {0.0, 0.0}},
        {{0.0, 0.0}, {1.0, 0.0}, {0.0, 0.0}},
    };
    const std::vector<std::vector<std::complex<double>>> rotated{
        {{inverse_sqrt_two, 0.0}, {inverse_sqrt_two, 0.0}, {0.0, 0.0}},
        {{-inverse_sqrt_two, 0.0}, {inverse_sqrt_two, 0.0}, {0.0, 0.0}},
    };
    const double mismatch = floquet_hill_subspace_mismatch(coarse, rotated);
    // Any individual-vector matching reports at least 1 - 1/sqrt(2), despite
    // these two bases spanning exactly the same double-degenerate eigenspace.
    const double worst_individual_mismatch = 1.0 - inverse_sqrt_two;
    const std::vector<std::vector<std::complex<double>>> different{
        {{1.0, 0.0}, {0.0, 0.0}, {0.0, 0.0}},
        {{0.0, 0.0}, {0.0, 0.0}, {1.0, 0.0}},
    };
    // These are two post-truncation columns that collapsed onto one replica.
    const std::vector<std::vector<std::complex<double>>> truncated_duplicate{
        coarse.front(), coarse.front(),
    };
    const std::vector<std::vector<std::complex<double>>> nonfinite{
        {{std::numeric_limits<double>::quiet_NaN(), 0.0}, {0.0, 0.0}},
        {{0.0, 0.0}, {1.0, 0.0}},
    };
    const double distinct_mismatch = floquet_hill_subspace_mismatch(coarse, different);
    const double rotated_distinct_mismatch = floquet_hill_subspace_mismatch(rotated, different);
    bool passed = true;
    passed &= check(worst_individual_mismatch > 0.2,
                    "rotated degenerate eigenvectors must defeat pairwise vector overlap");
    passed &= check(mismatch < 1.0e-12,
                    "K/K+1 validation must accept a rotated basis of the same eigenspace");
    passed &= check(distinct_mismatch > 0.49 &&
                    std::abs(distinct_mismatch - rotated_distinct_mismatch) < 1.0e-12,
                    "subspace mismatch must reject distinct spaces independent of basis rotation");
    passed &= check(floquet_hill_subspace_mismatch(coarse, {coarse.front()}) == 1.0,
                    "subspace comparison must reject a lost degenerate mode");
    passed &= check(floquet_hill_subspace_mismatch(
                        truncated_duplicate, truncated_duplicate) == 1.0,
                    "same-rank loss after harmonic truncation must not certify a replica");
    passed &= check(floquet_hill_subspace_mismatch(nonfinite, nonfinite) == 1.0,
                    "non-finite basis norms must reject instead of producing NaN mismatch");
    return passed;
}

bool reject_local_orbit_error_before_linearization()
{
    using namespace fullmag::fem::nonlinear;
    constexpr double field = 2000.0;
    constexpr double tolerance = 1.e-8;
    const auto single = circular_orbit(0.7);
    std::array<double, kPhaseCount> phases{};
    std::vector<double> pair(6u * kPhaseCount);
    for (std::size_t p = 0u; p < kPhaseCount; ++p) {
        phases[p] = kTwoPi * static_cast<double>(p) / static_cast<double>(kPhaseCount);
        std::copy_n(single.data() + 3u * p, 3u, pair.data() + 6u * p);
        std::copy_n(single.data() + 3u * p, 3u, pair.data() + 6u * p + 3u);
    }
    const double damping[] = {0.0, 0.0};
    std::size_t calls = 0u;
    FloquetHillProblem problem{};
    problem.spin_count = 2u;
    problem.phase_count = kPhaseCount;
    problem.hill_harmonics = 2u;
    problem.num_exponents = 4u;
    problem.phase_rad = phases.data();
    problem.orbit_m_aos = pair.data();
    problem.alpha_by_spin = damping;
    problem.gamma0_m_per_a_s = kGamma0;
    problem.angular_frequency_rad_s = kGamma0 * field;
    problem.orbit_kind = FloquetHillOrbitKind::conservative_2a;
    problem.orbit_residual_rtol = tolerance;
    problem.field.user_context = &calls;
    problem.field.evaluate_batch = [](
        void *ctx, double, std::size_t count, std::size_t spins, const double *,
        const double *, double *h, char *, std::size_t) noexcept {
        if (spins != 2u) return false;
        ++*static_cast<std::size_t *>(ctx);
        std::fill_n(h, 6u * count, 0.0);
        // Detune only the second spin. The global ratio is 1.25/sqrt(2)
        // times the tolerance; the local ratio is 1.25 times the tolerance.
        for (std::size_t p = 0u; p < count; ++p) {
            h[6u * p + 2u] = field;
            h[6u * p + 5u] = field * (1.0 + 1.25 * tolerance);
        }
        return true;
    };
    FloquetHillResult result{};
    std::array<char, 512> error{};
    const auto status = solve_floquet_hill(problem, &result, error.data(), error.size());
    return check(status == FloquetHillStatus::residual_rejected &&
                     !result.certified && calls == 1u,
                 "Hill linearized an orbit with a local LLG violation");
}

bool autonomous_orbit_has_explicit_goldstone_mode()
{
    using namespace fullmag::fem::nonlinear;
    constexpr double field_z_a_per_m = 2000.0;
    constexpr std::array<double, 3> cone_angles{
        0.37, kTwoPi / 6.0, 53.0 * kTwoPi / 360.0};
    const double omega_rad_s = kGamma0 * field_z_a_per_m;
    std::array<double, kPhaseCount> phases{};
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        phases[phase] = kTwoPi * static_cast<double>(phase) /
            static_cast<double>(kPhaseCount);
    }
    const double alpha[1]{0.0};
    const double zero_drive[3]{0.0, 0.0, 0.0};
    StaticField field{{0.0, 0.0, field_z_a_per_m}};
    bool passed = true;
    for (std::size_t angle_index = 0u; angle_index < cone_angles.size(); ++angle_index) {
        const double cone_angle_rad = cone_angles[angle_index];
        const auto orbit = circular_orbit(cone_angle_rad);
        FloquetHillProblem problem{};
        problem.spin_count = 1u;
        problem.phase_count = kPhaseCount;
        problem.hill_harmonics = 2u;
        problem.num_exponents = 2u;
        problem.phase_rad = phases.data();
        problem.orbit_m_aos = orbit.data();
        problem.alpha_by_spin = alpha;
        problem.gamma0_m_per_a_s = kGamma0;
        problem.angular_frequency_rad_s = omega_rad_s;
        problem.orbit_kind = FloquetHillOrbitKind::conservative_2a;
        std::copy_n(zero_drive, 3u, problem.drive_cos_a_per_m_xyz.data());
        std::copy_n(zero_drive, 3u, problem.drive_sin_a_per_m_xyz.data());
        problem.field = {&field, evaluate_static_field};

        FloquetHillResult result{};
        std::array<char, 512> error{};
        const auto status = solve_floquet_hill(problem, &result, error.data(), error.size());
        passed &= check(status == FloquetHillStatus::success, error.data());
        passed &= check(result.certified, "autonomous HBM result must be certified");
        passed &= check(result.orbit_residual_valid,
                        "autonomous orbit must pass the independent full Gilbert residual");
        passed &= check(result.hill_residual_valid,
                        "autonomous HBM eigenpairs must pass their Hill residual");
        passed &= check(result.replica_convergence_valid,
                        "autonomous HBM spectrum must pass the K-to-K+1 replica/convergence check");
        passed &= check(result.goldstone_checked && result.goldstone_valid,
                        "2A must certify the autonomous unit multiplier");
        passed &= check(result.goldstone_multiplier_distance < problem.goldstone_multiplier_tol,
                        "the autonomous Goldstone multiplier must be close to one");
        if (angle_index == 2u) {
            passed &= check(result.multipliers.size() == 2u,
                            "the 53-degree Larmor orbit must publish both leading multipliers");
            for (const auto multiplier : result.multipliers) {
                passed &= check(std::abs(multiplier - std::complex<double>{1.0, 0.0}) <=
                                    problem.goldstone_multiplier_tol,
                                "both 53-degree Larmor multipliers must satisfy the Goldstone tolerance");
            }
        }
        if (!passed) {
            char case_name[96]{};
            std::snprintf(case_name, sizeof(case_name),
                          "autonomous 2A cone %.1f deg", cone_angle_rad * 360.0 / kTwoPi);
            report_diagnostics(case_name, status, result, error.data());
        }
    }
    return passed;
}

// Independent Cartesian helpers for the Larmor connection test. The
// solver's local vector types and frame implementation are private.
using Vec3 = std::array<double, 3>;

double dot(const Vec3 &a, const Vec3 &b) noexcept
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

Vec3 shifted(const Vec3 &m, double step, const Vec3 &direction) noexcept
{
    return {m[0] + step * direction[0], m[1] + step * direction[1],
            m[2] + step * direction[2]};
}

Vec3 scaled_difference(const Vec3 &a, const Vec3 &b, double scale) noexcept
{
    return {scale * (a[0] - b[0]), scale * (a[1] - b[1]), scale * (a[2] - b[2])};
}

Vec3 larmor_magnetization(double cone_angle_rad, double phase_rad)
{
    const double sine = std::sin(cone_angle_rad);
    return {sine * std::cos(phase_rad), sine * std::sin(phase_rad),
            std::cos(cone_angle_rad)};
}

void larmor_tangent_frame(
    double cone_angle_rad,
    double phase_rad,
    Vec3 &e_theta,
    Vec3 &e_phi)
{
    const double sine = std::sin(cone_angle_rad);
    const double cosine = std::cos(cone_angle_rad);
    e_theta = {cosine * std::cos(phase_rad), cosine * std::sin(phase_rad), -sine};
    e_phi = {-std::sin(phase_rad), std::cos(phase_rad), 0.0};
}

Vec3 larmor_rhs(const Vec3 &m, double omega) noexcept
{
    // For a positive axial field, -gamma0 m cross H = omega (-my, mx, 0).
    return {-omega * m[1], omega * m[0], 0.0};
}

double larmor_phase_vector_relative_residual(
    double cone_angle_rad,
    bool subtract_connection)
{
    constexpr std::size_t sample_count = 32u;
    constexpr double phase_step = 1.0e-4;
    constexpr double difference_step = 1.0e-6;
    constexpr double field_z_a_per_m = 2000.0;
    const double omega = kGamma0 * field_z_a_per_m;
    double maximum_relative_residual = 0.0;
    for (std::size_t sample = 0u; sample < sample_count; ++sample) {
        const double phase = kTwoPi * static_cast<double>(sample) /
            static_cast<double>(sample_count);
        const Vec3 m = larmor_magnetization(cone_angle_rad, phase);
        const Vec3 rhs = larmor_rhs(m, omega);
        Vec3 e1{};
        Vec3 e2{};
        Vec3 e1_minus{};
        Vec3 e2_minus{};
        Vec3 e1_plus{};
        Vec3 e2_plus{};
        larmor_tangent_frame(cone_angle_rad, phase, e1, e2);
        larmor_tangent_frame(cone_angle_rad, phase - phase_step, e1_minus, e2_minus);
        larmor_tangent_frame(cone_angle_rad, phase + phase_step, e1_plus, e2_plus);
        const Vec3 de1_dt = scaled_difference(e1_plus, e1_minus, omega / (2.0 * phase_step));
        const Vec3 de2_dt = scaled_difference(e2_plus, e2_minus, omega / (2.0 * phase_step));
        const double connection[2][2]{
            {dot(e1, de1_dt), dot(e1, de2_dt)},
            {dot(e2, de1_dt), dot(e2, de2_dt)},
        };
        const Vec3 basis[2]{e1, e2};
        double generator[2][2]{};
        for (std::size_t column = 0u; column < 2u; ++column) {
            const Vec3 plus = larmor_rhs(shifted(m, difference_step, basis[column]), omega);
            const Vec3 minus = larmor_rhs(shifted(m, -difference_step, basis[column]), omega);
            const Vec3 derivative = scaled_difference(plus, minus, 1.0 / (2.0 * difference_step));
            generator[0][column] = dot(e1, derivative);
            generator[1][column] = dot(e2, derivative);
        }
        const auto phase_vector = [&](double theta) {
            const Vec3 state = larmor_magnetization(cone_angle_rad, theta);
            const Vec3 state_rhs = larmor_rhs(state, omega);
            Vec3 first{};
            Vec3 second{};
            larmor_tangent_frame(cone_angle_rad, theta, first, second);
            return std::array<double, 2>{dot(first, state_rhs), dot(second, state_rhs)};
        };
        const auto phase_minus = phase_vector(phase - phase_step);
        const auto phase_plus = phase_vector(phase + phase_step);
        const std::array<double, 2> phase_mode{
            dot(e1, rhs), dot(e2, rhs)};
        const std::array<double, 2> phase_derivative{
            omega * (phase_plus[0] - phase_minus[0]) / (2.0 * phase_step),
            omega * (phase_plus[1] - phase_minus[1]) / (2.0 * phase_step),
        };
        const double connection_sign = subtract_connection ? -1.0 : 1.0;
        double residual_squared = 0.0;
        for (std::size_t row = 0u; row < 2u; ++row) {
            double predicted_derivative = 0.0;
            for (std::size_t column = 0u; column < 2u; ++column) {
                predicted_derivative +=
                    (generator[row][column] + connection_sign * connection[row][column]) *
                    phase_mode[column];
            }
            const double residual = phase_derivative[row] - predicted_derivative;
            residual_squared += residual * residual;
        }
        const double phase_mode_norm = std::hypot(phase_mode[0], phase_mode[1]);
        const double scale = omega * phase_mode_norm;
        if (!(scale > 0.0) || !std::isfinite(scale)) {
            return std::numeric_limits<double>::infinity();
        }
        if (!std::isfinite(residual_squared)) {
            return std::numeric_limits<double>::infinity();
        }
        maximum_relative_residual = std::max(
            maximum_relative_residual, std::sqrt(residual_squared) / scale);
    }
    return maximum_relative_residual;
}

bool larmor_phase_vector_requires_connection_subtraction()
{
    constexpr double cone_angles[]{kTwoPi / 6.0, 53.0 * kTwoPi / 360.0};
    bool passed = true;
    for (const double cone_angle_rad : cone_angles) {
        const double correct_residual =
            larmor_phase_vector_relative_residual(cone_angle_rad, true);
        const double inverted_residual =
            larmor_phase_vector_relative_residual(cone_angle_rad, false);
        passed &= check(correct_residual < 1.0e-8,
                        "the independently assembled subtracted connection must preserve the phase vector");
        std::fprintf(stdout, "floquet_hill_contract: phase vector %.1f deg minus=%.4e plus=%.4e\n",
                     360.0 * cone_angle_rad / kTwoPi, correct_residual, inverted_residual);
        passed &= check(std::isfinite(inverted_residual) && inverted_residual > 0.9,
                        "an inverted connection must fail the sampled phase-vector residual");
    }
    return passed;
}

bool phase_band_endpoints_and_autonomous_shear()
{
    using namespace fullmag::fem::nonlinear;
    constexpr double bias = 2000.0;
    const double alpha[1]{0.0};
    // At the equator H=(0,0,bias)-A*m_perp has the same torque as
    // (bias + A*m_z) z. A change of latitude shears the phase, so the
    // monodromy is a Jordan block, with just one independent eigenline.
    StaticField field{{0.0, 0.0, bias}, 1000.0};
    bool passed = true;
    // At the largest truncation a change of time origin changes the
    // floating-point perturbation of the defective eigenvalue, not its phase.
    struct SampleGrid {
        std::size_t n;
        double origin;
    };
    for (const auto [n, origin] : {SampleGrid{3u, 0.37}, SampleGrid{24u, 0.37},
                                   SampleGrid{128u, 0.37}, SampleGrid{128u, 0.0},
                                   SampleGrid{128u, 1.24}}) {
        std::vector<double> phases(n);
        std::vector<double> orbit(3u * n);
        for (std::size_t j = 0u; j < n; ++j) {
            phases[j] = origin + kTwoPi * static_cast<double>(j) / static_cast<double>(n);
            orbit[3u * j] = std::cos(phases[j]);
            orbit[3u * j + 1u] = std::sin(phases[j]);
        }
        FloquetHillProblem problem{};
        problem.spin_count = 1u;
        problem.phase_count = n;
        problem.hill_harmonics = n == 128u ? 31u : 1u;
        problem.num_exponents = 1u;
        problem.goldstone_multiplier_tol = 1.0e-11;
        problem.phase_rad = phases.data();
        problem.orbit_m_aos = orbit.data();
        problem.alpha_by_spin = alpha;
        problem.gamma0_m_per_a_s = kGamma0;
        problem.angular_frequency_rad_s = kGamma0 * bias;
        problem.orbit_kind = FloquetHillOrbitKind::conservative_2a;
        problem.field = {&field, evaluate_static_field};
        FloquetHillResult result{};
        std::array<char, 512> error{};
        const auto status = solve_floquet_hill(problem, &result, error.data(), error.size());
        const bool ok = check(status == FloquetHillStatus::success, error.data()) &&
            check(result.certified && result.goldstone_valid &&
                  result.goldstone_multiplier_distance < 1e-11 &&
                  result.multipliers.size() == 1u && std::abs(result.multipliers[0] - 1.0) < 1e-11,
                  "autonomous shear must retain its neutral phase direction") &&
            check(result.operator_phase_count == (n == 3u ? 9u : n + 1u),
                  "the refined operator must use an odd, dealiased grid");
        if (!ok) {
            char case_name[96]{};
            std::snprintf(case_name, sizeof(case_name),
                          "equatorial shear n=%zu origin=%.17g", n, origin);
            report_diagnostics(case_name, status, result, error.data());
        }
        passed &= ok;
        if (n == 24u) {
            // Zero on the orbit but explicitly phase dependent. Its Jacobian
            // has no neutral phase direction and must not be "repaired".
            field.phase_dependent_field = 80.0;
            const auto invalid = solve_floquet_hill(problem, &result, error.data(), error.size());
            passed &= check(invalid != FloquetHillStatus::success && !result.certified,
                            "phase-dependent perturbation cannot acquire a Goldstone mode");
            field.phase_dependent_field = 0.0;
        }
        if (n == 24u || (n == 128u && origin == 0.0)) {
            // H_z = bias + a sin(theta - phi) preserves the saved orbit.
            // Its latitude multiplier is exactly one, but an azimuthal
            // perturbation decays by exp(-2*pi*a/bias) per revolution.
            StaticField locked{{0.0, 0.0, bias}};
            // At K=31 and 32 the Frobenius-scaled residual for a=0.004
            // falls below 1e-8, yet the phase multiplier misses 1 by 1.26e-5.
            locked.phase_lock_a_per_m = n == 128u ? 0.004 : 80.0;
            problem.goldstone_multiplier_tol = 1.0e-6;
            problem.field = {&locked, evaluate_static_field};
            const auto wrong_line = solve_floquet_hill(
                problem, &result, error.data(), error.size());
            passed &= check(wrong_line == FloquetHillStatus::residual_rejected &&
                            result.orbit_residual_valid && !result.certified &&
                            !result.goldstone_valid && result.multipliers.empty(),
                            "a neutral latitude cannot certify a decaying phase perturbation");
        }
    }
    return passed;
}

bool static_orbit_respects_forcing_and_never_fakes_an_autonomous_phase()
{
    using namespace fullmag::fem::nonlinear;
    constexpr double alpha = 0.1;
    constexpr double omega = 1.0e9;
    const auto orbit = circular_orbit(0.0);
    std::array<double, kPhaseCount> phases{};
    for (std::size_t i = 0; i < phases.size(); ++i) {
        phases[i] = kTwoPi * static_cast<double>(i) / phases.size();
    }
    StaticField field{{0.0, 0.0, 1000.0}};
    FloquetHillProblem problem{};
    problem.spin_count = 1u;
    problem.phase_count = phases.size();
    problem.hill_harmonics = 2u;
    problem.num_exponents = 2u;
    problem.phase_rad = phases.data();
    problem.orbit_m_aos = orbit.data();
    problem.alpha_by_spin = &alpha;
    problem.gamma0_m_per_a_s = kGamma0;
    problem.angular_frequency_rad_s = omega;
    problem.orbit_kind = FloquetHillOrbitKind::driven_2b;
    problem.drive_cos_a_per_m_xyz = {0.0, 0.0, 1.0};
    problem.field = {&field, evaluate_static_field};
    std::array<char, 512> error{};
    FloquetHillResult result{};
    const auto status = solve_floquet_hill(problem, &result, error.data(), error.size());
    bool passed = check(status == FloquetHillStatus::success, error.data());
    passed &= check(result.certified && result.relative_gilbert_residual == 0.0 &&
                    !result.goldstone_checked,
                    "longitudinal 2B must preserve a constant orbit and its zero derivative");
    const double growth = -alpha * kGamma0 * field.h_a_per_m[2] / (1.0 + alpha * alpha);
    for (const auto mu : result.exponents_s_inv) {
        passed &= check(std::abs(mu.real() - growth) < 1.0e-8 * std::abs(growth),
                        "longitudinal 2B must recover the exact mean decay rate");
    }
    field.omit_transverse = true;
    passed &= check(solve_floquet_hill(problem, &result, error.data(), error.size()) ==
                    FloquetHillStatus::callback_failed && !result.certified,
                    "an incomplete effective field cannot certify a stationary orbit");
    field.omit_transverse = false;
    problem.drive_cos_a_per_m_xyz[0] = 1.0e-15;
    passed &= check(solve_floquet_hill(problem, &result, error.data(), error.size()) ==
                    FloquetHillStatus::residual_rejected,
                    "a static orbit cannot pass a nonzero transverse drive");
    constexpr double zero = 0.0;
    problem.alpha_by_spin = &zero;
    problem.drive_cos_a_per_m_xyz = {};
    problem.orbit_kind = FloquetHillOrbitKind::conservative_2a;
    field.h_a_per_m = {};
    passed &= check(solve_floquet_hill(problem, &result, error.data(), error.size()) ==
                    FloquetHillStatus::residual_rejected,
                    "an equilibrium has no autonomous phase tangent, even with zero eigenvalues");
    return passed;
}

bool fixed_q_tw_operator_keeps_raw_modes_and_checks_goldstone_only_at_gamma()
{
    using namespace fullmag::fem::nonlinear;
    constexpr std::size_t phase_count = 9u;
    constexpr double gamma = 1.0;
    constexpr double omega = 10.0;
    constexpr double carrier_k0 = 0.2;
    constexpr double stiffness = 1.0;
    constexpr double nonzero_q = 3.0;
    std::array<double, phase_count> phases{};
    std::vector<double> orbit(3u * phase_count);
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        phases[phase] = kTwoPi * static_cast<double>(phase) /
            static_cast<double>(phase_count);
        // Equatorial exchange cone. The carrier exchange is parallel to m,
        // and the bias alone sets the angular frequency.
        orbit[3u * phase] = std::cos(phases[phase]);
        orbit[3u * phase + 1u] = std::sin(phases[phase]);
    }
    const double alpha[1]{0.0};
    StaticField base_field{{0.0, 0.0, omega / gamma}, stiffness * carrier_k0 * carrier_k0};
    FixedQExchange exchange{carrier_k0, stiffness};

    const auto solve_at_q = [&](double q, FloquetHillResult &result,
                                std::array<char, 512> &error) {
        FloquetHillProblem problem{};
        problem.spin_count = 1u;
        problem.phase_count = phase_count;
        problem.hill_harmonics = 1u;
        problem.num_exponents = 2u;
        problem.phase_rad = phases.data();
        problem.orbit_m_aos = orbit.data();
        problem.alpha_by_spin = alpha;
        problem.gamma0_m_per_a_s = gamma;
        problem.angular_frequency_rad_s = omega;
        problem.orbit_kind = FloquetHillOrbitKind::conservative_2a;
        problem.field = {&base_field, evaluate_static_field};
        problem.fixed_q_bloch = true;
        problem.modulation_q_rad_per_m = q;
        problem.bloch_field = {&exchange, evaluate_fixed_q_exchange};
        return solve_floquet_hill(problem, &result, error.data(), error.size());
    };

    FloquetHillResult gamma_result{};
    std::array<char, 512> gamma_error{};
    const auto gamma_status = solve_at_q(0.0, gamma_result, gamma_error);
    FloquetHillResult finite_q_result{};
    std::array<char, 512> finite_q_error{};
    const auto finite_q_status = solve_at_q(nonzero_q, finite_q_result, finite_q_error);
    bool passed = true;
    passed &= check(gamma_status == FloquetHillStatus::success, gamma_error.data());
    passed &= check(finite_q_status == FloquetHillStatus::success,
                    finite_q_error.data());
    passed &= check(gamma_result.replica_shift_relative_error == -1.0 &&
                    !gamma_result.replica_shift_valid,
                    "fixed-Q TW spectra must mark same-Q replica-shift certification inapplicable");
    passed &= check(gamma_result.goldstone_checked && gamma_result.goldstone_valid,
                    "fixed-Q 2A at Gamma must retain the autonomous Goldstone check");
    // For this equatorial orbit the h=0 block at Gamma is a shear. Its
    // two zero eigenvalues share one eigenvector. The next independent
    // line comes from h=+/-1 and has |Im(mu)| = omega before folding.
    const auto gamma_has_line = [&](double frequency) {
        return std::any_of(gamma_result.exponents_s_inv.begin(), gamma_result.exponents_s_inv.end(),
            [frequency](std::complex<double> mu) {
                return std::abs(mu.real()) < 1.0e-6 &&
                    std::abs(std::abs(mu.imag()) - frequency) < 1.0e-6;
            });
    };
    passed &= check(gamma_has_line(0.0) && gamma_has_line(omega),
                    "a defective neutral pair at Gamma cannot displace the next independent sideband");
    passed &= check(!finite_q_result.goldstone_checked,
                    "nonzero-Q fixed-Q modes must not receive the Gamma Goldstone check");
    passed &= check(gamma_result.field_sample_count == 99u &&
                    finite_q_result.field_sample_count == 99u && exchange.calls == 20u,
                    "both Hill bands must reuse each Cartesian sideband column");
    const double expected_imaginary = gamma * stiffness * nonzero_q *
        std::sqrt(nonzero_q * nonzero_q - carrier_k0 * carrier_k0);
    passed &= check(finite_q_result.exponents_s_inv.size() == 2u &&
                    std::abs(std::abs(finite_q_result.exponents_s_inv[0].imag()) -
                             expected_imaginary) < 1.0e-8 &&
                    std::abs(std::abs(finite_q_result.exponents_s_inv[1].imag()) -
                             expected_imaginary) < 1.0e-8,
                    "fixed-Q spectrum must retain the raw sideband-zero exponents at nonzero Q");
    // The carrier still solves the base equation. At Gamma the perturbed
    // exchange must differentiate that same field along a phase shift.
    // Doubling only the Bloch stiffness leaves a defect gamma*A*k0^2/omega.
    exchange.stiffness_a_m = 2.0 * stiffness;
    FloquetHillResult inconsistent{};
    std::array<char, 512> mismatch_error{};
    const auto mismatch = solve_at_q(0.0, inconsistent, mismatch_error);
    if (!check(mismatch == FloquetHillStatus::residual_rejected &&
               inconsistent.orbit_residual_valid && !inconsistent.certified &&
               inconsistent.multipliers.empty(),
               "Gamma TW cannot certify an exchange derivative inconsistent with its carrier")) {
        report_diagnostics("Gamma TW exchange mismatch", mismatch, inconsistent, mismatch_error.data());
        passed = false;
    }
    if (!passed) {
        report_diagnostics("Gamma TW-Bloch", gamma_status, gamma_result, gamma_error.data());
        report_diagnostics("fixed-Q TW-Bloch", finite_q_status,
                           finite_q_result, finite_q_error.data());
    }
    return passed;
}

bool driven_lab_phase_orbit_does_not_claim_goldstone()
{
    using namespace fullmag::fem::nonlinear;
    constexpr double cone_angle_rad = 0.2;
    constexpr double alpha_value = 0.08;
    constexpr double omega_rad_s = 1.0e9;
    const double sine = std::sin(cone_angle_rad);
    const double cosine = std::cos(cone_angle_rad);
    const double scale = omega_rad_s * sine / kGamma0;
    const auto orbit = circular_orbit(cone_angle_rad);
    std::array<double, kPhaseCount> phases{};
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        phases[phase] = kTwoPi * static_cast<double>(phase) /
            static_cast<double>(kPhaseCount);
    }
    const double alpha[1]{alpha_value};
    StaticField field{{0.0, 0.0, sine * scale}};

    FloquetHillProblem problem{};
    problem.spin_count = 1u;
    problem.phase_count = kPhaseCount;
    problem.hill_harmonics = 2u;
    problem.num_exponents = 2u;
    problem.phase_rad = phases.data();
    problem.orbit_m_aos = orbit.data();
    problem.alpha_by_spin = alpha;
    problem.gamma0_m_per_a_s = kGamma0;
    problem.angular_frequency_rad_s = omega_rad_s;
    problem.orbit_kind = FloquetHillOrbitKind::driven_2b;
    // In the lab frame H = Hc*cos(theta) + Hs*sin(theta) + Hz*z. This
    // choice makes the prescribed circular orbit satisfy the full Gilbert RHS.
    problem.drive_cos_a_per_m_xyz = {-cosine * scale, alpha_value * scale, 0.0};
    problem.drive_sin_a_per_m_xyz = {-alpha_value * scale, -cosine * scale, 0.0};
    problem.field = {&field, evaluate_static_field};

    FloquetHillResult result{};
    std::array<char, 512> error{};
    const auto status = solve_floquet_hill(problem, &result, error.data(), error.size());
    bool passed = true;
    passed &= check(status == FloquetHillStatus::success, error.data());
    passed &= check(result.certified, "driven HBM result must be certified");
    passed &= check(result.orbit_residual_valid,
                    "lab-phase RF orbit must pass the full Gilbert residual");
    passed &= check(result.relative_gilbert_residual < 1.0e-8,
                    "lab-phase drive quadratures must be included in the orbit residual");
    passed &= check(!result.goldstone_checked && !result.goldstone_valid,
                    "a phase-locked 2B orbit must not receive the 2A Goldstone check");
    if (!passed) {
        report_diagnostics("driven 2B", status, result, error.data());
    }
    return passed;
}

struct PeriodicCellLinearizedField {
    std::array<double, 3> expected_q{};
    std::size_t calls = 0u;
    bool q_matches = true;
    bool omit_last = false;
    double imaginary_response = 0.0;
};

bool evaluate_periodic_cell_linearized_field(
    void *user_context,
    const double q_xyz_rad_per_m[3],
    std::size_t phase_count,
    std::size_t spin_count,
    const double *,
    const double *,
    const std::complex<double> *delta_magnetization_aos,
    std::complex<double> *delta_effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    const auto fail = [&](const char *message) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity, "%s", message);
        }
        return false;
    };
    auto *field = static_cast<PeriodicCellLinearizedField *>(user_context);
    if (field == nullptr || q_xyz_rad_per_m == nullptr ||
        delta_magnetization_aos == nullptr || delta_effective_field_aos == nullptr ||
        phase_count == 0u || spin_count != 1u) {
        return fail("periodic-cell linearized field received an invalid batch");
    }
    ++field->calls;
    for (std::size_t axis = 0u; axis < 3u; ++axis) {
        field->q_matches = field->q_matches &&
            q_xyz_rad_per_m[axis] == field->expected_q[axis];
    }
    const double q_squared = q_xyz_rad_per_m[0] * q_xyz_rad_per_m[0] +
        q_xyz_rad_per_m[1] * q_xyz_rad_per_m[1] +
        q_xyz_rad_per_m[2] * q_xyz_rad_per_m[2];
    const std::complex<double> stiffness(0.25 * q_squared, field->imaginary_response);
    const std::size_t value_count = phase_count * spin_count * 3u;
    const std::size_t written = field->omit_last ? value_count - 1u : value_count;
    for (std::size_t value = 0u; value < written; ++value) {
        delta_effective_field_aos[value] =
            stiffness * delta_magnetization_aos[value];
    }
    return true;
}

bool periodic_cell_driven_orbit_keeps_signed_q_and_never_claims_goldstone()
{
    using namespace fullmag::fem::nonlinear;
    constexpr double cone_angle_rad = 0.2;
    constexpr double alpha_value = 0.08;
    constexpr double omega_rad_s = 1.0e9;
    const double sine = std::sin(cone_angle_rad);
    const double cosine = std::cos(cone_angle_rad);
    const double scale = omega_rad_s * sine / kGamma0;
    const auto orbit = circular_orbit(cone_angle_rad);
    std::array<double, kPhaseCount> phases{};
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        phases[phase] = kTwoPi * static_cast<double>(phase) /
            static_cast<double>(kPhaseCount);
    }
    const double alpha[1]{alpha_value};
    StaticField field{{0.0, 0.0, sine * scale}};
    const double q_cases[][3]{{0.0, 0.0, 0.0}, {0.7, 0.0, 0.0}, {-0.7, 0.0, 0.0}};
    const char *names[] = {"Gamma", "+Q", "-Q"};
    bool passed = true;
    for (std::size_t q_index = 0u; q_index < 3u; ++q_index) {
        PeriodicCellLinearizedField bloch_field{{
            q_cases[q_index][0], q_cases[q_index][1], q_cases[q_index][2]}};
        FloquetHillProblem problem{};
        problem.spin_count = 1u;
        problem.phase_count = kPhaseCount;
        problem.hill_harmonics = 2u;
        problem.num_exponents = 2u;
        problem.phase_rad = phases.data();
        problem.orbit_m_aos = orbit.data();
        problem.alpha_by_spin = alpha;
        problem.gamma0_m_per_a_s = kGamma0;
        problem.angular_frequency_rad_s = omega_rad_s;
        problem.orbit_kind = FloquetHillOrbitKind::driven_2b;
        problem.drive_cos_a_per_m_xyz = {-cosine * scale, alpha_value * scale, 0.0};
        problem.drive_sin_a_per_m_xyz = {-alpha_value * scale, -cosine * scale, 0.0};
        problem.field = {&field, evaluate_static_field};
        problem.fixed_q_bloch = true;
        problem.periodic_cell_bloch = true;
        std::copy_n(q_cases[q_index], 3u,
                    problem.periodic_cell_modulation_q_xyz_rad_per_m.begin());
        problem.periodic_cell_bloch_field = {
            &bloch_field, evaluate_periodic_cell_linearized_field};

        FloquetHillResult result{};
        std::array<char, 512> error{};
        const auto status = solve_floquet_hill(problem, &result, error.data(), error.size());
        passed &= check(status == FloquetHillStatus::success, error.data());
        passed &= check(result.certified && result.orbit_residual_valid &&
                        result.hill_residual_valid && result.replica_convergence_valid,
                        "periodic-cell forced 2B must certify its full orbit and K/K+1 spectra");
        passed &= check(result.replica_shift_valid,
                        "periodic-cell 2B must certify temporal replicas at the same spatial Q");
        passed &= check(!result.goldstone_checked && !result.goldstone_valid &&
                        result.goldstone_multiplier_distance == -1.0,
                        "forced 2B must never require or report a Goldstone multiplier, including Gamma");
        passed &= check(bloch_field.calls == 2u && bloch_field.q_matches,
                        "one signed-Q field JVP per tangent column must be reused for all temporal harmonics");
        passed &= check(result.field_sample_count == 5u * result.operator_phase_count,
                        "periodic-cell field-work certificate must count one base sample and two real JVP samples per tangent column");
        if (!passed) {
            report_diagnostics(names[q_index], status, result, error.data());
            return false;
        }
        if (q_index == 0u) {
            // A real perturbation at Gamma must have a real response.
            // Silently projecting a broken complex callback would certify
            // the unchanged real part of this test operator.
            bloch_field.imaginary_response = 0.25;
            const auto bad = solve_floquet_hill(problem, &result, error.data(), error.size());
            passed &= check(bad == FloquetHillStatus::residual_rejected && !result.certified &&
                            std::strstr(error.data(), "real Fourier basis") != nullptr,
                            "Gamma cannot discard an imaginary tangent response");
            bloch_field.imaginary_response = 0.0;
        }
        bloch_field.omit_last = true;
        passed &= check(solve_floquet_hill(problem, &result, error.data(), error.size()) ==
                        FloquetHillStatus::callback_failed && !result.certified,
                        "an unwritten complex field component must reject the Bloch spectrum");
    }
    return passed;
}

struct PolarizationField {
    std::size_t pumped = 1u;
    std::array<double, 3> bias{};

    template <typename Scalar>
    bool evaluate(std::size_t count, std::size_t spins, const double *theta,
                  const Scalar *m, Scalar *h, bool derivative) const noexcept
    {
        constexpr double pump = 3.0e-3;
        if (pumped > spins || spins > bias.size()) {
            return false;
        }
        for (std::size_t p = 0u; p < count; ++p) {
            const double c = pump * std::cos(3.0 * theta[p]);
            const double s = pump * std::sin(3.0 * theta[p]);
            for (std::size_t j = 0u; j < spins; ++j) {
                const auto i = 3u * (p * spins + j);
                h[i] = j < pumped ? c * m[i] - s * m[i + 1u] : Scalar{};
                h[i + 1u] = j < pumped ? -s * m[i] - c * m[i + 1u] : Scalar{};
                h[i + 2u] = derivative ? 0.0 : bias[j];
            }
        }
        return true;
    }
};

enum class PolarizationGeometry { finite, gamma, bloch };

bool refinement_preserves_polarization_under_time_rescaling(PolarizationGeometry sample_kind)
{
    using namespace fullmag::fem::nonlinear;
    using C = std::complex<double>;
    // Use the same Hessian in a finite sample, at Gamma and at nonzero Q.
    // The base m=z is stationary. In circular coordinates h=0 (+) couples
    // only to h=3 (-). With pump^2 = 6*bias, the central exponent
    // divided by omega changes from (-alpha+i) to (-alpha-i) times
    // bias/(1+alpha^2). The opposite polarization is its conjugate.
    constexpr double bias = 1.5e-6;
    constexpr double alpha = 0.02;
    constexpr double scaled_bias = bias / (1.0 + alpha * alpha);
    const auto orbit = circular_orbit(0.0);
    std::array<double, kPhaseCount> phases{};
    for (std::size_t i = 0u; i < phases.size(); ++i) {
        phases[i] = kTwoPi * static_cast<double>(i) / phases.size();
    }
    const bool periodic = sample_kind != PolarizationGeometry::finite;
    const bool gamma = sample_kind == PolarizationGeometry::gamma;
    const char *geometry = gamma ? "gamma" : (periodic ? "periodic" : "finite");
    PolarizationField field{};
    field.bias.fill(bias);
    FloquetHillProblem problem{};
    problem.spin_count = 1u;
    problem.phase_count = phases.size();
    problem.hill_harmonics = 2u;
    problem.phase_rad = phases.data();
    problem.orbit_m_aos = orbit.data();
    problem.alpha_by_spin = &alpha;
    problem.orbit_kind = FloquetHillOrbitKind::driven_2b;
    problem.field = {
        &field, [](void *user, double, std::size_t count, std::size_t spins,
                   const double *theta, const double *m, double *h, char *, std::size_t) noexcept {
            return static_cast<const PolarizationField *>(user)->evaluate(
                count, spins, theta, m, h, false);
        }};
    problem.replica_convergence_rtol = 1.e-4;
    problem.replica_shift_rtol = 1.e-4;
    if (periodic) {
        problem.fixed_q_bloch = true;
        problem.periodic_cell_bloch = true;
        problem.periodic_cell_modulation_q_xyz_rad_per_m = {gamma ? 0.0 : 1.0, 0.0, 0.0};
        problem.periodic_cell_bloch_field = {
            &field, [](void *user, const double *, std::size_t count, std::size_t spins,
                       const double *theta, const double *, const C *dm, C *dh,
                       char *, std::size_t) noexcept {
                return static_cast<const PolarizationField *>(user)->evaluate(
                    count, spins, theta, dm, dh, true);
            }};
    }
    bool passed = true;
    for (double omega : {1.0e-3, 0.5, 1.0, 1.0e9}) {
        problem.angular_frequency_rad_s = omega;
        problem.gamma0_m_per_a_s = omega;
        // The real growth rates tie. With one requested line the negative
        // frequency wins in both bands but changes polarization. The other
        // frequency is separated by nearly 300 spectral tolerances, even
        // when the gap in SI units falls below 1e-8 per second.
        problem.num_exponents = 1u;
        FloquetHillResult single{};
        std::array<char, 512> single_error{};
        const auto single_status = solve_floquet_hill(
            problem, &single, single_error.data(), single_error.size());
        std::printf("Polarization cutoff %s omega=%.2e refinement=%.12e certified=%d\n",
                    geometry, omega, single.spectrum_refinement_relative_error,
                    static_cast<int>(single.certified));
        if (!check(single_status == FloquetHillStatus::convergence_rejected &&
                   !single.certified && single.hill_residual_valid &&
                   single.replica_shift_valid && !single.replica_convergence_valid &&
                   std::abs(single.spectrum_refinement_relative_error - 1.0) < 1.e-5,
                   "a growth tie cannot admit the other circular polarization below the cutoff")) {
            report_diagnostics("2B polarization cutoff", single_status, single, single_error.data());
            passed = false;
        }
        problem.num_exponents = 2u;
        FloquetHillResult result{};
        std::array<char, 512> error{};
        const auto status = solve_floquet_hill(problem, &result, error.data(), error.size());
        std::printf("Polarization crossing %s omega=%.2e refinement=%.12e shift=%.12e\n",
                    geometry, omega, result.spectrum_refinement_relative_error,
                    result.replica_shift_relative_error);
        if (!check(status == FloquetHillStatus::success && result.certified &&
                   !result.goldstone_checked && result.exponents_s_inv.size() == 2u &&
                   std::abs(result.spectrum_refinement_relative_error - 2.0 * scaled_bias) < 1.e-11,
                   "time rescaling must preserve the polarization match")) {
            report_diagnostics("2B polarization crossing", status, result, error.data());
            passed = false;
            continue;
        }
        for (const double sign : {-1.0, 1.0}) {
            const C expected(-alpha * scaled_bias, sign * scaled_bias);
            if (!check(std::any_of(result.exponents_s_inv.begin(), result.exponents_s_inv.end(),
                           [=](C mu) { return std::abs(mu / omega - expected) < 1.e-11; }),
                       "the rotating field must reproduce both opposite circular eigenvalues")) {
                return false;
            }
        }
    }
    // Request just one member of a doublet. The common subspace still
    // contains both spins. Every polarization that changes sign removes
    // one common direction; modes below the requested cutoff cannot help.
    // A third spin can have the same decay and folded frequency despite
    // a disjoint Fourier band. Keep it even when the requested list cuts
    // through the multiplet, without requiring 50000 intervening slots.
    constexpr double far_frequency = 50000.0 + scaled_bias;
    constexpr double far_alpha = alpha * scaled_bias / far_frequency;
    field.bias[2] = far_frequency * (1.0 + far_alpha * far_alpha);
    const std::array<double, 3> damping{alpha, alpha, far_alpha};
    problem.alpha_by_spin = damping.data();
    struct Case {
        std::size_t spins;
        std::size_t pumped;
        std::size_t requested;
        double expected;
    };
    for (const Case sample : {Case{2u, 0u, 1u, 0.0}, Case{2u, 1u, 1u, 0.5},
                              Case{2u, 2u, 1u, 1.0}, Case{2u, 2u, 4u, 2.0 * scaled_bias},
                              Case{3u, 0u, 1u, 0.0}, Case{3u, 1u, 1u, 1.0 / 3.0},
                              Case{3u, 0u, 6u, 0.0}}) {
        std::vector<double> spins(3u * sample.spins * phases.size(), 0.0);
        for (std::size_t i = 2u; i < spins.size(); i += 3u) {
            spins[i] = 1.0;
        }
        problem.spin_count = sample.spins;
        problem.orbit_m_aos = spins.data();
        field.pumped = sample.pumped;
        problem.num_exponents = sample.requested;
        FloquetHillResult result{};
        std::array<char, 512> error{};
        const auto status = solve_floquet_hill(problem, &result, error.data(), error.size());
        const bool valid = sample.expected <= problem.replica_convergence_rtol;
        const auto expected_status = valid ? FloquetHillStatus::success
                                           : FloquetHillStatus::convergence_rejected;
        std::printf("Polarization %s spins=%zu pumped=%zu requested=%zu refinement=%.12e certified=%d\n",
                    geometry, sample.spins, sample.pumped, sample.requested,
                    result.spectrum_refinement_relative_error, static_cast<int>(result.certified));
        const double tolerance = sample.spins == 3u ? 1.e-7 : 1.e-10;
        if (!check(status == expected_status && result.certified == valid &&
                   result.hill_residual_valid && result.replica_shift_valid &&
                   std::abs(result.spectrum_refinement_relative_error - sample.expected) < tolerance,
                   "the full multiplet must be compared even across the leading-mode cutoff")) {
            report_diagnostics("2B polarization multiplet", status, result, error.data());
            passed = false;
        }
        if (sample.requested == 6u) {
            // The fast line folds onto a doublet. A duplicate direction
            // must not displace any of the three conjugate partners.
            for (double sign : {-1.0, 1.0}) {
                const C expected(-alpha * scaled_bias, sign * scaled_bias);
                const auto count = std::count_if(
                    result.exponents_s_inv.begin(), result.exponents_s_inv.end(),
                    [&](C mu) {
                        return std::abs(mu / problem.angular_frequency_rad_s - expected) < 1.e-8;
                    });
                passed &= check(count == 3, "the folded spectrum needs three modes of each sign");
            }
        }
    }
    return passed;
}

bool near_gamma_preserves_signed_complex_bloch_exponents()
{
    using namespace fullmag::fem::nonlinear;
    using C = std::complex<double>;
    // m = z is exact even with a longitudinal pump. In units gamma = omega = 1,
    // the two transverse circular polarizations diagonalize both J = z cross
    // and the Hermitian perturbation i*q*J. The pump averages to zero.
    constexpr double h = 0.37;
    constexpr double damping = 0.024;
    const auto orbit = circular_orbit(0.0);
    std::array<double, kPhaseCount> phases{};
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        phases[phase] = kTwoPi * static_cast<double>(phase) /
            static_cast<double>(kPhaseCount);
    }
    const double alpha[2]{damping, damping};
    StaticField field{{0.0, 0.0, h}};
    FloquetHillProblem problem{};
    problem.spin_count = 1u;
    problem.phase_count = kPhaseCount;
    problem.hill_harmonics = 3u;
    problem.num_exponents = 2u;
    problem.phase_rad = phases.data();
    problem.orbit_m_aos = orbit.data();
    problem.alpha_by_spin = alpha;
    problem.gamma0_m_per_a_s = 1.0;
    problem.angular_frequency_rad_s = 1.0;
    problem.orbit_kind = FloquetHillOrbitKind::driven_2b;
    problem.drive_cos_a_per_m_xyz = {0.0, 0.0, 1.0e-3};
    problem.field = {&field, evaluate_static_field};
    problem.fixed_q_bloch = true;
    problem.periodic_cell_bloch = true;
    problem.periodic_cell_bloch_field = {
        nullptr, [](void *, const double q[3], std::size_t count, std::size_t spins,
                    const double *, const double *, const C *dm, C *dh,
                    char *, std::size_t) noexcept {
            if (spins != 1u && spins != 2u) {
                return false;
            }
            const C iq(0.0, q[0]);
            for (std::size_t i = 0u; i < 3u * count * spins; i += 3u) {
                dh[i] = -iq * dm[i + 1u];
                dh[i + 1u] = iq * dm[i];
                dh[i + 2u] = 0.0;
            }
            return true;
        }};
    const auto check_pair = [&](double q) {
        problem.periodic_cell_modulation_q_xyz_rad_per_m = {q, 0.0, 0.0};
        FloquetHillResult result{};
        std::array<char, 512> error{};
        const auto status = solve_floquet_hill(problem, &result, error.data(), error.size());
        if (!check(status == FloquetHillStatus::success && result.certified &&
                   result.exponents_s_inv.size() == 2u && !result.goldstone_checked,
                   "near-Gamma forced Bloch problem must certify two physical modes")) {
            report_diagnostics("near-Gamma signed Q", status, result, error.data());
            return false;
        }
        for (const double sign : {-1.0, 1.0}) {
            const C expected = C(-damping, sign) * (h + sign * q) /
                (1.0 + damping * damping);
            const double distance = std::min(std::abs(result.exponents_s_inv[0] - expected),
                                             std::abs(result.exponents_s_inv[1] - expected));
            if (problem.spin_count == 2u) {
                std::printf("2B stiff Q=%.12g sign=%.0f error=%.12e residual=%.12e\n",
                            q, sign, distance, result.maximum_hill_relative_residual);
            }
            if (!check(distance < 1.0e-11,
                       "a signed-Q exponent must survive separation of the realification channels")) {
                std::fprintf(stderr, "q=%.12g expected=(%.14g, %.14g) error=%.12e\n",
                             q, expected.real(), expected.imag(), distance);
                return false;
            }
        }
        return true;
    };
    for (const double q : {0.0, 1.0e-9, -1.0e-9, 5.0e-8, -5.0e-8, 1.0e-6, -1.0e-6}) {
        if (!check_pair(q)) return false;
    }

    // An uncoupled spin in a much larger longitudinal bias cannot change the
    // first pair. It does set the global separation shift. In FP64 its ULP
    // now exceeds the allowed error of the slow pair by more than tenfold.
    std::array<double, 6u * kPhaseCount> pair{};
    for (std::size_t i = 2u; i < pair.size(); i += 3u) pair[i] = 1.0;
    problem.spin_count = 2u;
    problem.orbit_m_aos = pair.data();
    problem.field = {
        nullptr, [](void *, double, std::size_t count, std::size_t spins, const double *,
                    const double *, double *output, char *, std::size_t) noexcept {
            if (spins != 2u) return false;
            std::fill_n(output, 6u * count, 0.0);
            for (std::size_t i = 0u; i < count; ++i) {
                output[6u * i + 2u] = h;
                output[6u * i + 5u] = h + 262144.0;
            }
            return true;
        }};
    const bool positive = check_pair(1.0e-9);
    const bool negative = check_pair(-1.0e-9);
    return positive && negative;
}

bool auto_oscillator_checks_full_llgs_before_linearizing()
{
    using namespace fullmag::fem::nonlinear;
    // For z-polarized CPP the exact precession rate is h + k*u, u = m_z.
    // The transverse exponent changes sign at u = 1/12. Perturbing u also
    // changes the Slonczewski denominator, including on the unstable branch.
    struct Model {
        double base = 0.6;
        double anisotropy = 0.4;
        double alpha = 0.018;
        double radial = 0.0;
        bool omit_torque = false;
        bool freeze_efficiency = false;
        double reference = 0.0;
        double exchange = 0.0;
    } model;
    const auto llgs = [](void *user, double current, std::size_t count, std::size_t spins,
                         const double *m, double *h, double *torque,
                         char *, std::size_t) noexcept {
        const auto &par = *static_cast<Model *>(user);
        if (par.exchange > 0.0 ? spins != 4u : (spins != 1u && spins != 2u)) {
            return false;
        }
        for (std::size_t i = 0u; i < 3u * count * spins; i += 3u) {
            const double x = m[i], y = m[i + 1u], u = m[i + 2u];
            h[i] = h[i + 1u] = 0.0;
            h[i + 2u] = par.base + par.anisotropy * u;
            if (spins == 4u) {
                // A regular tetrahedron with identical nodal weights. Each
                // exchange row annihilates the common rotation exactly in
                // real arithmetic, but its three neighbors are large.
                const std::size_t begin = i / 12u * 12u;
                for (std::size_t axis = 0u; axis < 3u; ++axis) {
                    double neighbors = 0.0;
                    for (std::size_t j = begin; j < begin + 12u; j += 3u) {
                        if (j != i) neighbors += m[j + axis];
                    }
                    h[i + axis] += par.exchange * (neighbors - 3.0 * m[i + axis]);
                }
            }
            if (par.omit_torque) {
                continue;
            }
            const double eta = current /
                (5.0 - 3.0 * (par.freeze_efficiency ? par.reference : u));
            const double scale = eta / (1.0 + par.alpha * par.alpha);
            torque[i] = scale * (-u * x + par.alpha * y) + par.radial * x;
            torque[i + 1u] = scale * (-u * y - par.alpha * x) + par.radial * y;
            torque[i + 2u] = scale * (x * x + y * y) + par.radial * u;
        }
        return true;
    };
    std::array<double, kPhaseCount> phases{};
    for (std::size_t i = 0u; i < kPhaseCount; ++i) {
        phases[i] = kTwoPi * static_cast<double>(i) / static_cast<double>(kPhaseCount);
    }
    struct Case { double u; double exchange; std::size_t spins; };
    for (const Case sample : {Case{0.25, 0.0, 1u}, Case{0.02, 0.0, 1u},
                              Case{0.25, 0.0, 2u},
                              Case{0.0965, 60.0, 4u}, Case{0.0755, 60.0, 4u},
                              Case{1.0 / 12.0, 60.0, 4u}, Case{1.0 / 12.0 + 1.0e-7, 60.0, 4u},
                              Case{1.0 / 12.0 - 1.0e-7, 60.0, 4u}}) {
        const double u = sample.u;
        model.reference = u;
        model.exchange = sample.exchange;
        const std::size_t spins = sample.spins;
        const double omega = model.base + model.anisotropy * u;
        const auto cone = circular_orbit(std::acos(u));
        std::vector<double> orbit(3u * kPhaseCount * spins);
        for (std::size_t i = 0u; i < kPhaseCount * spins; ++i) {
            std::copy_n(cone.data() + 3u * (i / spins), 3u, orbit.data() + 3u * i);
        }
        const std::vector<double> damping(spins, model.alpha);
        FloquetHillProblem problem{};
        problem.spin_count = spins;
        problem.phase_count = kPhaseCount;
        problem.hill_harmonics = 3u;
        problem.num_exponents = spins == 2u ? 4u : 2u;
        problem.phase_rad = phases.data();
        problem.orbit_m_aos = orbit.data();
        problem.alpha_by_spin = damping.data();
        problem.gamma0_m_per_a_s = 1.0;
        problem.angular_frequency_rad_s = omega;
        problem.orbit_kind = FloquetHillOrbitKind::auto_oscillator_2c;
        problem.current_density_a_per_m2 = -model.alpha * omega * (5.0 - 3.0 * u);
        problem.field = {&model, nullptr, llgs};
        problem.goldstone_multiplier_tol = 1.0e-6;
        FloquetHillResult result{};
        std::array<char, 512> error{};
        const auto solve = [&]() {
            return solve_floquet_hill(problem, &result, error.data(), error.size());
        };
        const double factor = model.alpha * (1.0 - u * u) / (1.0 + model.alpha * model.alpha);
        const auto count = [&](double mu) {
            return std::count_if(result.exponents_s_inv.begin(), result.exponents_s_inv.end(),
                [mu](std::complex<double> value) { return std::abs(value - mu) < 1.0e-8; });
        };
        const auto has = [&](double mu) { return count(mu) != 0; };
        const double predicted = factor * (model.anisotropy - 3.0 * omega / (5.0 - 3.0 * u));
        const auto status = solve();
        if (spins == 2u) {
            // Two disconnected cycles have independent phase directions at
            // the same exponent. Their repeated amplitude rate is also real.
            if (!check(status == FloquetHillStatus::success && result.certified &&
                       result.goldstone_valid && result.exponents_s_inv.size() == 4u &&
                       count(0.0) == 2 && count(predicted) == 2,
                       "2C must keep two independent phases and both amplitude modes")) {
                report_diagnostics("2C independent CPP phases", status, result, error.data());
                return false;
            }
            continue;
        }
        if (std::abs(predicted) <= 1.0e-8 * omega) {
            // At the fold, the common phase and amplitude span a Jordan
            // block. Requesting two leading exponents must not replace its
            // unresolved second member by a strongly damped exchange mode.
            const bool neutral_pair = status == FloquetHillStatus::success &&
                result.certified && result.goldstone_checked && result.goldstone_valid &&
                result.exponents_s_inv.size() == 2u &&
                std::all_of(result.exponents_s_inv.begin(), result.exponents_s_inv.end(),
                    [](std::complex<double> mu) { return std::abs(mu) < 1.0e-8; });
            const bool unresolved = status == FloquetHillStatus::convergence_rejected &&
                !result.certified && std::strstr(error.data(), "2C phase multiplicity") != nullptr;
            std::fprintf(stdout,
                "CPP fold u=%.12f expected=%.12e status=%d certified=%d "
                "first_re=%.12e second_re=%.12e reason=%s\n",
                u, predicted, static_cast<int>(status), static_cast<int>(result.certified),
                result.exponents_s_inv.empty() ? 0.0 : result.exponents_s_inv[0].real(),
                result.exponents_s_inv.size() < 2u ? 0.0 : result.exponents_s_inv[1].real(),
                error.data());
            if (!check(neutral_pair || unresolved,
                       "2C must not certify exchange decay for a coalescing CPP phase pair")) {
                report_diagnostics("2C CPP fold", status, result, error.data());
                return false;
            }
            problem.num_exponents = 1u;
            if (!check(solve() == FloquetHillStatus::success && result.certified &&
                       result.exponents_s_inv.size() == 1u && has(0.0),
                       "a leading phase alone never substitutes a decaying exchange mode")) {
                return false;
            }
            continue;
        }
        if (!check(status == FloquetHillStatus::success && result.certified &&
                   result.goldstone_checked && result.goldstone_valid &&
                   result.exponents_s_inv.size() == 2u && has(0.0) && has(predicted),
                   "2C must recover the phase mode and the signed slope of the CPP branch")) {
            report_diagnostics("2C LLGS", status, result, error.data());
            return false;
        }
        if (spins == 4u) {
            // The common motion has the same two leading exponents even
            // when exchange makes the other six channels much stiffer.
            // These points straddle the fold, where phase errors are amplified.
            if (!check(result.goldstone_multiplier_distance < 1.0e-8,
                       "stiff exchange must preserve the common phase near the CPP fold")) {
                report_diagnostics("2C stiff CPP", status, result, error.data());
                return false;
            }
            continue;
        }
        // A modified model can reproduce the very same orbit yet predict the
        // wrong stability. This guards the derivative, not just the DC value.
        model.freeze_efficiency = true;
        if (!check(solve() == FloquetHillStatus::success && result.certified &&
                   has(factor * model.anisotropy) && !has(predicted),
                   "the perturbation must differentiate the angular torque dependence")) {
            return false;
        }
        model.freeze_efficiency = false;
        problem.current_density_a_per_m2 *= -1.0;
        if (!check(solve() == FloquetHillStatus::residual_rejected && !result.certified,
                   "the opposite current must fail the full orbit check")) {
            return false;
        }
        problem.current_density_a_per_m2 *= -1.0;
        model.omit_torque = true;
        if (!check(solve() == FloquetHillStatus::callback_failed && !result.certified,
                   "an unwritten torque cannot be treated as zero")) {
            return false;
        }
        model.omit_torque = false;
        model.radial = 1.0e-10;
        if (!check(solve() == FloquetHillStatus::callback_failed && !result.certified,
                   "radial torque is forbidden even inside the orbit residual budget")) {
            return false;
        }
        model.radial = 0.0;
        problem.drive_cos_a_per_m_xyz[2] = 1.0e-9;
        if (!check(solve() == FloquetHillStatus::invalid_input && !result.certified,
                   "an autonomous 2C source cannot contain RF forcing")) {
            return false;
        }
        problem.drive_cos_a_per_m_xyz[2] = 0.0;
        problem.current_density_a_per_m2 = 0.0;
        if (!check(solve() == FloquetHillStatus::invalid_input && !result.certified,
                   "2C stability requires the signed current of the accepted orbit")) {
            return false;
        }
    }
    return true;
}

} // namespace

int main(int argc, char **argv)
{
#if FULLMAG_FEM_WITH_SLEPC
    PetscBool initialized = PETSC_FALSE;
    if (SlepcInitialized(&initialized) != PETSC_SUCCESS) {
        return 2;
    }
    if (!initialized && SlepcInitialize(&argc, &argv, nullptr, nullptr) != PETSC_SUCCESS) {
        return 2;
    }
    const bool subspace_passed = degenerate_eigenspace_matching_is_basis_invariant();
    const bool autonomous_passed = autonomous_orbit_has_explicit_goldstone_mode();
    const bool shear_passed = phase_band_endpoints_and_autonomous_shear();
    const bool phase_vector_passed = larmor_phase_vector_requires_connection_subtraction();
    const bool driven_passed = driven_lab_phase_orbit_does_not_claim_goldstone();
    const bool stationary_passed =
        static_orbit_respects_forcing_and_never_fakes_an_autonomous_phase();
    const bool fixed_q_passed =
        fixed_q_tw_operator_keeps_raw_modes_and_checks_goldstone_only_at_gamma();
    const bool periodic_cell_passed =
        periodic_cell_driven_orbit_keeps_signed_q_and_never_claims_goldstone();
    const bool local_passed = reject_local_orbit_error_before_linearization();
    const bool auto_passed = auto_oscillator_checks_full_llgs_before_linearizing();
    const bool near_gamma_passed = near_gamma_preserves_signed_complex_bloch_exponents();
    const bool periodic_crossing_passed =
        refinement_preserves_polarization_under_time_rescaling(PolarizationGeometry::bloch);
    const bool gamma_crossing_passed =
        refinement_preserves_polarization_under_time_rescaling(PolarizationGeometry::gamma);
    const bool finite_crossing_passed =
        refinement_preserves_polarization_under_time_rescaling(PolarizationGeometry::finite);
    const bool passed = subspace_passed && autonomous_passed && shear_passed &&
        phase_vector_passed && driven_passed && stationary_passed &&
        fixed_q_passed && periodic_cell_passed && near_gamma_passed &&
        periodic_crossing_passed && gamma_crossing_passed && finite_crossing_passed &&
        local_passed && auto_passed;
    if (passed) {
        std::fprintf(stdout, "PASS: fem_floquet_hill_phase_vector_and_multipliers\n");
    }
    return passed ? 0 : 1;
#else
    (void)argc;
    (void)argv;
    std::fprintf(stderr, "floquet_hill_contract requires real PETSc/SLEPc\n");
    return 2;
#endif
}
