#include "cpu/frequency_domain/nonlinear/driven_orbit.hpp"
#include "src/frequency_domain/driven_branch.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <limits>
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
    std::size_t missing_component_phases = 0u;
    std::size_t calls = 0u;
    double transverse_field = 0.0;
    std::size_t validation_phases = 0u;
    double validation_transverse_field = 0.0;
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
    ++field->calls;
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        if (!std::isfinite(phase_rad[phase])) {
            if (error_message != nullptr && error_capacity != 0u) {
                std::snprintf(error_message, error_capacity, "macrospin phase is non-finite");
            }
            return false;
        }
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const std::size_t offset = 3u * (phase * spin_count + spin);
            if (phase_count != field->missing_component_phases) {
                effective_field_aos[offset] = field->transverse_field +
                    (phase_count == field->validation_phases ? field->validation_transverse_field : 0.0);
            }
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

bool zero_rf_ramp_checks_equilibrium_without_dividing_by_the_torque()
{
    using namespace fullmag::fem::fd;
    constexpr double weight[] = {3.0e-26};
    constexpr double alpha[] = {kAlpha};
    constexpr double reference[] = {0.0, 0.0, 1.0};
    const auto seed = equilibrium_seed(64u);
    MacrospinField field{};
    auto problem = make_problem(seed, reference, weight, alpha, &field);
    const double omega = kStartW * kGamma0 * kHref;
    DrivenOrbitResult orbit{};
    char error[512]{};

    // A transverse solve error on the independent grid is tiny compared to
    // H_z. Dividing by the torque itself would report exactly one at rest.
    field.validation_phases = problem.validation_samples;
    field.validation_transverse_field = 2.0e-9;
    const auto static_status = solve_driven_orbit_at_frequency(
        problem, omega, 0.0, &orbit, error, sizeof(error));
    bool ok = check(static_status == DrivenOrbitStatus::success, error);
    ok &= check(orbit.certified && field.calls == 2u &&
                std::abs(orbit.relative_gilbert_residual / 2.0e-14 - 1.0) < 1.0e-12,
                "zero-drive equilibrium must retain the small nonzero torque certificate");

    field.validation_transverse_field = 1.0;
    const auto unbalanced = solve_driven_orbit_at_frequency(
        problem, omega, 0.0, &orbit, error, sizeof(error));
    ok &= check(unbalanced != DrivenOrbitStatus::success && !orbit.certified,
                "a projected equilibrium with a resolvable dense torque must fail");

    // A global action-weighted equilibrium criterion alone would accept
    // this same bad field when it acts on only a tiny volume.
    {
        constexpr double weights[] = {3.e-26, 3.e-50};
        constexpr double dampings[] = {kAlpha, kAlpha};
        constexpr double poles[] = {0., 0., 1., 0., 0., 1.};
        const auto pair_seed = equilibrium_seed(2u * 64u);
        auto pair = make_problem(pair_seed, poles, weights, dampings, &field);
        pair.spin_count = 2u;
        pair.seed_phase_count = 64u;
        pair.field.evaluate_batch = [](
            void *ctx, std::size_t count, std::size_t n, const double *t, const double *m,
            double *h, char *message, std::size_t capacity) noexcept {
            if (n != 2u || !evaluate_macrospin_field(ctx, count, n, t, m, h, message, capacity)) {
                return false;
            }
            for (std::size_t i = 0; i < count; ++i) h[6u * i] = 0.0;
            return true;
        };
        const auto bad_pair = solve_driven_orbit_at_frequency(
            pair, omega, 0.0, &orbit, error, sizeof(error));
        ok &= check(bad_pair != DrivenOrbitStatus::success && !orbit.certified,
                    "an unbalanced light site must not be used as an RF ramp anchor");
    }

    // A genuine static tilt needs a correction. For H_z = 60 kA/m +
    // 40 kA/m m_z the final state must align with the self-consistent field.
    field.validation_transverse_field = 0.0;
    field.transverse_field = 300.0;
    const auto tilted = solve_driven_orbit_at_frequency(
        problem, omega, 0.0, &orbit, error, sizeof(error));
    ok &= check(tilted == DrivenOrbitStatus::success, error);
    if (!check(orbit.certified && orbit.sampled_m_aos.size() == 3u * problem.output_phase_count,
               "static ramp must reach the tilted-field equilibrium")) return false;
    for (std::size_t phase = 0u; phase < orbit.output_phase_count; ++phase) {
        const double *m = orbit.sampled_m_aos.data() + 3u * phase;
        ok &= check(m[0] > 0.0029 && m[0] < 0.0031 && std::abs(m[1]) < 1.0e-11 &&
                    std::abs(300.0 * m[2] - (60000.0 + 40000.0 * m[2]) * m[0]) < 1.0e-6,
                    "the zero-drive solution must be stationary and torque-free at every phase");
    }
    return ok;
}

