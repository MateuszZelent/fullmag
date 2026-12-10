#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <vector>

namespace {

enum class FieldKind { larmor, cubic };

struct FieldData {
    FieldKind kind = FieldKind::larmor;
    double field_z_a_per_m = 2000.0;
    double cubic_strength = 0.4;
};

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
    auto *field = static_cast<FieldData *>(user_context);
    if (field == nullptr || phase_rad == nullptr || magnetization_aos == nullptr ||
        effective_field_aos == nullptr) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity, "test field received null input");
        }
        return false;
    }
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        if (!std::isfinite(phase_rad[phase])) {
            if (error_message != nullptr && error_capacity != 0u) {
                std::snprintf(error_message, error_capacity, "test field received invalid phase");
            }
            return false;
        }
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const std::size_t offset = 3u * (phase * spin_count + spin);
            for (std::size_t component = 0u; component < 3u; ++component) {
                const double m = magnetization_aos[offset + component];
                effective_field_aos[offset + component] =
                    field->kind == FieldKind::larmor
                        ? (component == 2u ? field->field_z_a_per_m : 0.0)
                        : (component == 2u ? 1.0 : 0.0) -
                            2.0 * field->cubic_strength * m * (1.0 - m * m);
            }
        }
    }
    return true;
}

std::vector<double> cone_seed(std::size_t phase_count, double angle_rad)
{
    constexpr double two_pi = 6.283185307179586476925286766559;
    std::vector<double> seed(phase_count * 3u);
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        const double phase_rad = two_pi * static_cast<double>(phase) /
            static_cast<double>(phase_count);
        seed[3u * phase] = std::sin(angle_rad) * std::cos(phase_rad);
        seed[3u * phase + 1u] = std::sin(angle_rad) * std::sin(phase_rad);
        seed[3u * phase + 2u] = std::cos(angle_rad);
    }
    return seed;
}

bool check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "conservative_orbit_contract: %s\n", message);
    }
    return condition;
}

bool close_to(double actual, double expected, double relative_tolerance)
{
    const double scale = std::max(std::abs(actual), std::abs(expected));
    return std::abs(actual - expected) <= relative_tolerance * scale;
}

bool larmor_cone_is_recovered(double target_angle_rad)
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 48u;
    constexpr double angle_rad = 2.443460952792061; // 140 degrees
    constexpr double gamma0 = 2.21e5;
    constexpr double field_z = 2000.0;
    constexpr double spin_action = 3.0e-26;
    const std::vector<double> seed = cone_seed(phase_count, angle_rad);
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action_weight[1] = {spin_action};
    FieldData field{};
    field.kind = FieldKind::larmor;
    field.field_z_a_per_m = field_z;

    ConservativeOrbitProblem problem{};
    problem.spin_count = 1u;
    problem.seed_phase_count = phase_count;
    problem.harmonics = 2u;
    problem.seed_m_aos = seed.data();
    problem.reference_m_aos = reference;
    problem.spin_action_j_s = action_weight;
    problem.gamma0_m_per_a_s = gamma0;
    problem.frequency_seed_rad_s = 0.96 * gamma0 * field_z;
    problem.target_action_j_s = spin_action * (1.0 - std::cos(target_angle_rad));
    problem.residual_rtol = 1.0e-9;
    problem.field = ConservativeOrbitFieldCallback{nullptr, evaluate_field};
    problem.field.user_context = &field;

    ConservativeOrbitResult result{};
    char error[512]{};
    const ConservativeOrbitStatus status = solve_conservative_orbit(
        problem, &result, error, sizeof(error));
    bool passed = true;
    const auto expected = cone_seed(phase_count, target_angle_rad);
    passed &= check(status == ConservativeOrbitStatus::success, error);
    passed &= check(close_to(result.angular_frequency_rad_s, gamma0 * field_z, 1.0e-10),
                    "Larmor angular frequency must equal gamma0*H in SI");
    passed &= check(close_to(
        result.action_j_s, problem.target_action_j_s, 1.0e-10),
        "large-angle cone must retain the exact spin action");
    passed &= check(result.relative_llg_residual < 1.0e-10,
                    "accepted Larmor cone must pass the independent full LLG residual");
    passed &= check(result.sampled_m_aos.size() == seed.size(),
                    "result must reconstruct magnetization on the original seed grid");
    if (result.sampled_m_aos.size() == seed.size()) {
        double maximum_difference = 0.0;
        for (std::size_t index = 0u; index < seed.size(); ++index) {
            maximum_difference = std::max(
                maximum_difference, std::abs(result.sampled_m_aos[index] - expected[index]));
        }
        passed &= check(maximum_difference < 1.0e-9,
                        "reconstructed samples must match the requested Larmor cone");
    }
    return passed;
}

bool truncated_cubic_orbit_is_rejected()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 48u;
    constexpr double angle_rad = 1.047197551196598; // 60 degrees
    const std::vector<double> seed = cone_seed(phase_count, angle_rad);
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action_weight[1] = {1.0};
    FieldData field{};
    field.kind = FieldKind::cubic;
    field.cubic_strength = 0.4;

    ConservativeOrbitProblem problem{};
    problem.spin_count = 1u;
    problem.seed_phase_count = phase_count;
    problem.harmonics = 2u;
    problem.seed_m_aos = seed.data();
    problem.reference_m_aos = reference;
    problem.spin_action_j_s = action_weight;
    problem.gamma0_m_per_a_s = 1.0;
    problem.frequency_seed_rad_s = 1.0;
    problem.residual_rtol = 1.0e-8;
    problem.field = ConservativeOrbitFieldCallback{nullptr, evaluate_field};
    problem.field.user_context = &field;

    ConservativeOrbitResult result{};
    char error[512]{};
    const ConservativeOrbitStatus status = solve_conservative_orbit(
        problem, &result, error, sizeof(error));
    bool passed = true;
    passed &= check(status == ConservativeOrbitStatus::residual_rejected,
                    "K=2 cubic candidate must be rejected by full LLG validation");
    passed &= check(result.projected_residual <= 1.0e-10,
                    "K=2 false-convergence case must pass the projected balance residual");
    passed &= check(result.relative_llg_residual > problem.residual_rtol,
                    "independent full LLG residual must expose the truncated orbit error");
    passed &= check(std::strstr(error, "unprojected LLG residual") != nullptr,
                    "rejection must identify the independent LLG residual");
    return passed;
}

} // namespace

int main()
{
    const bool frequency_fit_ok = larmor_cone_is_recovered(2.443460952792061);
    const bool shape_correction_ok = larmor_cone_is_recovered(2.356194490192345);
    const bool cubic_rejection_ok = truncated_cubic_orbit_is_rejected();
    return frequency_fit_ok && shape_correction_ok && cubic_rejection_ok ? 0 : 1;
}
