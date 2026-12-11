#include "cpu/frequency_domain/nonlinear/driven_orbit.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <vector>

namespace {

constexpr double kGamma0 = 221100.0;
constexpr double kHref = 100000.0;
constexpr double kAlpha = 0.018;
constexpr double kDriveRelative = 0.009;
constexpr double kStartW = 1.05;
constexpr double kStopW = 0.90;
constexpr double kFoldMinimumW = 0.9376059245790054;
constexpr double kFoldMinimumMz = 0.8479420250;
constexpr double kFoldMaximumW = 0.9581605463841563;
constexpr double kFoldMaximumMz = 0.9543639578;
constexpr double kTwoPi = 6.283185307179586476925286766559;

struct MacrospinField {
    bool fail = false;
};

bool evaluate_macrospin_field(
    void *user_context,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const double *magnetization_aos,
    double *effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    auto *field = static_cast<MacrospinField *>(user_context);
    if (field == nullptr || phase_rad == nullptr || magnetization_aos == nullptr ||
        effective_field_aos == nullptr || field->fail) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity, "macrospin field input is unavailable");
        }
        return false;
    }
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        if (!std::isfinite(phase_rad[phase])) {
            if (error_message != nullptr && error_capacity != 0u) {
                std::snprintf(error_message, error_capacity, "macrospin phase is non-finite");
            }
            return false;
        }
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const std::size_t offset = 3u * (phase * spin_count + spin);
            effective_field_aos[offset] = 0.0;
            effective_field_aos[offset + 1u] = 0.0;
            // H_z = 60 kA/m + H_k m_z, with H_k = 40 kA/m.
            effective_field_aos[offset + 2u] =
                60000.0 + 40000.0 * magnetization_aos[offset + 2u];
        }
    }
    return true;
}

std::vector<double> equilibrium_seed(std::size_t phase_count)
{
    std::vector<double> seed(phase_count * 3u, 0.0);
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        seed[3u * phase + 2u] = 1.0;
    }
    return seed;
}

fullmag::fem::fd::ConservativeOrbitPhysicsFingerprint physics_fingerprint()
{
    fullmag::fem::fd::ConservativeOrbitPhysicsFingerprint fingerprint{};
    for (std::size_t index = 0u; index < fingerprint.size(); ++index) {
        fingerprint[index] = static_cast<std::uint8_t>(index + 1u);
    }
    return fingerprint;
}

fullmag::fem::fd::DrivenOrbitProblem make_problem(
    const std::vector<double> &seed,
    const double *reference,
    const double *weight,
    const double *alpha,
    MacrospinField *field)
{
    using namespace fullmag::fem::fd;
    DrivenOrbitProblem problem{};
    problem.spin_count = 1u;
    problem.seed_phase_count = seed.size() / 3u;
    problem.harmonics = 1u;
    problem.phase_samples = 64u;
    problem.validation_samples = 129u;
    problem.output_phase_count = 64u;
    problem.max_iterations = 100u;
    problem.seed_m_aos = seed.data();
    problem.reference_m_aos = reference;
    problem.spin_action_j_s = weight;
    problem.alpha_by_spin = alpha;
    problem.gamma0_m_per_a_s = kGamma0;
    problem.drive_cos_a_per_m_xyz = {kDriveRelative * kHref, 0.0, 0.0};
    problem.drive_sin_a_per_m_xyz = {0.0, kDriveRelative * kHref, 0.0};
    problem.newton_rtol = 1.0e-10;
    problem.llg_residual_rtol = 1.0e-8;
    problem.physics_fingerprint = physics_fingerprint();
    problem.field = DrivenOrbitFieldCallback{field, evaluate_macrospin_field};
    return problem;
}

struct OracleState {
    double x = 0.0;
    double y = 0.0;
    double z = 0.0;
    double residual = 0.0;
};

OracleState rotating_macrospin_oracle(double omega, double z)
{
    const double w = omega / (kGamma0 * kHref);
    const double hz = 0.6 + 0.4 * z;
    const double h = kDriveRelative;
    const double transverse_sq = std::max(0.0, 1.0 - z * z);
    OracleState state{};
    state.x = transverse_sq * (hz - w) / (h * z);
    state.y = -kAlpha * w * transverse_sq / h;
    state.z = z;
    state.residual = transverse_sq *
        ((hz - w) * (hz - w) + kAlpha * kAlpha * w * w * z * z) -
        h * h * z * z;
    return state;
}