bool weak_resolvable_rf_is_not_lost_to_an_absolute_newton_tolerance()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 64u;
    constexpr double spin_weight[1] = {3.0e-26};
    constexpr double alpha[1] = {kAlpha};
    constexpr double drive_a_per_m = 1.0e-7;
    constexpr double normalized_frequency = kStartW;
    const double reference[3] = {0.0, 0.0, 1.0};
    std::vector<double> seed = equilibrium_seed(phase_count);
    MacrospinField field{};
    DrivenOrbitProblem problem = make_problem(seed, reference, spin_weight, alpha, &field);
    problem.drive_cos_a_per_m_xyz = {drive_a_per_m, 0.0, 0.0};
    problem.drive_sin_a_per_m_xyz = {0.0, drive_a_per_m, 0.0};

    DrivenOrbitResult orbit{};
    char error[512]{};
    const DrivenOrbitStatus status = solve_driven_orbit_at_frequency(
        problem, normalized_frequency * kGamma0 * kHref, 1.0,
        &orbit, error, sizeof(error));
    double transverse_rms_sq = 0.0;
    if (orbit.sampled_m_aos.size() == phase_count * 3u) {
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            const double x = orbit.sampled_m_aos[3u * phase];
            const double y = orbit.sampled_m_aos[3u * phase + 1u];
            transverse_rms_sq += x * x + y * y;
        }
        transverse_rms_sq /= static_cast<double>(phase_count);
    }
    const double transverse_rms = std::sqrt(transverse_rms_sq);
    const double normalized_drive = drive_a_per_m / kHref;
    const double expected_linear_response = normalized_drive /
        std::hypot(1.0 - normalized_frequency, kAlpha * normalized_frequency);
    bool passed = true;
    passed &= check(status == DrivenOrbitStatus::success, error);
    passed &= check(orbit.certified &&
                    orbit.relative_gilbert_residual <= problem.llg_residual_rtol,
        "weak but resolved RF response must pass the independently weighted Gilbert certificate");
    passed &= check(expected_linear_response > 1.0e-12,
        "the weak-drive oracle must remain above FP64 resolution");
    passed &= check(std::abs(transverse_rms / expected_linear_response - 1.0) < 1.0e-3,
        "Newton must correct the equilibrium seed to the weak-drive macrospin response");
    return passed;
}

bool near_antipode_newton_stays_inside_the_chart(bool phase_local)
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phases = 64u;
    constexpr double spin_weight[1] = {3.0e-26};
    constexpr double alpha[1] = {kAlpha};
    const double reference[3] = {0.0, 0.0, 1.0};
    constexpr double distance = 0.005;
    const double hz = 60000.0 - 40000.0 * std::cos(distance);
    const double drive = kAlpha * hz * std::sin(distance);
    // For m rotating at gamma0*Hz, h_RF=alpha*Hz*(z cross m) cancels
    // damping exactly. Offset the cone to require a Newton correction.
    constexpr double seed_distance = distance + 3e-5;
    std::vector<double> seed(3u * phases);
    for (std::size_t j = 0u; j < phases; ++j) {
        const double t = kTwoPi * static_cast<double>(j) / static_cast<double>(phases);
        seed[3u * j] = std::sin(seed_distance) * std::cos(t);
        seed[3u * j + 1u] = std::sin(seed_distance) * std::sin(t);
        seed[3u * j + 2u] = -std::cos(seed_distance);
    }
    MacrospinField field{};
    DrivenOrbitProblem problem = make_problem(seed, reference, spin_weight, alpha, &field);
    problem.field_is_phase_local = phase_local;
    problem.drive_cos_a_per_m_xyz = {0.0, drive, 0.0};
    problem.drive_sin_a_per_m_xyz = {-drive, 0.0, 0.0};
    DrivenOrbitResult orbit{};
    char error[512]{};
    const auto status = solve_driven_orbit_at_frequency(
        problem, kGamma0 * hz, 1.0, &orbit, error, sizeof(error));
    return check(status == DrivenOrbitStatus::success, error) &&
        check(orbit.certified && field.calls > 2u && orbit.sampled_m_aos.size() == 3u * phases,
              "an offset southern seed must converge through the dense corrector") &&
        check(std::abs(orbit.sampled_m_aos[0] - std::sin(distance)) < 1e-9 &&
              std::abs(orbit.sampled_m_aos[1]) < 1e-9 &&
              std::abs(orbit.sampled_m_aos[2] + std::cos(distance)) < 1e-11,
              "the southern cone must agree with the exact forced Gilbert solution");
}

