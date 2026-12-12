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

bool autonomous_orbit_has_explicit_goldstone_mode()
{
    using namespace fullmag::fem::nonlinear;
    constexpr double field_z_a_per_m = 2000.0;
    constexpr double cone_angle_rad = 0.37;
    const double omega_rad_s = kGamma0 * field_z_a_per_m;
    const auto orbit = circular_orbit(cone_angle_rad);
    std::array<double, kPhaseCount> phases{};
    for (std::size_t phase = 0u; phase < kPhaseCount; ++phase) {
        phases[phase] = kTwoPi * static_cast<double>(phase) /
            static_cast<double>(kPhaseCount);
    }
    const double alpha[1]{0.0};
    const double zero_drive[3]{0.0, 0.0, 0.0};
    StaticField field{{0.0, 0.0, field_z_a_per_m}};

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
    bool passed = true;
    passed &= check(status == FloquetHillStatus::success, error.data());
    passed &= check(result.certified, "autonomous HBM result must be certified");
    passed &= check(result.orbit_residual_valid,
                    "autonomous orbit must pass the independent full Gilbert residual");
    passed &= check(result.hill_residual_valid,
                    "autonomous HBM eigenpairs must pass their Hill residual");
    passed &= check(result.replica_convergence_valid,
                    "autonomous HBM spectrum must pass the K-to-K+1 replica/convergence check");
    passed &= check(result.goldstone_checked && result.goldstone_valid,
                    "2A alone must certify the autonomous unit multiplier");
    passed &= check(result.goldstone_multiplier_distance < problem.goldstone_multiplier_tol,
                    "the autonomous Goldstone multiplier must be close to one");
    if (!passed) {
        report_diagnostics("autonomous 2A", status, result, error.data());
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
    for (const std::size_t n : {3u, 24u, 128u}) {
        std::vector<double> phases(n);
        std::vector<double> orbit(3u * n);
        for (std::size_t j = 0u; j < n; ++j) {
            phases[j] = 0.37 + kTwoPi * static_cast<double>(j) / static_cast<double>(n);
            orbit[3u * j] = std::cos(phases[j]);
            orbit[3u * j + 1u] = std::sin(phases[j]);
        }
        FloquetHillProblem problem{};
        problem.spin_count = 1u;
        problem.phase_count = n;
        problem.hill_harmonics = n == 128u ? 31u : 1u;
        problem.num_exponents = 1u;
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
            report_diagnostics("equatorial shear", status, result, error.data());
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
    if (!passed) {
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
    const double stiffness = 0.25 * q_squared;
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
        bloch_field.omit_last = true;
        passed &= check(solve_floquet_hill(problem, &result, error.data(), error.size()) ==
                        FloquetHillStatus::callback_failed && !result.certified,
                        "an unwritten complex field component must reject the Bloch spectrum");
    }
    return passed;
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
    const bool driven_passed = driven_lab_phase_orbit_does_not_claim_goldstone();
    const bool stationary_passed =
        static_orbit_respects_forcing_and_never_fakes_an_autonomous_phase();
    const bool fixed_q_passed =
        fixed_q_tw_operator_keeps_raw_modes_and_checks_goldstone_only_at_gamma();
    const bool periodic_cell_passed =
        periodic_cell_driven_orbit_keeps_signed_q_and_never_claims_goldstone();
    return subspace_passed && autonomous_passed && shear_passed && driven_passed &&
        stationary_passed && fixed_q_passed && periodic_cell_passed ? 0 : 1;
#else
    (void)argc;
    (void)argv;
    std::fprintf(stderr, "floquet_hill_contract requires real PETSc/SLEPc\n");
    return 2;
#endif
}