double max_oracle_sample_error(const fullmag::fem::fd::DrivenOrbitResult &orbit)
{
    if (orbit.spin_count != 1u || orbit.output_phase_count == 0u ||
        orbit.sampled_m_aos.size() != orbit.output_phase_count * 3u) {
        return INFINITY;
    }
    double mean_z = 0.0;
    for (std::size_t phase = 0u; phase < orbit.output_phase_count; ++phase) {
        mean_z += orbit.sampled_m_aos[3u * phase + 2u];
    }
    mean_z /= static_cast<double>(orbit.output_phase_count);
    const OracleState oracle = rotating_macrospin_oracle(
        orbit.angular_frequency_rad_s, mean_z);
    double maximum_error = 0.0;
    for (std::size_t phase = 0u; phase < orbit.output_phase_count; ++phase) {
        const double tau = kTwoPi * static_cast<double>(phase) /
            static_cast<double>(orbit.output_phase_count);
        const double expected[3] = {
            oracle.x * std::cos(tau) - oracle.y * std::sin(tau),
            oracle.x * std::sin(tau) + oracle.y * std::cos(tau),
            oracle.z,
        };
        for (std::size_t component = 0u; component < 3u; ++component) {
            maximum_error = std::max(maximum_error, std::abs(
                orbit.sampled_m_aos[3u * phase + component] - expected[component]));
        }
    }
    return maximum_error;
}

struct AcceptedPoint {
    fullmag::fem::fd::DrivenOrbitBranchPoint point{};
    double normalized_frequency = 0.0;
    double mean_mz = 0.0;
    double transverse_magnitude = 0.0;
    double oracle_error = 0.0;
};

struct BranchCapture {
    std::vector<AcceptedPoint> points;
    std::vector<fullmag::fem::fd::DrivenOrbitFrequencyFoldBracket> folds;
    bool failed = false;
};

bool check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "driven_orbit_contract: %s\n", message);
    }
    return condition;
}

fullmag::fem::fd::DrivenOrbitBranchDecision capture_point(
    void *user_context,
    const fullmag::fem::fd::DrivenOrbitBranchPoint &point,
    const fullmag::fem::fd::DrivenOrbitResult &orbit,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    using namespace fullmag::fem::fd;
    auto *capture = static_cast<BranchCapture *>(user_context);
    if (capture == nullptr || !orbit.certified || point.point_index != capture->points.size() ||
        orbit.spin_count != 1u || orbit.output_phase_count == 0u ||
        orbit.sampled_m_aos.size() != orbit.output_phase_count * 3u) {
        capture->failed = true;
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity, "accepted macrospin point has an invalid layout or order");
        }
        return DrivenOrbitBranchDecision::callback_error;
    }
    double mean_z = 0.0;
    double transverse_sq = 0.0;
    for (std::size_t phase = 0u; phase < orbit.output_phase_count; ++phase) {
        const double x = orbit.sampled_m_aos[3u * phase];
        const double y = orbit.sampled_m_aos[3u * phase + 1u];
        const double z = orbit.sampled_m_aos[3u * phase + 2u];
        mean_z += z;
        transverse_sq += x * x + y * y;
    }
    mean_z /= static_cast<double>(orbit.output_phase_count);
    transverse_sq /= static_cast<double>(orbit.output_phase_count);
    const double w = orbit.angular_frequency_rad_s / (kGamma0 * kHref);
    const OracleState oracle = rotating_macrospin_oracle(orbit.angular_frequency_rad_s, mean_z);
    AcceptedPoint accepted{};
    accepted.point = point;
    accepted.normalized_frequency = w;
    accepted.mean_mz = mean_z;
    accepted.transverse_magnitude = std::sqrt(transverse_sq);
    accepted.oracle_error = max_oracle_sample_error(orbit);
    capture->points.push_back(accepted);
    if (point.has_frequency_fold_bracket) {
        capture->folds.push_back(point.frequency_fold_bracket);
    }
    if (!std::isfinite(oracle.residual) || std::abs(oracle.residual) > 2.0e-7 ||
        accepted.oracle_error > 2.0e-5 ||
        std::abs(accepted.transverse_magnitude - std::sqrt(1.0 - mean_z * mean_z)) > 2.0e-5 ||
        orbit.projected_residual > 1.0e-10 || orbit.relative_gilbert_residual > 1.0e-8) {
        capture->failed = true;
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity,
                "accepted point disagrees with the independent rotating Gilbert oracle");
        }
        return DrivenOrbitBranchDecision::callback_error;
    }
    if (w <= kStopW && capture->folds.size() >= 2u) {
        return DrivenOrbitBranchDecision::complete_at_point;
    }
    return DrivenOrbitBranchDecision::continue_branch;
}