bool longitudinal_rf_with_zero_torque_is_a_valid_stationary_response()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 32u;
    constexpr double spin_weight[1] = {3.0e-26};
    constexpr double alpha[1] = {kAlpha};
    const double reference[3] = {0.0, 0.0, 1.0 - 5.0e-11};
    std::vector<double> seed = equilibrium_seed(phase_count);
    MacrospinField field{};
    DrivenOrbitProblem problem = make_problem(seed, reference, spin_weight, alpha, &field);
    problem.drive_cos_a_per_m_xyz = {0.0, 0.0, 500.0};
    problem.drive_sin_a_per_m_xyz = {0.0, 0.0, 0.0};

    DrivenOrbitResult orbit{};
    char error[512]{};
    const DrivenOrbitStatus status = solve_driven_orbit_at_frequency(
        problem, kStartW * kGamma0 * kHref, 1.0,
        &orbit, error, sizeof(error));
    bool passed = true;
    passed &= check(status == DrivenOrbitStatus::success, error);
    passed &= check(orbit.certified && orbit.relative_gilbert_residual == 0.0,
        "a torque-free longitudinal RF field must not create a spurious relative residual");
    passed &= check(field.calls == 2u,
        "an unchanged seed needs one projected field and one independent dense field");
    const std::size_t output_count = problem.output_phase_count;
    passed &= check(orbit.output_phase_count == output_count &&
                    orbit.sampled_m_aos.size() == output_count * 3u,
        "the stationary longitudinal response must retain the requested output grid");
    if (orbit.sampled_m_aos.size() == output_count * 3u) {
        for (std::size_t phase = 0u; phase < output_count; ++phase) {
            passed &= check(std::abs(orbit.sampled_m_aos[3u * phase]) <= 1.0e-14 &&
                            std::abs(orbit.sampled_m_aos[3u * phase + 1u]) <= 1.0e-14 &&
                            std::abs(orbit.sampled_m_aos[3u * phase + 2u] - 1.0) <= 1.0e-14,
                "longitudinal RF must preserve the aligned stationary magnetization");
        }
    }
    for (std::size_t missing : {problem.phase_samples, problem.validation_samples}) {
        field.missing_component_phases = missing;
        const auto bad = solve_driven_orbit_at_frequency(
            problem, kStartW * kGamma0 * kHref, 1.0, &orbit, error, sizeof(error));
        passed &= check(bad != DrivenOrbitStatus::success && !orbit.certified &&
                        std::strstr(error, "non-finite") != nullptr,
                        "an unwritten field component cannot certify a stationary trajectory");
    }
    return passed;
}

