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
#include <cstdio>
#include <vector>

namespace {

constexpr double kTwoPi = 6.283185307179586476925286766559;
constexpr double kGamma0 = 2.211e5;
constexpr std::size_t kPhaseCount = 24u;

struct StaticField {
    std::array<double, 3> h_a_per_m{};
};

bool evaluate_static_field(
    void *user_context,
    double,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *,
    const double *,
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
            std::copy(field->h_a_per_m.begin(), field->h_a_per_m.end(),
                      effective_field_aos + 3u * (phase * spin_count + spin));
        }
    }
    return true;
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
    const bool autonomous_passed = autonomous_orbit_has_explicit_goldstone_mode();
    const bool driven_passed = driven_lab_phase_orbit_does_not_claim_goldstone();
    return autonomous_passed && driven_passed ? 0 : 1;
#else
    (void)argc;
    (void)argv;
    std::fprintf(stderr, "floquet_hill_contract requires real PETSc/SLEPc\n");
    return 2;
#endif
}