bool branch_crosses_both_exact_frequency_folds()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 64u;
    constexpr double spin_weight[1] = {3.0e-26};
    constexpr double alpha[1] = {kAlpha};
    const double reference[3] = {0.0, 0.0, 1.0};
    std::vector<double> seed = equilibrium_seed(phase_count);
    MacrospinField field{};
    DrivenOrbitProblem problem = make_problem(seed, reference, spin_weight, alpha, &field);

    constexpr double initial_arc_step = 0.003;
    constexpr double second_step = std::min(
        0.1 * (kStartW - kStopW),
        0.1 * kStartW * initial_arc_step);
    DrivenOrbitBranchPolicy policy{};
    policy.first_frequency_rad_s = kStartW * kGamma0 * kHref;
    policy.second_frequency_rad_s = (kStartW - second_step) * kGamma0 * kHref;
    policy.drive_ramp_steps = 16u;
    policy.initial_arc_step = initial_arc_step;
    policy.min_arc_step = 1.0e-5;
    policy.max_arc_step = initial_arc_step;
    policy.max_steps = 800u;

    BranchCapture capture{};
    DrivenOrbitBranchCallbacks callbacks{};
    callbacks.user_context = &capture;
    callbacks.on_certified_point = capture_point;
    const DrivenOrbitBranchResult branch = continue_driven_orbit_branch(
        problem, policy, callbacks);

    bool passed = true;
    passed &= check(!capture.failed, "every published branch point must match the independent macrospin oracle");
    passed &= check(branch.status == DrivenOrbitBranchStatus::completed,
        branch.message[0] != '\0' ? branch.message.data() : "branch must complete at the requested frequency crossing");
    passed &= check(branch.has_certified_point && branch.accepted_point_count == capture.points.size(),
        "branch status counts must match the ordered synchronous callback payloads");
    passed &= check(capture.points.size() > 400u,
        "small arclength steps must resolve the complete folded response branch");
    passed &= check(branch.accepted_palc_step_count + 2u == branch.accepted_point_count,
        "branch must publish both fixed-frequency anchors before PALC correctors");
    passed &= check(branch.frequency_fold_brackets.size() == 2u && capture.folds.size() == 2u,
        "the response branch must bracket both frequency folds");
    passed &= check(capture.points.front().point.kind == DrivenOrbitPointKind::first_fixed_frequency_anchor &&
                    capture.points.front().point.point_index == 0u,
        "first accepted point must be the full-drive off-resonant anchor");
    passed &= check(capture.points.size() > 1u &&
                    capture.points[1].point.kind == DrivenOrbitPointKind::second_fixed_frequency_anchor &&
                    capture.points[1].normalized_frequency < capture.points[0].normalized_frequency,
        "second fixed-frequency anchor must inherit the requested descending sweep direction");
    passed &= check(capture.points.back().normalized_frequency <= kStopW,
        "completion must occur only after a certified point crosses the requested stop frequency");

    if (capture.folds.size() == 2u && capture.points.size() > 2u) {
        const auto verify_fold = [&](std::size_t index, DrivenOrbitFoldKind kind,
                                     double expected_w, double expected_mz) {
            const auto &fold = capture.folds[index];
            bool fold_ok = true;
            fold_ok &= check(fold.kind == kind, index == 0u
                ? "first fold direction must be a local frequency minimum"
                : "second fold direction must be a local frequency maximum");
            fold_ok &= check(fold.left_point_index < fold.turning_point_index &&
                             fold.turning_point_index < fold.right_point_index &&
                             fold.right_point_index < capture.points.size(),
                "fold bracket indices must preserve accepted branch order");
            fold_ok &= check(fold.arclength_upper > fold.arclength_lower &&
                             fold.arclength_upper - fold.arclength_lower <= 0.007,
                "fold must be bracketed over the adjacent small arclength intervals");
            fold_ok &= check(fold.frequency_lower_rad_s <= expected_w * kGamma0 * kHref * 1.001 &&
                             fold.frequency_upper_rad_s >= expected_w * kGamma0 * kHref * 0.999,
                "sampled fold frequency envelope must tightly bracket the analytic turning point");
            const auto &turn = capture.points[fold.turning_point_index];
            fold_ok &= check(std::abs(turn.normalized_frequency - expected_w) < 0.001,
                "PALC turning sample frequency must agree with the exact macrospin fold");
            fold_ok &= check(std::abs(turn.mean_mz - expected_mz) < 0.02,
                "PALC turning sample mean magnetization must agree with the exact macrospin fold");
            return fold_ok;
        };
        passed &= verify_fold(0u, DrivenOrbitFoldKind::local_minimum,
                              kFoldMinimumW, kFoldMinimumMz);
        passed &= verify_fold(1u, DrivenOrbitFoldKind::local_maximum,
                              kFoldMaximumW, kFoldMaximumMz);
    }
    return passed;
}