bool increasing_branch_keeps_one_frequency_metric()
{
    using namespace fullmag::fem::fd;
    constexpr double weight[] = {3e-26};
    constexpr double alpha[] = {kAlpha};
    constexpr double reference[] = {0.0, 0.0, 1.0};
    const auto seed = equilibrium_seed(32u);
    MacrospinField field{};
    auto problem = make_problem(seed, reference, weight, alpha, &field);
    problem.drive_cos_a_per_m_xyz = {0.0, 0.0, 500.0};
    problem.drive_sin_a_per_m_xyz = {};
    // Exactly torque-free. The whole pseudo-arclength is a frequency
    // increment on this branch, even above both starting frequencies.
    constexpr double scale = 0x1p34;
    constexpr double step = 0.125;
    char error[512]{};
    DrivenOrbitResult first, second, third, fourth;
    auto fixed = [&](double w, DrivenOrbitResult &out) {
        return check(solve_driven_orbit_at_frequency(
            problem, w, 1.0, &out, error, sizeof(error)) == DrivenOrbitStatus::success, error);
    };
    if (!fixed((1.0 - step) * scale, first)) return false;
    // The second fixed solve starts from the published output, which
    // need not have the same number of phases as the initial seed.
    problem.seed_m_aos = first.sampled_m_aos.data();
    problem.seed_phase_count = first.output_phase_count;
    if (!fixed(scale, second)) return false;
    auto advance = [&](const DrivenOrbitResult &left, const DrivenOrbitResult &right,
                       DrivenOrbitResult &out) {
        return correct_driven_orbit_palc(problem, left, right, step, &out, error, sizeof(error));
    };
    if (!check(advance(first, second, third) == DrivenOrbitStatus::success, error) ||
        !check(advance(second, third, fourth) == DrivenOrbitStatus::success, error)) return false;
    bool ok = check(third.frequency_scale_rad_s == scale &&
                    fourth.frequency_scale_rad_s == scale &&
                    std::abs(third.angular_frequency_rad_s / scale - 1.125) < 1e-12 &&
                    std::abs(fourth.angular_frequency_rad_s / scale - 1.25) < 1e-12,
                    "increasing PALC must retain the starting frequency metric");
    std::printf("driven_orbit_contract: increasing PALC omega4/omega_ref=%.16g\n",
                fourth.angular_frequency_rad_s / scale);

    // The torque-free orbit cannot move by less than a frequency ULP.
    // Even a positive rounded increment can miss the requested step badly.
    for (double ds : {0x1p-80, 1.25e-15, 0x1p-22}) {
        DrivenOrbitResult candidate{};
        const auto status = correct_driven_orbit_palc(
            problem, first, second, ds, &candidate, error, sizeof(error));
        const double progress = (candidate.angular_frequency_rad_s - scale) / scale;
        std::printf("driven_orbit_contract: ds=%.9g projected=%.9g certified=%d\n",
                    ds, progress, static_cast<int>(candidate.certified));
        if (ds == 0x1p-22) {
            ok &= check(status == DrivenOrbitStatus::success && candidate.certified && progress == ds,
                        "an exactly representable small PALC step must remain valid");
        } else {
            ok &= check(status != DrivenOrbitStatus::success && !candidate.certified,
                        "an unresolved PALC step cannot certify another driven point");
        }
    }

    auto invalid = [&](const DrivenOrbitResult &bad) {
        DrivenOrbitResult out;
        const auto calls = field.calls;
        return advance(bad, second, out) == DrivenOrbitStatus::invalid_input &&
            !out.certified && field.calls == calls;
    };
    auto bad = first;
    bad.frequency_scale_rad_s = std::numeric_limits<double>::quiet_NaN();
    ok &= check(invalid(bad), "a non-finite anchor scale invalidates PALC");
    bad = first;
    bad.projected_residual = 2.0 * problem.newton_rtol;
    ok &= check(invalid(bad), "an out-of-tolerance anchor cannot seed PALC");
    bad = first;
    bad.relative_gilbert_residual = -1.0;
    ok &= check(invalid(bad), "a negative Gilbert certificate cannot seed PALC");
    bad = first;
    bad.tangent_frame_xyz[0] *= -1.0;
    ok &= check(invalid(bad), "PALC coefficients must use the current tangent frame");
    bad = first;
    bad.sampled_m_aos[2] = 0.0;
    ok &= check(invalid(bad), "a non-unit anchor sample invalidates PALC");
    return ok;
}

bool retry_attempts_the_configured_minimum_step()
{
    using namespace fullmag::fem::fd;
    constexpr double weight[] = {3e-26};
    constexpr double alpha[] = {kAlpha};
    constexpr double reference[] = {0.0, 0.0, 1.0};
    constexpr double scale = 0x1p34;
    const auto seed = equilibrium_seed(32u);
    MacrospinField field{};
    auto problem = make_problem(seed, reference, weight, alpha, &field);
    problem.drive_cos_a_per_m_xyz = {0.0, 0.0, 500.0};
    problem.drive_sin_a_per_m_xyz = {};
    DrivenOrbitBranchCallbacks callbacks{};
    callbacks.on_certified_point = [](
        void *, const DrivenOrbitBranchPoint &point, const DrivenOrbitResult &,
        char *, std::size_t) noexcept {
        return point.point_index == 2u ? DrivenOrbitBranchDecision::complete_at_point
                                      : DrivenOrbitBranchDecision::continue_branch;
    };
    DrivenOrbitBranchPolicy policy{};
    policy.drive_ramp_steps = 1u;
    policy.max_steps = 1u;
    policy.first_frequency_rad_s = scale;
    policy.second_frequency_rad_s = 0.875 * scale;
    policy.initial_arc_step = 1.0;
    policy.max_arc_step = 1.0;
    // The full predictor has negative frequency. A half step would lie
    // below the user minimum, but that minimum itself is an exact solution.
    policy.min_arc_step = 0.75;
    const auto recovered = continue_driven_orbit_branch(problem, policy, callbacks);
    std::printf("driven_orbit_contract: minimum retry count=%zu points=%zu final_omega/omega_ref=%.16g\n",
                recovered.retry_count, recovered.accepted_point_count,
                recovered.last_angular_frequency_rad_s / scale);
    bool ok = check(recovered.status == DrivenOrbitBranchStatus::completed &&
                    recovered.retry_count == 1u && recovered.accepted_point_count == 3u &&
                    recovered.accepted_palc_step_count == 1u &&
                    recovered.last_accepted_arc_step == policy.min_arc_step &&
                    recovered.last_angular_frequency_rad_s == 0.125 * scale,
                    "an admissible minimum step must be tried when halving would skip it");
    policy.min_arc_step = policy.initial_arc_step;
    const auto at_minimum = continue_driven_orbit_branch(problem, policy, callbacks);
    ok &= check(at_minimum.status == DrivenOrbitBranchStatus::incomplete &&
                at_minimum.accepted_point_count == 2u && at_minimum.retry_count == 0u,
                "a failed minimum step must stop without publishing or retrying it");
    return ok;
}

bool phase_local_jacobian_matches_full_differences()
{
    using namespace fullmag::fem::fd;
    // Two coupled spins, different damping, elliptic drive, and a
    // longitudinal RF component excite harmonics beyond the fundamental.
    constexpr std::size_t spins = 2u, phases = 64u;
    constexpr double weights[] = {2e-26, 3e-26};
    constexpr double alpha[] = {0.0, 0.055};
    constexpr double reference[] = {0.0, 0.0, 1.0, 0.0, 0.0, 1.0};
    auto seed = equilibrium_seed(spins * phases);
    MacrospinField field{};
    auto problem = make_problem(seed, reference, weights, alpha, &field);
    problem.spin_count = spins;
    problem.seed_phase_count = phases;
    problem.harmonics = 5u;
    problem.drive_cos_a_per_m_xyz = {850.0, 60.0, 220.0};
    problem.drive_sin_a_per_m_xyz = {-20.0, 500.0, 0.0};
    problem.field.evaluate_batch = [](
        void *ctx, std::size_t count, std::size_t n, const double *t, const double *m,
        double *h, char *error, std::size_t capacity) noexcept {
        if (n != 2u || !evaluate_macrospin_field(ctx, count, n, t, m, h, error, capacity)) {
            return false;
        }
        // Symmetric pair energy with unequal spin-action weights.
        for (std::size_t i = 0; i < count; ++i) {
            for (std::size_t axis = 0; axis < 3u; ++axis) {
                const auto j = 6u * i + axis;
                const double difference = m[j + 3u] - m[j];
                h[j] += 3000.0 * difference;
                h[j + 3u] -= 2000.0 * difference;
            }
            // The test callback is local in phase, but its derivative
            // also depends explicitly on phase through a modulated axis field.
            h[6u * i + 5u] += 200.0 * std::cos(t[i]) * m[6u * i + 5u] - 10000.0;
        }
        return true;
    };
    char error[512]{};
    using Branch = std::array<DrivenOrbitResult, 3>;
    auto trace = [&](bool local, Branch &out) {
        field.calls = 0u;
        problem.field_is_phase_local = local;
        for (std::size_t i = 0; i < 2u; ++i) {
            const double omega = (1.3 - 0.01 * i) * kGamma0 * kHref;
            if (!check(solve_driven_orbit_at_frequency(
                    problem, omega, 1.0, &out[i], error, sizeof(error)) ==
                        DrivenOrbitStatus::success, error)) return false;
        }
        return check(correct_driven_orbit_palc(
            problem, out[0], out[1], 0.003, &out[2], error, sizeof(error)) ==
                DrivenOrbitStatus::success, error);
    };
    Branch direct, local;
    if (!trace(false, direct)) return false;
    const auto calls = field.calls;
    if (!trace(true, local)) return false;
    std::printf("driven_orbit_contract: K=5 field batches full=%zu phase-local=%zu\n",
                calls, field.calls);
    bool ok = check(field.calls > 0u && field.calls * 4u < calls,
                    "phase-local columns must avoid separate FEM batches for every harmonic");
    double higher_mode = 0.0;
    double delta = 0.0;
    for (std::size_t k = 0u; k < direct.size(); ++k) {
        const auto &a = direct[k];
        const auto &b = local[k];
        if (!check(a.certified && b.certified &&
                   a.q_coefficients_aos.size() == 44u && b.q_coefficients_aos.size() == 44u &&
                   a.sampled_m_aos.size() == 6u * phases && b.sampled_m_aos.size() == 6u * phases,
                   "both correctors must certify the complete two-spin trajectory")) return false;
        delta = std::max(delta, std::abs(b.angular_frequency_rad_s / a.angular_frequency_rad_s - 1.0));
        for (std::size_t j = 0; j < a.q_coefficients_aos.size(); ++j) {
            const double v = a.q_coefficients_aos[j];
            if (j >= 12u) higher_mode = std::max(higher_mode, std::abs(v));
            delta = std::max(delta, std::abs(v - b.q_coefficients_aos[j]));
        }
        for (std::size_t j = 0; j < a.sampled_m_aos.size(); ++j) {
            delta = std::max(delta, std::abs(a.sampled_m_aos[j] - b.sampled_m_aos[j]));
        }
    }
    ok &= check(higher_mode > 1e-7 && delta < 1e-9,
                "phase-local and full Jacobians must recover the same harmonics and PALC point");
    return ok;
}