bool fixed_frequency_macrospin_has_full_gilbert_residual()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 64u;
    constexpr double spin_weight[1] = {3.0e-26};
    constexpr double alpha[1] = {kAlpha};
    const double reference[3] = {0.0, 0.0, 1.0};
    std::vector<double> seed = equilibrium_seed(phase_count);
    MacrospinField field{};
    DrivenOrbitProblem problem = make_problem(seed, reference, spin_weight, alpha, &field);
    DrivenOrbitResult orbit{};
    char error[512]{};
    const DrivenOrbitStatus status = solve_driven_orbit_at_frequency(
        problem, kStartW * kGamma0 * kHref, 1.0, &orbit, error, sizeof(error));
    bool passed = true;
    passed &= check(status == DrivenOrbitStatus::success, error);
    passed &= check(orbit.certified, "fixed-frequency solution must be certified");
    passed &= check(orbit.phase_samples == 64u && orbit.validation_samples == 129u &&
                    orbit.output_phase_count == 64u,
        "AFT, dense validation, and output phase counts must remain separate");
    passed &= check(orbit.q_coefficients_aos.size() == 6u,
        "K=1 solution must use the 2A sqrt(2)-normalized real Fourier layout");
    passed &= check(orbit.relative_gilbert_residual < problem.llg_residual_rtol,
        "fixed-frequency result must pass independent dense full-vector Gilbert validation");
    passed &= check(max_oracle_sample_error(orbit) < 2.0e-5,
        "phase-locked orbit must match the analytic rotating macrospin solution");
    return passed;
}

bool nonpositive_damping_is_rejected()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 8u;
    constexpr double spin_weight[1] = {1.0};
    constexpr double alpha[1] = {0.0};
    const double reference[3] = {0.0, 0.0, 1.0};
    std::vector<double> seed = equilibrium_seed(phase_count);
    MacrospinField field{};
    DrivenOrbitProblem problem = make_problem(seed, reference, spin_weight, alpha, &field);
    DrivenOrbitResult orbit{};
    char error[512]{};
    const DrivenOrbitStatus status = solve_driven_orbit_at_frequency(
        problem, kStartW * kGamma0 * kHref, 1.0, &orbit, error, sizeof(error));
    return check(status == DrivenOrbitStatus::invalid_input,
        "2B must reject a sample whose active spins all have zero Gilbert damping");
}

} // namespace

int main()
{
    bool passed = true;
    passed &= fixed_frequency_macrospin_has_full_gilbert_residual();
    passed &= nonpositive_damping_is_rejected();
    passed &= branch_crosses_both_exact_frequency_folds();
    if (!passed) return 1;
    std::puts("driven_orbit_contract: 2B Gilbert macrospin and two PALC folds passed");
    return 0;
}