bool small_volume_cannot_hide_local_fourfold_error()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phases = 64u;
    constexpr double weights[] = {3.e-26, 3.e-50};
    constexpr double alpha[] = {kAlpha, kAlpha};
    constexpr double reference[] = {0., 0., 1., 0., 0., 1.};
    const double omega = kStartW * kGamma0 * kHref;
    // The rotating-frame solution with no fourfold term exactly solves
    // K=1 even when that term is added on just the second spin.
    const auto start = rotating_macrospin_oracle(omega, 0.9881142186670756);
    std::vector<double> seed(6u * phases);
    for (std::size_t i = 0u; i < phases; ++i) {
        const double t = kTwoPi * static_cast<double>(i) / static_cast<double>(phases);
        for (std::size_t spin = 0u; spin < 2u; ++spin) {
            const auto o = 6u * i + 3u * spin;
            seed[o] = start.x * std::cos(t) - start.y * std::sin(t);
            seed[o + 1u] = start.y * std::cos(t) + start.x * std::sin(t);
            seed[o + 2u] = start.z;
        }
    }
    MacrospinField field{};
    auto problem = make_problem(seed, reference, weights, alpha, &field);
    problem.spin_count = 2u;
    problem.seed_phase_count = phases;
    problem.field.evaluate_batch = [](
        void *ctx, std::size_t count, std::size_t n, const double *t, const double *m,
        double *h, char *error, std::size_t capacity) noexcept {
        if (n != 2u || !evaluate_macrospin_field(ctx, count, n, t, m, h, error, capacity)) {
            return false;
        }
        // Static potential -H_ref Re[(m_x + i m_y)^4].
        for (std::size_t i = 0u; i < count; ++i) {
            const auto o = 6u * i + 3u;
            const double x = m[o], y = m[o + 1u];
            h[o] += 4.0 * kHref * x * (x * x - 3.0 * y * y);
            h[o + 1u] += 4.0 * kHref * y * (y * y - 3.0 * x * x);
        }
        return true;
    };
    DrivenOrbitResult orbit{};
    char error[512]{};
    const auto status = solve_driven_orbit_at_frequency(
        problem, omega, 1.0, &orbit, error, sizeof(error));
    return check(status == DrivenOrbitStatus::residual_rejected &&
                     !orbit.certified && orbit.projected_residual < 1.e-10 &&
                     orbit.relative_gilbert_residual > 0.06,
                 "a tiny magnetic volume hid a local fourfold Gilbert defect");
}

bool plateau_step_still_brackets_palc_frequency_fold()
{
    using namespace fullmag::fem::fd;
    constexpr double weight[] = {1.0};
    constexpr double alpha[] = {kAlpha};
    constexpr double reference[] = {0.0, 0.0, 1.0};
    const auto seed = equilibrium_seed(8u);
    MacrospinField field{};
    auto problem = make_problem(seed, reference, weight, alpha, &field);
    problem.phase_samples = 8u;
    problem.validation_samples = 17u;
    problem.output_phase_count = 8u;

    DrivenOrbitBranchPolicy policy{};
    policy.first_frequency_rad_s = 10.0;
    policy.second_frequency_rad_s = 9.0;
    policy.drive_ramp_steps = 1u;
    policy.initial_arc_step = 0.1;
    policy.min_arc_step = 0.01;
    policy.max_arc_step = 0.2;
    policy.max_steps = 5u;

    std::size_t palc_calls = 0u;
    const std::array<double, 2> palc_frequencies{9.0, 9.5};
    std::vector<DrivenOrbitBranchPoint> published;
    DrivenOrbitBranchCallbacks callbacks{};
    callbacks.user_context = &published;
    callbacks.on_certified_point = [](
        void *ctx, const DrivenOrbitBranchPoint &point, const DrivenOrbitResult &,
        char *, std::size_t) noexcept {
        auto *out = static_cast<std::vector<DrivenOrbitBranchPoint> *>(ctx);
        out->push_back(point);
        return point.point_index == 3u
            ? DrivenOrbitBranchDecision::complete_at_point
            : DrivenOrbitBranchDecision::continue_branch;
    };

    const auto make_orbit = [&](double omega, double drive_scale) {
        DrivenOrbitResult orbit{};
        orbit.certified = true;
        orbit.spin_count = 1u;
        orbit.harmonics = 1u;
        orbit.phase_samples = 8u;
        orbit.validation_samples = 17u;
        orbit.output_phase_count = 8u;
        orbit.angular_frequency_rad_s = omega;
        orbit.frequency_scale_rad_s = 10.0;
        orbit.drive_scale = drive_scale;
        orbit.q_coefficients_aos.assign(6u, 0.0);
        orbit.sampled_m_aos = seed;
        return orbit;
    };

    const auto branch = driven_branch::run(
        problem, policy, callbacks,
        [](const DrivenOrbitProblem &in, DrivenOrbitProblem *out, char *, std::size_t) noexcept {
            *out = in;
            return true;
        },
        [&](const DrivenOrbitProblem &, double omega, double drive_scale,
            DrivenOrbitResult *out, char *, std::size_t) noexcept {
            *out = make_orbit(omega, drive_scale);
            return DrivenOrbitStatus::success;
        },
        [&](const DrivenOrbitProblem &, const DrivenOrbitResult &, const DrivenOrbitResult &,
            double, DrivenOrbitResult *out, char *, std::size_t) noexcept {
            const double omega = palc_calls < palc_frequencies.size()
                ? palc_frequencies[palc_calls] : 9.5;
            ++palc_calls;
            *out = make_orbit(omega, 1.0);
            return DrivenOrbitStatus::success;
        });

    bool ok = check(branch.status == DrivenOrbitBranchStatus::completed,
                    "plateau fold test branch must complete cleanly");
    ok &= check(branch.frequency_fold_brackets.size() == 1u,
                "an exact zero-delta plateau step must not suppress the frequency fold bracket");
    if (branch.frequency_fold_brackets.size() == 1u) {
        const auto &fold = branch.frequency_fold_brackets.front();
        ok &= check(fold.kind == DrivenOrbitFoldKind::local_minimum,
                    "descending-plateau-ascending turn must report a local minimum");
        ok &= check(fold.left_point_index == 0u &&
                        fold.turning_point_index == 2u &&
                        fold.right_point_index == 3u,
                    "plateau fold bracket must span from the pre-plateau point to the post-turn point");
        ok &= check(fold.frequency_lower_rad_s == 9.0 && fold.frequency_upper_rad_s == 10.0,
                    "plateau fold frequency envelope must enclose pre-plateau, plateau, and post-turn frequencies");
    }
    return ok;
}

bool rf_startup_ramp_supports_adaptive_halving_and_abi_limit()
{
    using namespace fullmag::fem::fd;
    constexpr double weight[] = {1.0};
    constexpr double alpha[] = {kAlpha};
    constexpr double reference[] = {0.0, 0.0, 1.0};
    const auto seed = equilibrium_seed(8u);
    MacrospinField field{};
    auto problem = make_problem(seed, reference, weight, alpha, &field);
    problem.phase_samples = 8u;
    problem.validation_samples = 17u;
    problem.output_phase_count = 8u;

    const auto make_orbit = [&](double omega, double drive_scale) {
        DrivenOrbitResult orbit{};
        orbit.certified = true;
        orbit.spin_count = 1u;
        orbit.harmonics = 1u;
        orbit.phase_samples = 8u;
        orbit.validation_samples = 17u;
        orbit.output_phase_count = 8u;
        orbit.angular_frequency_rad_s = omega;
        orbit.frequency_scale_rad_s = 10.0;
        orbit.drive_scale = drive_scale;
        orbit.q_coefficients_aos.assign(6u, 0.0);
        orbit.sampled_m_aos = seed;
        return orbit;
    };

    DrivenOrbitBranchCallbacks callbacks{};
    callbacks.on_certified_point = [](
        void *, const DrivenOrbitBranchPoint &point, const DrivenOrbitResult &,
        char *, std::size_t) noexcept {
        return point.point_index == 1u
            ? DrivenOrbitBranchDecision::complete_at_point
            : DrivenOrbitBranchDecision::continue_branch;
    };

    // 1. Align drive_ramp_steps limit with C ABI (allow > 200 up to 10000).
    DrivenOrbitBranchPolicy large_ramp{};
    large_ramp.first_frequency_rad_s = 10.0;
    large_ramp.second_frequency_rad_s = 9.0;
    large_ramp.drive_ramp_steps = 250u;
    large_ramp.initial_arc_step = 0.1;
    large_ramp.min_arc_step = 0.01;
    large_ramp.max_arc_step = 0.2;
    large_ramp.max_steps = 2u;
    const auto large_branch = driven_branch::run(
        problem, large_ramp, callbacks,
        [](const DrivenOrbitProblem &in, DrivenOrbitProblem *out, char *, std::size_t) noexcept {
            *out = in;
            return true;
        },
        [&](const DrivenOrbitProblem &, double omega, double drive_scale,
            DrivenOrbitResult *out, char *, std::size_t) noexcept {
            *out = make_orbit(omega, drive_scale);
            return DrivenOrbitStatus::success;
        },
        [&](const DrivenOrbitProblem &, const DrivenOrbitResult &, const DrivenOrbitResult &,
            double, DrivenOrbitResult *out, char *, std::size_t) noexcept {
            *out = make_orbit(8.5, 1.0);
            return DrivenOrbitStatus::success;
        });
    bool ok = check(large_branch.status == DrivenOrbitBranchStatus::completed,
                    "drive_ramp_steps between 201 and 10000 must be accepted consistently with C ABI");

    // 2. Adaptive step-halving when a full ramp increment fails retryably.
    DrivenOrbitBranchPolicy adaptive_ramp = large_ramp;
    adaptive_ramp.drive_ramp_steps = 2u;
    double last_accepted_scale = 0.0;
    const auto adaptive_branch = driven_branch::run(
        problem, adaptive_ramp, callbacks,
        [](const DrivenOrbitProblem &in, DrivenOrbitProblem *out, char *, std::size_t) noexcept {
            *out = in;
            return true;
        },
        [&](const DrivenOrbitProblem &, double omega, double drive_scale,
            DrivenOrbitResult *out, char *err, std::size_t cap) noexcept {
            if (omega == 10.0 && drive_scale - last_accepted_scale > 0.20 + 1e-12) {
                std::snprintf(err, cap, "synthetic large RF ramp jump failed Newton");
                return DrivenOrbitStatus::nonlinear_solve_failed;
            }
            if (omega == 10.0) last_accepted_scale = drive_scale;
            *out = make_orbit(omega, drive_scale);
            return DrivenOrbitStatus::success;
        },
        [&](const DrivenOrbitProblem &, const DrivenOrbitResult &, const DrivenOrbitResult &,
            double, DrivenOrbitResult *out, char *, std::size_t) noexcept {
            *out = make_orbit(8.5, 1.0);
            return DrivenOrbitStatus::success;
        });
    ok &= check(adaptive_branch.status == DrivenOrbitBranchStatus::completed &&
                adaptive_branch.retry_count > 0u &&
                std::abs(last_accepted_scale - 1.0) <= 1e-12,
                "RF startup ramp must locally halve step size on retryable failure until drive_scale=1");
    return ok;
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
    passed &= zero_rf_ramp_checks_equilibrium_without_dividing_by_the_torque();
    passed &= weak_resolvable_rf_is_not_lost_to_an_absolute_newton_tolerance();
    passed &= near_antipode_newton_stays_inside_the_chart(false);
    passed &= near_antipode_newton_stays_inside_the_chart(true);
    passed &= longitudinal_rf_with_zero_torque_is_a_valid_stationary_response();
    passed &= increasing_branch_keeps_one_frequency_metric();
    passed &= retry_attempts_the_configured_minimum_step();
    passed &= phase_local_jacobian_matches_full_differences();
    passed &= small_volume_cannot_hide_local_fourfold_error();
    passed &= nonpositive_damping_is_rejected();
    passed &= plateau_step_still_brackets_palc_frequency_fold();
    passed &= rf_startup_ramp_supports_adaptive_halving_and_abi_limit();
    passed &= branch_crosses_both_exact_frequency_folds();
    if (!passed) return 1;
    std::puts("driven_orbit_contract: 2B Gilbert macrospin and two PALC folds passed");
    return 0;
}
